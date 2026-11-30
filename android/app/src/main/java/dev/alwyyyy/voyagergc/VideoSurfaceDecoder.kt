package dev.alwyyyy.voyagergc

import android.graphics.BitmapFactory
import android.graphics.Rect
import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.view.Choreographer
import android.view.Surface
import kotlin.math.max
import kotlin.math.roundToInt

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
    private var pendingOutputIndex = -1
    private var renderPosted = false
    private var targetFps = 60
    private var displayRefreshHz = 60f
    private var vsyncPacingEnabled = false

    @Volatile
    private var droppedStaleFrames = 0L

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
            targetFps = fps.coerceIn(15, 120)
            displayRefreshHz = panelHz.coerceIn(30f, 240f)
            surface?.let { applySurfaceFrameRate(it, targetFps.toFloat()) }
        }
    }

    fun setVsyncPacingEnabled(enabled: Boolean) {
        handler.post {
            if (vsyncPacingEnabled != enabled) {
                cancelRender()
                vsyncPacingEnabled = enabled
                scheduleRender()
            }
        }
    }

    fun droppedFramesCount(): Long = droppedStaleFrames

    fun attachSurface(newSurface: Surface?) {
        handler.post {
            if (surface !== newSurface) {
                resetInput()
                stopCodecOnThread()
                surface = newSurface
                newSurface?.let { applySurfaceFrameRate(it, targetFps.toFloat()) }
            }
        }
    }

    // Returns false when the stream needs a fresh IDR to resume after input overload.
    fun submitFrame(data: ByteArray, width: Int, height: Int, codecId: Int, isKeyframe: Boolean): Boolean {
        if (data.isEmpty()) return true
        synchronized(queueLock) {
            if (closed) return true
            val frame = Frame(data, width, height, codecId, isKeyframe)
            if (codecId == 0) {
                frames.clear()
                awaitingKeyframe = true
            } else {
                val oldest = frames.firstOrNull()
                if (frames.size >= 4 || (oldest != null && frame.receivedUs - oldest.receivedUs > 35_000)) {
                    frames.clear()
                    awaitingKeyframe = true
                }
                if (awaitingKeyframe && !isKeyframe) return false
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

    private fun feedCodec() {
        val targetSurface = surface
        if (targetSurface == null || !targetSurface.isValid) {
            resetInput()
            return
        }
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
                    stopCodecOnThread()
                    renderJpegFrame(targetSurface, frame.data)
                    continue
                }
                if (!frame.isKeyframe && System.nanoTime() / 1_000 - frame.receivedUs > 35_000) {
                    resetInput()
                    return
                }
                if (codec == null || !matchesCodec(frame)) {
                    if (!frame.isKeyframe) {
                        resetInput()
                        return
                    }
                    stopCodecOnThread()
                    configureCodec(targetSurface, frame)
                }
                val active = codec ?: return
                val index = inputBuffers.removeFirstOrNull()
                if (index == null) {
                    synchronized(queueLock) {
                        if (frames.size < 2 && !awaitingKeyframe) {
                            frames.addFirst(frame)
                        } else {
                            frames.clear()
                            awaitingKeyframe = true
                        }
                    }
                    return
                }
                val input = checkNotNull(active.getInputBuffer(index))
                input.clear()
                input.put(frame.data)
                val flags = if (frame.isKeyframe) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0
                active.queueInputBuffer(index, 0, frame.data.size, frame.receivedUs, flags)
            }
        } catch (_: Exception) {
            resetInput()
            stopCodecOnThread()
        }
    }

    private fun mimeFor(codecId: Int) =
        if (codecId == 2) MediaFormat.MIMETYPE_VIDEO_HEVC else MediaFormat.MIMETYPE_VIDEO_AVC

    private fun matchesCodec(frame: Frame) =
        configuredWidth == frame.width && configuredHeight == frame.height && configuredMime == mimeFor(frame.codecId)

    private fun configureCodec(targetSurface: Surface, frame: Frame) {
        val mime = mimeFor(frame.codecId)
        val format = MediaFormat.createVideoFormat(mime, frame.width, frame.height)
        val opRate = max(targetFps, displayRefreshHz.roundToInt()).coerceIn(30, 120)
        format.setInteger(MediaFormat.KEY_FRAME_RATE, targetFps)
        format.setInteger(MediaFormat.KEY_OPERATING_RATE, opRate)
        format.setInteger(MediaFormat.KEY_PRIORITY, 0)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            format.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
        }
        format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, max(frame.width * frame.height, frame.data.size))

        val active = MediaCodec.createDecoderByType(mime)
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
                    if (pendingOutputIndex >= 0) {
                        mc.releaseOutputBuffer(pendingOutputIndex, false)
                        droppedStaleFrames++
                    }
                    pendingOutputIndex = index
                    scheduleRender()
                } catch (_: Exception) {
                    resetInput()
                    stopCodecOnThread()
                }
            }

            override fun onOutputFormatChanged(mc: MediaCodec, format: MediaFormat) = Unit

            override fun onError(mc: MediaCodec, error: MediaCodec.CodecException) {
                if (mc === codec) {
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
        droppedStaleFrames = 0
        applySurfaceFrameRate(targetSurface, targetFps.toFloat())
    }

    private fun scheduleRender() {
        if (renderPosted || pendingOutputIndex < 0) return
        renderPosted = true
        if (vsyncPacingEnabled) {
            Choreographer.getInstance().postFrameCallback(vsyncCallback)
        } else {
            handler.post(immediateRender)
        }
    }

    private fun cancelRender() {
        if (!renderPosted) return
        if (vsyncPacingEnabled) {
            Choreographer.getInstance().removeFrameCallback(vsyncCallback)
        } else {
            handler.removeCallbacks(immediateRender)
        }
        renderPosted = false
    }

    private fun renderPending(frameTimeNanos: Long?) {
        val active = codec ?: return
        val index = pendingOutputIndex
        if (index < 0) return
        pendingOutputIndex = -1
        try {
            if (frameTimeNanos != null) {
                active.releaseOutputBuffer(index, frameTimeNanos)
            } else {
                active.releaseOutputBuffer(index, true)
            }
        } catch (_: Exception) {
            resetInput()
            stopCodecOnThread()
        }
    }

    private fun applySurfaceFrameRate(targetSurface: Surface, desiredHz: Float) {
        if (!targetSurface.isValid) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            try {
                targetSurface.setFrameRate(
                    desiredHz,
                    Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE,
                    Surface.CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS,
                )
            } catch (_: Throwable) {
            }
        } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            try {
                targetSurface.setFrameRate(
                    desiredHz,
                    Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE,
                )
            } catch (_: Throwable) {
            }
        }
    }

    private fun renderJpegFrame(targetSurface: Surface, data: ByteArray) {
        val bmp = BitmapFactory.decodeByteArray(data, 0, data.size) ?: return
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
            return
        }
        try {
            canvas.drawBitmap(bmp, null, Rect(0, 0, canvas.width, canvas.height), null)
        } finally {
            targetSurface.unlockCanvasAndPost(canvas)
            bmp.recycle()
        }
    }

    fun stopCodec() {
        handler.post {
            resetInput()
            stopCodecOnThread()
        }
    }

    private fun resetInput() {
        synchronized(queueLock) {
            frames.clear()
            awaitingKeyframe = true
        }
    }

    private fun stopCodecOnThread() {
        val active = codec
        codec = null
        cancelRender()
        pendingOutputIndex = -1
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
            frames.clear()
        }
        handler.post {
            stopCodecOnThread()
            surface = null
            thread.quitSafely()
        }
    }
}
