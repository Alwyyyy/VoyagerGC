package dev.alwyyyy.voyagergc

import android.graphics.BitmapFactory
import android.graphics.Rect
import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import android.view.Choreographer
import android.view.Surface
import kotlin.math.max
import kotlin.math.roundToInt

enum class FramePacingMode { MIN_LATENCY, BALANCED, PREFER_SMOOTHNESS_VSYNC, CAP_TO_FPS }

data class DecoderStats(
    val decodeMs: Double,
    val queuedFrames: Int,
    val queuedInputFrames: Int,
    val totalFramesDecoded: Long,
    val droppedFrames: Long,
    val renderedFrames: Long,
)

data class SessionSummary(
    val avgDecodeMs: Double,
    val droppedFrames: Long,
    val avgFps: Double,
    val durationMs: Long,
)

/** Decodes on a dedicated MediaCodec callback thread with a bounded input queue. */
class VideoSurfaceDecoder {
    private data class Frame(
        val data: ByteArray,
        val width: Int,
        val height: Int,
        val codecId: Int,
        val isKeyframe: Boolean,
        val receivedUs: Long = System.nanoTime() / 1_000,
    )

    private val thread = HandlerThread("VoyagerVideoDecoder").apply { start() }
    private val handler = Handler(thread.looper)
    private val queueLock = Any()
    private val frames = ArrayDeque<Frame>()
    private var inputWorkPosted = false
    private var awaitingKeyframe = true
    private var closed = false

    private var surface: Surface? = null
    private var codec: MediaCodec? = null
    private var configuredWidth = 0
    private var configuredHeight = 0
    private var configuredMime = ""
    private val inputBuffers = ArrayDeque<Int>()
    private val pendingOutputs = ArrayDeque<Int>(2)
    private var balancedDeadlineNanos = 0L
    private var pendingJpeg: ByteArray? = null
    private var renderPosted = false
    private var targetFps = 60
    private var displayRefreshHz = 60f
    private var pacingMode = FramePacingMode.MIN_LATENCY
    private var allowRefreshRateDrop = false
    private var forceFullRange = false
    private var enableHdr = false
    private var hdrAttempted = false
    private var hdrRejected = false
    private var lastRenderNanos = 0L

    // Stats and in-flight timestamps are protected by queueLock.
    private val submitted = HashMap<Long, Long>()
    private var lastPresentationUs = 0L
    private var decodeMs = 0.0
    private var totalDecodeMs = 0.0
    private var decodeSamples = 0L
    private var decoded = 0L
    private var dropped = 0L
    private var rendered = 0L
    private var queuedOutputFrames = 0
    private var startedAtNanos: Long? = null
    private var summary: SessionSummary? = null

    fun snapshotStats(): DecoderStats = synchronized(queueLock) {
        DecoderStats(decodeMs, frames.size + submitted.size + queuedOutputFrames, frames.size, decoded, dropped, rendered)
    }

    /** Retrieves the most recently finished session once the decoder thread has stopped it. */
    fun consumeSessionSummary(): SessionSummary? = synchronized(queueLock) {
        summary.also { summary = null }
    }

    private fun finishSession() = synchronized(queueLock) {
        val start = startedAtNanos ?: return@synchronized
        val duration = (System.nanoTime() - start).coerceAtLeast(1)
        summary = SessionSummary(
            if (decodeSamples > 0) totalDecodeMs / decodeSamples else 0.0,
            dropped,
            rendered * 1_000_000_000.0 / duration,
            duration / 1_000_000,
        )
        startedAtNanos = null
        decoded = 0
        dropped = 0
        rendered = 0
        decodeSamples = 0
        totalDecodeMs = 0.0
        decodeMs = 0.0
    }

    private fun recordDecode(startNanos: Long?) {
        decoded++
        if (startNanos != null) {
            val elapsedMs = (System.nanoTime() - startNanos).coerceAtLeast(0) / 1_000_000.0
            decodeMs = if (decodeSamples == 0L) elapsedMs else decodeMs * 0.9 + elapsedMs * 0.1
            totalDecodeMs += elapsedMs
            decodeSamples++
        }
    }

    private val vsyncCallback = Choreographer.FrameCallback { frameTimeNanos ->
        renderPosted = false
        renderPending(frameTimeNanos)
    }
    private val immediateRender = Runnable {
        renderPosted = false
        renderPending(null)
    }

