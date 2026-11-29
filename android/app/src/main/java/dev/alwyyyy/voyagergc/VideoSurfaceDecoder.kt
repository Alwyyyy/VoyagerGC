package dev.alwyyyy.voyagergc

import android.graphics.BitmapFactory
import android.graphics.Rect
import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.Choreographer
import android.view.Surface
import kotlin.math.max
import kotlin.math.roundToInt

/**
 * Hardware-accelerated video decoder with built-in Auto-Hz VSync Frame Pacer.
 *
 * Uses Android Surface.setFrameRate() (API 30+) to align panel refresh rate with the stream,
 * and a Choreographer VSync latest-frame-wins scheduler to eliminate Wi-Fi jitter micro-stutter
 * while keeping input latency at a single frame.
 */
class VideoSurfaceDecoder {
    private val lock = Any()
    private val mainHandler = Handler(Looper.getMainLooper())

    private var surface: Surface? = null
    private var codec: MediaCodec? = null
    private var configuredWidth = 0
    private var configuredHeight = 0
    private var configuredMime = ""
    private var frameTimestampUs = 0L

    @Volatile
    private var targetFps: Int = 60

    @Volatile
    private var displayRefreshHz: Float = 60f

    @Volatile
    private var vsyncPacingEnabled: Boolean = false

    private var pendingOutputIndex: Int = -1
    private var choreographerActive: Boolean = false
    private var droppedStaleFrames: Long = 0L

    private val vsyncCallback = object : Choreographer.FrameCallback {
        override fun doFrame(frameTimeNanos: Long) {
            var keepRunning = false
            synchronized(lock) {
                if (!choreographerActive || surface == null) {
                    choreographerActive = false
                    return
                }
                val active = codec
                if (active != null && vsyncPacingEnabled) {
                    drainLatestOutputLocked(active)
                    val outIdx = pendingOutputIndex
                    if (outIdx >= 0) {
                        pendingOutputIndex = -1
                        try {
                            active.releaseOutputBuffer(outIdx, frameTimeNanos)
                        } catch (_: Throwable) {
                            stopCodecLocked()
                        }
                    }
                }
                keepRunning = choreographerActive && surface != null && vsyncPacingEnabled
            }
            if (keepRunning) {
                Choreographer.getInstance().postFrameCallback(this)
            }
        }
    }

    fun setTargetFrameRate(fps: Int, panelHz: Float) {
        val safeFps = fps.coerceIn(15, 120)
        val safeHz = panelHz.coerceIn(30f, 240f)
        synchronized(lock) {
            targetFps = safeFps
            displayRefreshHz = safeHz
            surface?.let { applySurfaceFrameRate(it, safeFps.toFloat()) }
        }
    }

    fun setVsyncPacingEnabled(enabled: Boolean) {
        synchronized(lock) {
            if (vsyncPacingEnabled == enabled) return
            vsyncPacingEnabled = enabled
            if (!enabled && pendingOutputIndex >= 0) {
                val active = codec
                val idx = pendingOutputIndex
                pendingOutputIndex = -1
                if (active != null) {
                    try {
                        active.releaseOutputBuffer(idx, true)
                    } catch (_: Throwable) {
                    }
                }
            }
            if (enabled && surface != null) {
                startChoreographerLocked()
            } else {
                choreographerActive = false
            }
        }
    }

    fun droppedFramesCount(): Long = synchronized(lock) { droppedStaleFrames }

    fun attachSurface(newSurface: Surface?) {
        synchronized(lock) {
            if (surface === newSurface) return
            stopCodecLocked()
            surface = newSurface
            if (newSurface != null) {
                applySurfaceFrameRate(newSurface, targetFps.toFloat())
                if (vsyncPacingEnabled) {
                    startChoreographerLocked()
                }
            } else {
                choreographerActive = false
            }
        }
    }

