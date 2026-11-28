package dev.alwyyyy.voyagergc

import android.graphics.BitmapFactory
import android.graphics.Rect
import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Build
import android.view.Surface

/**
 * Hardware-accelerated video decoder rendering H.264 Annex-B NAL units via Android MediaCodec
 * directly onto a Surface (with automatic JPEG Canvas fallback).
 */
class VideoSurfaceDecoder {
    private var surface: Surface? = null
    private var codec: MediaCodec? = null
    private var configuredWidth = 0
    private var configuredHeight = 0
    private var configuredMime = ""
    private var frameTimestampUs = 0L

    @Synchronized
    fun attachSurface(newSurface: Surface?) {
        if (surface === newSurface) return
        stopCodec()
        surface = newSurface
    }

    @Synchronized
    fun submitFrame(data: ByteArray, width: Int, height: Int, codecId: Int, isKeyframe: Boolean) {
        val targetSurface = surface ?: return
        if (!targetSurface.isValid || data.isEmpty()) return

        if (codecId == 0) {
            renderJpegFrame(targetSurface, data)
            return
        }

        val mime = if (codecId == 2) MediaFormat.MIMETYPE_VIDEO_HEVC else MediaFormat.MIMETYPE_VIDEO_AVC
        if (codec == null || configuredWidth != width || configuredHeight != height || configuredMime != mime) {
            // Wait for keyframe (SPS/PPS/IDR) before configuring hardware decoder.
            if (!isKeyframe && codec == null) return
            configureHardwareCodec(targetSurface, mime, width, height)
        }

        val active = codec ?: return
        try {
            val inIdx = active.dequeueInputBuffer(4_000)
            if (inIdx >= 0) {
                val inputBuf = active.getInputBuffer(inIdx)
                inputBuf?.clear()
                inputBuf?.put(data)
                val flags = if (isKeyframe) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0
                frameTimestampUs += 16_666L
                active.queueInputBuffer(inIdx, 0, data.size, frameTimestampUs, flags)
            }

            val info = MediaCodec.BufferInfo()
            while (true) {
                val outIdx = active.dequeueOutputBuffer(info, 0)
                if (outIdx >= 0) {
                    // Render immediately onto the hardware Surface without queuing frames.
                    active.releaseOutputBuffer(outIdx, true)
                } else {
                    break
                }
            }
        } catch (_: Throwable) {
            stopCodec()
        }
    }

    private fun configureHardwareCodec(targetSurface: Surface, mime: String, width: Int, height: Int) {
        stopCodec()
        try {
            val format = MediaFormat.createVideoFormat(mime, width, height)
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
        } catch (_: Throwable) {
            stopCodec()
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

    @Synchronized
    fun stopCodec() {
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

    @Synchronized
    fun release() {
        stopCodec()
        surface = null
    }
}