    fun setTargetFrameRate(fps: Int, panelHz: Float) {
        handler.post {
            val newFps = fps.coerceIn(15, 240)
            if (targetFps != newFps) balancedDeadlineNanos = 0L
            targetFps = newFps
            displayRefreshHz = panelHz.coerceIn(30f, 240f)
            surface?.let { applySurfaceFrameRate(it, targetFps.toFloat()) }
        }
    }

    fun setVsyncPacingEnabled(enabled: Boolean) = setFramePacingMode(
        if (enabled) FramePacingMode.PREFER_SMOOTHNESS_VSYNC else FramePacingMode.MIN_LATENCY,
    )

    fun setFramePacingMode(mode: FramePacingMode) {
        handler.post {
            if (pacingMode != mode) {
                cancelRender()
                pacingMode = mode
                balancedDeadlineNanos = 0L
                if (mode != FramePacingMode.BALANCED) {
                    val active = codec
                    val keep = if (mode == FramePacingMode.MIN_LATENCY) 0 else 1
                    while (pendingOutputs.size > keep) {
                        val index = pendingOutputs.removeFirst()
                        if (active != null) runCatching { active.releaseOutputBuffer(index, false) }
                        synchronized(queueLock) { dropped++ }
                    }
                    if (keep == 0 && pendingJpeg != null) {
                        pendingJpeg = null
                        synchronized(queueLock) { dropped++ }
                    }
                    updateOutputCount()
                }
                scheduleRender()
            }
        }
    }

    fun setDisplayOptions(allowRefreshRateDrop: Boolean, forceFullRange: Boolean, enableHdr: Boolean) {
        handler.post {
            if (this.forceFullRange != forceFullRange || this.enableHdr != enableHdr) {
                resetInput()
                stopCodecOnThread()
                hdrRejected = false
            }
            this.allowRefreshRateDrop = allowRefreshRateDrop
            this.forceFullRange = forceFullRange
            this.enableHdr = enableHdr
            surface?.let { applySurfaceFrameRate(it, targetFps.toFloat()) }
        }
    }

    fun droppedFramesCount(): Long = snapshotStats().droppedFrames

    fun attachSurface(newSurface: Surface?) {
        handler.post {
            if (surface !== newSurface) {
                val hadSurface = surface != null
                stopCodecOnThread()
                if (hadSurface || newSurface == null) resetInput()
                surface = newSurface
            }
            if (newSurface?.isValid == true) {
                applySurfaceFrameRate(newSurface, targetFps.toFloat())
                feedCodec()
            }
        }
    }

    // Returns false when the stream needs a fresh IDR to resume after input overload.
    fun submitFrame(data: ByteArray, width: Int, height: Int, codecId: Int, isKeyframe: Boolean): Boolean {
        if (data.isEmpty()) return false
        synchronized(queueLock) {
            if (closed) return false
            if (startedAtNanos == null) startedAtNanos = System.nanoTime()
            val frame = Frame(data, width, height, codecId, isKeyframe)
            if (codecId == 0) {
                dropQueuedInput()
                awaitingKeyframe = true
            } else {
                val oldest = frames.firstOrNull()
                if (frames.size >= 6 || (oldest != null && frame.receivedUs - oldest.receivedUs > 70_000)) {
                    if (!isKeyframe && oldest?.isKeyframe == true && matchesFrameFormat(oldest, frame)) {
                        dropped += frames.size
                        frames.clear()
                        frames.addLast(oldest)
                    } else {
                        dropQueuedInput()
                    }
                    awaitingKeyframe = true
                }
                if (isKeyframe && oldest?.isKeyframe == true && frames.isNotEmpty()) {
                    dropQueuedInput()
                }
                if (awaitingKeyframe && !isKeyframe) {
                    dropped++
                    return false
                }
                awaitingKeyframe = false
            }
            frames.addLast(frame)
            if (!inputWorkPosted) {
                inputWorkPosted = true
                handler.post {
                    synchronized(queueLock) { inputWorkPosted = false }
                    feedCodec()
                }
            }
            return true
        }
    }

    private fun matchesFrameFormat(first: Frame, second: Frame) =
        first.codecId == second.codecId && first.width == second.width && first.height == second.height

