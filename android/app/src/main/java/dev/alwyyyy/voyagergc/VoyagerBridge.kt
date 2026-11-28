package dev.alwyyyy.voyagergc

import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.os.Build

data class HardwareDecoderCapabilities(
    val modelName: String,
    val maxWidth: Int,
    val maxHeight: Int,
    val maxFpsAt1080p: Int,
    val supportsHevc: Boolean,
    val supportsAv1: Boolean,
)

/**
 * Probes real Android MediaCodec hardware decoder limits so Voyager GC never requests
 * an unsupported resolution/FPS combination (preventing Error -5 on mid-range SoCs).
 */
object VoyagerBridge {
    private const val MIME_HEVC = "video/hevc"
    private const val MIME_AVC = "video/avc"
    private const val MIME_AV1 = "video/av01"

    fun probeHardwareDecoder(): HardwareDecoderCapabilities {
        val list = MediaCodecList(MediaCodecList.REGULAR_CODECS)
        var maxWidth = 1920
        var maxHeight = 1080
        var maxFps = 60
        var hasHevc = false
        var hasAv1 = false

        for (info in list.codecInfos) {
            if (info.isEncoder) continue
            val isHardware = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                info.isHardwareAccelerated
            } else {
                !info.name.startsWith("OMX.google.")
            }
            if (!isHardware) continue

            if (info.supportedTypes.any { it.equals(MIME_HEVC, ignoreCase = true) }) {
                hasHevc = true
                val caps = info.getCapabilitiesForType(MIME_HEVC).videoCapabilities
                if (caps != null) {
                    maxWidth = caps.supportedWidths.upper.coerceAtMost(3840)
                    maxHeight = caps.supportedHeights.upper.coerceAtMost(2160)
                    if (caps.isSizeSupported(1920, 1080)) {
                        maxFps = caps.getSupportedFrameRatesFor(1920, 1080).upper.toInt().coerceIn(30, 120)
                    }
                }
            }
            if (info.supportedTypes.any { it.equals(MIME_AV1, ignoreCase = true) }) {
                hasAv1 = true
            }
        }

        if (!hasHevc) {
            for (info in list.codecInfos) {
                if (info.isEncoder) continue
                if (info.supportedTypes.any { it.equals(MIME_AVC, ignoreCase = true) }) {
                    val caps = info.getCapabilitiesForType(MIME_AVC).videoCapabilities ?: continue
                    maxWidth = caps.supportedWidths.upper.coerceAtMost(1920)
                    maxHeight = caps.supportedHeights.upper.coerceAtMost(1080)
                    break
                }
            }
        }

        return HardwareDecoderCapabilities(
            modelName = "${Build.MANUFACTURER} ${Build.MODEL}",
            maxWidth = maxWidth,
            maxHeight = maxHeight,
            maxFpsAt1080p = maxFps,
            supportsHevc = hasHevc,
            supportsAv1 = hasAv1,
        )
    }

    /**
     * Native Rust library loader (`libvoyager_client_core.so` built with cargo-ndk).
     */
    fun tryLoadNativeEngine(): Boolean = try {
        System.loadLibrary("voyager_client_core")
        true
    } catch (_: UnsatisfiedLinkError) {
        false
    }
}
