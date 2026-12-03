package dev.alwyyyy.voyagergc

import android.media.MediaCodecList
import android.os.Build
import android.view.InputDevice

data class HardwareDecoderCapabilities(
    val modelName: String,
    val maxWidth: Int,
    val maxHeight: Int,
    val maxFpsAt1080p: Int,
    val supportsHevc: Boolean,
    val supportsAv1: Boolean,
)

interface VoyagerSessionCallback {
    fun onConnected(hostName: String, encoderBackend: String, path: String, width: Int, height: Int, fps: Int)
    fun onError(message: String)
    fun onStatusNote(message: String)
    fun onArtworkJson(json: String)
    fun onLibraryJson(json: String)
    fun onSessionStateJson(json: String)
    fun onVideoFrame(data: ByteArray, width: Int, height: Int, codecId: Int, isKeyframe: Boolean): Boolean
    fun onAudioPcm(samples: ShortArray, sampleRate: Int)
    fun onAudioPcmChannels(samples: ShortArray, sampleRate: Int, channels: Int) {
        if (channels == 2) onAudioPcm(samples, sampleRate)
    }
    fun onAbrUpdate(bitrateKbps: Int, fecPercentage: Int)
    fun onFpsTick(fps: Int)
    fun onRttMs(rttMs: Int)
    fun onVideoStreamReset() {}
    fun decoderRenderedFrames(): Long = 0L
    fun decoderTelemetry(): Long = 0L
    fun onStreamStatsJson(json: String) {}
    fun onPairingTicketRefreshed(uri: String) {}
    fun onGamepadRumble(lowFreq: Int, highFreq: Int) {}
    fun onCursorTextHint(isTextInput: Boolean) {}
}

/**
 * Probes real Android MediaCodec hardware decoder limits and binds directly to the Rust
 * `libvoyager_client_core.so` JNI transport, XOR-FEC reassembler, and IMA-ADPCM audio decoder.
 */
object VoyagerBridge {
    private const val MIME_HEVC = "video/hevc"
    private const val MIME_AVC = "video/avc"
    private const val MIME_AV1 = "video/av01"

    fun detectPhysicalGamepadConnected(): Boolean {
        for (id in InputDevice.getDeviceIds()) {
            val dev = InputDevice.getDevice(id) ?: continue
            val src = dev.sources
            val isPad = (src and InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD ||
                (src and InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
            if (isPad) return true
        }
        return false
    }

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
                        maxFps = caps.getSupportedFrameRatesFor(1920, 1080).upper.toInt().coerceIn(15, 240)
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
                    if (caps.isSizeSupported(1920, 1080)) {
                        maxFps = caps.getSupportedFrameRatesFor(1920, 1080).upper.toInt().coerceIn(15, 240)
                    }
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

    fun buildDeviceProfileJson(
        caps: HardwareDecoderCapabilities,
        screenW: Int,
        screenH: Int,
        displayRefreshHz: Int,
        bluetoothGamepadActive: Boolean,
        wifiBand5Ghz: Boolean,
    ): String {
        val safeModel = caps.modelName.replace("\"", "'")
        val safeHz = displayRefreshHz.coerceIn(30, 240)
        val maxPixelsPerSec = caps.maxWidth.toLong() * caps.maxHeight.toLong() * caps.maxFpsAt1080p.toLong()
        return """
            {
              "model_name": "$safeModel",
              "screen_width": $screenW,
              "screen_height": $screenH,
              "display_refresh_hz": $safeHz,
              "max_decode_width": ${caps.maxWidth},
              "max_decode_height": ${caps.maxHeight},
              "max_decode_fps": ${caps.maxFpsAt1080p},
              "max_pixels_per_sec": $maxPixelsPerSec,
              "supports_hevc": ${caps.supportsHevc},
              "supports_av1": ${caps.supportsAv1},
              "bluetooth_gamepad_active": $bluetoothGamepadActive,
              "wifi_band_5ghz": $wifiBand5Ghz
            }
        """.trimIndent()
    }

    fun tryLoadNativeEngine(): Boolean = try {
        System.loadLibrary("voyager_client_core")
        true
    } catch (_: UnsatisfiedLinkError) {
        false
    }

    external fun nativeNegotiateProfile(profileJson: String, requestedHeight: Int, requestedFps: Int): String?

    external fun nativeStartSession(
        ticketUri: String,
        clientName: String,
        profileJson: String,
        requestedHeight: Int,
        requestedFps: Int,
        callback: VoyagerSessionCallback,
    ): Long

    external fun nativeLaunchGame(handle: Long, gameId: String, modeCode: Int, width: Int, height: Int)

    external fun nativeAddManualGame(handle: Long, title: String, exePath: String)

    external fun nativeInstallSteamGame(handle: Long, appId: String)

    external fun nativeStartStream(
        handle: Long,
        width: Int,
        height: Int,
        fps: Int,
        codec: Int,
        phone: Boolean,
        manualBitrateKbps: Int,
        fullRange: Boolean,
        hdr: Boolean,
        audioChannels: Int = 2,
    )

    fun nativeStartStream(handle: Long, width: Int, height: Int, fps: Int, preferH264: Boolean, phone: Boolean) {
        nativeStartStream(handle, width, height, fps, if (preferH264) 1 else 0, phone, 0, false, false)
    }

    external fun nativeStopStream(handle: Long)

    external fun nativeSendGamepad(
        handle: Long,
        buttonsMask: Int,
        lt: Int,
        rt: Int,
        lx: Int,
        ly: Int,
        rx: Int,
        ry: Int,
    )

    const val MOUSE_LEFT = 1
    const val MOUSE_RIGHT = 2
    const val MOUSE_MIDDLE = 4
    const val MOUSE_BACK = 8
    const val MOUSE_FORWARD = 16

    /** Sends a button snapshot and motion. Wheel values are signed, with 120 units per detent. */
    external fun nativeSendMouse(
        handle: Long,
        dx: Int,
        dy: Int,
        absX: Int,
        absY: Int,
        isAbsolute: Boolean,
        buttons: Int,
        wheelY: Int,
        wheelX: Int,
    )

    const val VK_BACK = 0x08
    const val VK_TAB = 0x09
    const val VK_RETURN = 0x0D
    const val VK_ESCAPE = 0x1B
    const val VK_LEFT = 0x25
    const val VK_UP = 0x26
    const val VK_RIGHT = 0x27
    const val VK_DOWN = 0x28
    const val VK_DELETE = 0x2E

    external fun nativeSendKeyboard(
        handle: Long,
        text: String,
        vkCode: Int,
        modifiers: Int,
    )

    external fun nativeStopSession(handle: Long)
}