    private fun feedCodec() {
        val targetSurface = surface?.takeIf { it.isValid } ?: return
        try {
            while (true) {
                val frame = synchronized(queueLock) {
                    val next = frames.firstOrNull() ?: return
                    if (next.codecId != 0 && codec != null && matchesCodec(next) && inputBuffers.isEmpty()) {
                        return
                    }
                    frames.removeFirst()
                }
                if (frame.codecId == 0) {
                    if (codec != null) stopCodecOnThread()
                    if (pacingMode == FramePacingMode.MIN_LATENCY) {
                        renderJpegFrame(targetSurface, frame.data)
                    } else {
                        synchronized(queueLock) {
                            if (pendingJpeg != null) dropped++
                            queuedOutputFrames = 1
                        }
                        pendingJpeg = frame.data
                        scheduleRender()
                    }
                    continue
                }
                if (!frame.isKeyframe && System.nanoTime() / 1_000 - frame.receivedUs > 70_000) {
                    synchronized(queueLock) { dropped++ }
                    resetInput()
                    return
                }
                if (codec == null || !matchesCodec(frame)) {
                    if (!frame.isKeyframe) {
                        synchronized(queueLock) { dropped++ }
                        resetInput()
                        return
                    }
                    stopCodecOnThread()
                    configureCodec(targetSurface, frame)
                    // MediaCodec delivers input buffers asynchronously on this Handler.
                    // Keep the first IDR available until that callback can take it.
                    synchronized(queueLock) {
                        if (frames.firstOrNull()?.isKeyframe != true) {
                            frames.addFirst(frame)
                        }
                    }
                    return
                }
                val active = codec ?: return
                val index = inputBuffers.removeFirst()
                val input = checkNotNull(active.getInputBuffer(index))
                input.clear()
                input.put(frame.data)
                val flags = if (frame.isKeyframe) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0
                val pts = maxOf(frame.receivedUs, lastPresentationUs + 1)
                lastPresentationUs = pts
                synchronized(queueLock) { submitted[pts] = System.nanoTime() }
                active.queueInputBuffer(index, 0, frame.data.size, pts, flags)
            }
        } catch (error: Exception) {
            Log.w("VoyagerVideoDecoder", "Decoder input failed", error)
            resetInput()
            stopCodecOnThread()
        }
    }

    private fun mimeFor(codecId: Int) =
        if (codecId == 2) MediaFormat.MIMETYPE_VIDEO_HEVC else MediaFormat.MIMETYPE_VIDEO_AVC

    private fun matchesCodec(frame: Frame) =
        configuredWidth == frame.width && configuredHeight == frame.height && configuredMime == mimeFor(frame.codecId)

    private fun configureCodec(targetSurface: Surface, frame: Frame) {
        val tryHdr = enableHdr && !hdrRejected && frame.codecId == 2 &&
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
        try {
            configureCodec(targetSurface, frame, tryHdr)
        } catch (error: Exception) {
            Log.w("VoyagerVideoDecoder", "Retrying MediaCodec with basic settings", error)
            if (tryHdr) hdrRejected = true
            stopCodecOnThread()
            configureCodec(targetSurface, frame, tryHdr = false, tuneLatency = false)
        }
    }