    fun submitFrame(data: ByteArray, width: Int, height: Int, codecId: Int, isKeyframe: Boolean) {
        synchronized(lock) {
            val targetSurface = surface ?: return
            if (!targetSurface.isValid || data.isEmpty()) return

            if (codecId == 0) {
                renderJpegFrame(targetSurface, data)
                return
            }

            val mime = if (codecId == 2) MediaFormat.MIMETYPE_VIDEO_HEVC else MediaFormat.MIMETYPE_VIDEO_AVC
            if (codec == null || configuredWidth != width || configuredHeight != height || configuredMime != mime) {
                if (!isKeyframe && codec == null) return
                configureHardwareCodecLocked(targetSurface, mime, width, height)
            }

            val active = codec ?: return
            try {
                val inIdx = active.dequeueInputBuffer(4_000)
                if (inIdx >= 0) {
                    val inputBuf = active.getInputBuffer(inIdx)
                    inputBuf?.clear()
                    inputBuf?.put(data)
                    val flags = if (isKeyframe) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0
                    val stepUs = (1_000_000L / targetFps.coerceIn(15, 120))
                    frameTimestampUs += stepUs
                    active.queueInputBuffer(inIdx, 0, data.size, frameTimestampUs, flags)
                }

                if (vsyncPacingEnabled) {
                    drainLatestOutputLocked(active)
                } else {
                    val info = MediaCodec.BufferInfo()
                    var latestIdx = -1
                    while (true) {
                        val outIdx = active.dequeueOutputBuffer(info, 0)
                        if (outIdx >= 0) {
                            if (latestIdx >= 0) {
                                active.releaseOutputBuffer(latestIdx, false)
                                droppedStaleFrames += 1L
                            }
                            latestIdx = outIdx
                        } else {
                            break
                        }
                    }
                    if (latestIdx >= 0) {
                        active.releaseOutputBuffer(latestIdx, true)
                    }
                }
            } catch (_: Throwable) {
                stopCodecLocked()
            }
        }
    }

    private fun drainLatestOutputLocked(active: MediaCodec) {
        val info = MediaCodec.BufferInfo()
        while (true) {
            val outIdx = try {
                active.dequeueOutputBuffer(info, 0)
            } catch (_: Throwable) {
                -1
            }
            if (outIdx >= 0) {
                if (pendingOutputIndex >= 0) {
                    try {
                        active.releaseOutputBuffer(pendingOutputIndex, false)
                        droppedStaleFrames += 1L
                    } catch (_: Throwable) {
                    }
                }
                pendingOutputIndex = outIdx
            } else {
                break
            }
        }
    }

    private fun startChoreographerLocked() {
        if (choreographerActive) return
        choreographerActive = true
        mainHandler.post {
            val shouldStart = synchronized(lock) { choreographerActive && surface != null && vsyncPacingEnabled }
            if (shouldStart) {
                Choreographer.getInstance().postFrameCallback(vsyncCallback)
            }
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

    private fun configureHardwareCodecLocked(targetSurface: Surface, mime: String, width: Int, height: Int) {
        stopCodecLocked()
        try {
            val format = MediaFormat.createVideoFormat(mime, width, height)
            val opRate = max(targetFps, displayRefreshHz.roundToInt()).coerceIn(30, 120)
            format.setInteger(MediaFormat.KEY_FRAME_RATE, targetFps.coerceIn(15, 120))
            format.setInteger(MediaFormat.KEY_OPERATING_RATE, opRate)
            format.setInteger(MediaFormat.KEY_PRIORITY, 0)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                format.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
            }
            format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, width * height)

            val mc = MediaCodec.createDecoderByType(mime)
            mc.configure(format, targetSurface, null, 0)
            mc.start()
            codec = mc
            configuredWidth = width
            configuredHeight = height
            configuredMime = mime
            droppedStaleFrames = 0L
            applySurfaceFrameRate(targetSurface, targetFps.toFloat())
            if (vsyncPacingEnabled) {
                startChoreographerLocked()
            }
        } catch (_: Throwable) {
            stopCodecLocked()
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
        synchronized(lock) {
            stopCodecLocked()
        }
    }

    private fun stopCodecLocked() {
        pendingOutputIndex = -1
        try {
            codec?.stop()
            codec?.release()
        } catch (_: Throwable) {
        }
        codec = null
        configuredWidth = 0
        configuredHeight = 0
        configuredMime = ""
    }

    fun release() {
        synchronized(lock) {
            choreographerActive = false
            stopCodecLocked()
            surface = null
        }
    }
}