    private fun configureCodec(targetSurface: Surface, frame: Frame, tryHdr: Boolean, tuneLatency: Boolean = true) {
        val mime = mimeFor(frame.codecId)
        val format = MediaFormat.createVideoFormat(mime, frame.width, frame.height)
        format.setInteger(MediaFormat.KEY_FRAME_RATE, targetFps)
        if (tuneLatency) {
            format.setInteger(MediaFormat.KEY_OPERATING_RATE, targetFps)
            format.setInteger(MediaFormat.KEY_PRIORITY, 0)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                format.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
            }
        }
        format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, max(frame.width * frame.height, frame.data.size))

        if (forceFullRange) format.setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_FULL)
        if (tryHdr && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            format.setInteger(MediaFormat.KEY_COLOR_FORMAT, android.media.MediaCodecInfo.CodecCapabilities.COLOR_FormatYUVP010)
        }
        val active = MediaCodec.createDecoderByType(mime)
        hdrAttempted = tryHdr
        codec = active
        active.setCallback(object : MediaCodec.Callback() {
            override fun onInputBufferAvailable(mc: MediaCodec, index: Int) {
                if (mc !== codec) return
                inputBuffers.addLast(index)
                feedCodec()
            }

            override fun onOutputBufferAvailable(mc: MediaCodec, index: Int, info: MediaCodec.BufferInfo) {
                if (mc !== codec) return
                try {
                    if (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0) {
                        mc.releaseOutputBuffer(index, false)
                        return
                    }
                    synchronized(queueLock) {
                        recordDecode(submitted.remove(info.presentationTimeUs))
                    }
                    if (pacingMode == FramePacingMode.MIN_LATENCY) {
                        mc.releaseOutputBuffer(index, true)
                        lastRenderNanos = System.nanoTime()
                        synchronized(queueLock) { rendered++ }
                        return
                    }
                    val capacity = if (pacingMode == FramePacingMode.BALANCED) 2 else 1
                    if (pendingOutputs.size >= capacity) {
                        mc.releaseOutputBuffer(pendingOutputs.removeFirst(), false)
                        synchronized(queueLock) { dropped++ }
                    }
                    pendingOutputs.addLast(index)
                    updateOutputCount()
                    scheduleRender()
                } catch (_: Exception) {
                    resetInput()
                    stopCodecOnThread()
                }
            }

            override fun onOutputFormatChanged(mc: MediaCodec, format: MediaFormat) = Unit

            override fun onError(mc: MediaCodec, error: MediaCodec.CodecException) {
                if (mc === codec) {
                    Log.w("VoyagerVideoDecoder", "MediaCodec reported " + error.diagnosticInfo, error)
                    if (hdrAttempted) hdrRejected = true
                    resetInput()
                    stopCodecOnThread()
                }
            }
        }, handler)
        active.configure(format, targetSurface, null, 0)
        active.start()
        configuredWidth = frame.width
        configuredHeight = frame.height
        configuredMime = mime
        applySurfaceFrameRate(targetSurface, targetFps.toFloat())
    }

    private fun updateOutputCount() = synchronized(queueLock) {
        queuedOutputFrames = pendingOutputs.size + if (pendingJpeg == null) 0 else 1
    }

    private fun scheduleRender() {
        if (renderPosted || (pendingOutputs.isEmpty() && pendingJpeg == null)) return
        renderPosted = true
        when (pacingMode) {
            FramePacingMode.MIN_LATENCY -> handler.post(immediateRender)
            FramePacingMode.BALANCED, FramePacingMode.PREFER_SMOOTHNESS_VSYNC ->
                Choreographer.getInstance().postFrameCallback(vsyncCallback)
            FramePacingMode.CAP_TO_FPS -> {
                val delay = (nextRenderNanos() - System.nanoTime()).coerceAtLeast(0)
                handler.postDelayed(immediateRender, (delay + 999_999) / 1_000_000)
            }
        }
    }

    private fun nextRenderNanos(): Long = lastRenderNanos + 1_000_000_000L / targetFps

    private fun cancelRender() {
        if (!renderPosted) return
        if (pacingMode == FramePacingMode.PREFER_SMOOTHNESS_VSYNC || pacingMode == FramePacingMode.BALANCED) {
            Choreographer.getInstance().removeFrameCallback(vsyncCallback)
        } else {
            handler.removeCallbacks(immediateRender)
        }
        renderPosted = false
    }

    private fun renderPending(frameTimeNanos: Long?) {
        if (pacingMode == FramePacingMode.CAP_TO_FPS && System.nanoTime() < nextRenderNanos()) {
            scheduleRender()
            return
        }
        if (pacingMode == FramePacingMode.BALANCED && frameTimeNanos != null) {
            val period = 1_000_000_000L / targetFps
            val halfRefreshPeriod = (500_000_000L / displayRefreshHz).toLong()
            if (frameTimeNanos + halfRefreshPeriod < balancedDeadlineNanos) {
                scheduleRender()
                return
            }
            // An accumulated deadline supports ratios such as 60 FPS on a 90 Hz panel.
            balancedDeadlineNanos = if (frameTimeNanos - balancedDeadlineNanos >= period) {
                frameTimeNanos + period
            } else {
                balancedDeadlineNanos + period
            }
        }
        val jpeg = pendingJpeg
        if (jpeg != null) {
            pendingJpeg = null
            updateOutputCount()
            val target = surface
            if (target == null || !target.isValid) {
                synchronized(queueLock) { dropped++ }
            } else if (runCatching { renderJpegFrame(target, jpeg) }.isFailure) {
                synchronized(queueLock) { dropped++ }
            }
            return
        }
        val active = codec ?: return
        val index = pendingOutputs.removeFirstOrNull() ?: return
        updateOutputCount()
        try {
            if (frameTimeNanos != null) {
                active.releaseOutputBuffer(index, frameTimeNanos)
            } else {
                active.releaseOutputBuffer(index, true)
            }
            lastRenderNanos = System.nanoTime()
            synchronized(queueLock) { rendered++ }
            scheduleRender()
        } catch (_: Exception) {
            resetInput()
            stopCodecOnThread()
        }
    }

    private fun applySurfaceFrameRate(targetSurface: Surface, desiredHz: Float) {
        if (!targetSurface.isValid) return
        val compatibility = if (allowRefreshRateDrop) Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE
            else Surface.FRAME_RATE_COMPATIBILITY_DEFAULT
        val rate = if (allowRefreshRateDrop) desiredHz else max(desiredHz, displayRefreshHz)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            try {
                targetSurface.setFrameRate(
                    rate,
                    compatibility,
                    if (allowRefreshRateDrop) Surface.CHANGE_FRAME_RATE_ALWAYS
                    else Surface.CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS,
                )
            } catch (_: Throwable) {
            }
        } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            try {
                targetSurface.setFrameRate(
                    rate,
                    compatibility,
                )
            } catch (_: Throwable) {
            }
        }
    }

    private fun renderJpegFrame(targetSurface: Surface, data: ByteArray) {
        val started = System.nanoTime()
        val bmp = BitmapFactory.decodeByteArray(data, 0, data.size) ?: run {
            synchronized(queueLock) { dropped++ }
            return
        }
        synchronized(queueLock) { recordDecode(started) }
        val canvas = try {
            targetSurface.lockHardwareCanvas()
        } catch (_: Throwable) {
            try {
                targetSurface.lockCanvas(null)
            } catch (_: Throwable) {
                null
            }
        } ?: run {
            bmp.recycle()
            synchronized(queueLock) { dropped++ }
            return
        }
        try {
            canvas.drawBitmap(bmp, null, Rect(0, 0, canvas.width, canvas.height), null)
        } finally {
            targetSurface.unlockCanvasAndPost(canvas)
            bmp.recycle()
        }
        lastRenderNanos = System.nanoTime()
        synchronized(queueLock) { rendered++ }
    }

    private fun dropQueuedInput() {
        dropped += frames.size
        frames.clear()
    }

    fun resetStream() {
        synchronized(queueLock) {
            resetInput()
            handler.post {
                stopCodecOnThread()
                lastRenderNanos = 0L
                feedCodec()
            }
        }
    }

    fun stopCodec(onStopped: ((SessionSummary?) -> Unit)? = null) {
        handler.post {
            resetInput()
            stopCodecOnThread()
            finishSession()
            lastRenderNanos = 0L
            hdrRejected = false
            onStopped?.invoke(consumeSessionSummary())
        }
    }

    private fun resetInput() {
        synchronized(queueLock) {
            dropQueuedInput()
            awaitingKeyframe = true
        }
    }

    private fun stopCodecOnThread() {
        val active = codec
        codec = null
        cancelRender()
        synchronized(queueLock) {
            dropped += submitted.size + queuedOutputFrames
            submitted.clear()
            queuedOutputFrames = 0
        }
        pendingOutputs.clear()
        balancedDeadlineNanos = 0L
        pendingJpeg = null
        inputBuffers.clear()
        configuredWidth = 0
        configuredHeight = 0
        configuredMime = ""
        if (active != null) {
            runCatching { active.stop() }
            runCatching { active.release() }
        }
    }

    fun release() {
        synchronized(queueLock) {
            if (closed) return
            closed = true
            dropQueuedInput()
        }
        handler.post {
            stopCodecOnThread()
            finishSession()
            surface = null
            thread.quitSafely()
        }
    }
}
