package dev.alwyyyy.voyagergc

import android.content.SharedPreferences
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.roundToInt

/**
 * Complete Moonlight-style settings state persisted automatically in SharedPreferences.
 */
data class MoonlightSettingsState(
    // 1. Pengaturan Dasar
    val resPreset: String = "720p", // auto, 360p, 720p, 1080p, 1440p, 4k, phone, custom
    val customWidth: String = "1920",
    val customHeight: String = "1080",
    val fpsPreset: String = "60", // 30, 45, 60, 90, 120, 144, custom
    val customFps: String = "60",
    val autoBitrate: Boolean = true,
    val manualBitrateMbps: Float = 20f,
    val framePacing: FramePacingMode = FramePacingMode.MIN_LATENCY,
    val stretchToFullscreen: Boolean = false,

    // 2. Pengaturan Audio
    val surroundChannels: Int = 2, // 2 = Stereo, 6 = 5.1, 8 = 7.1
    val enableSystemEqualizer: Boolean = false,

    // 3. Setelan Gamepad
    val deadzonePct: Int = 8,
    val autoDetectGamepad: Boolean = true,
    val usbXboxDriverEnabled: Boolean = false,
    val overrideNativeXbox: Boolean = false,
    val gamepadMouseEmulation: Boolean = false,
    val analogStickScroll: Boolean = true,
    val emulateRumbleWithPhoneVibration: Boolean = true,
    val swapFaceButtons: Boolean = false,
    val touchpadAsMouse: Boolean = true,
    val enableMotionSensors: Boolean = false,
    val emulateMotionWithPhoneGyro: Boolean = false,
    val gyroSensitivity: Float = 1.0f,

    // 4. Pengaturan Masukan
    val touchscreenAsTrackpad: Boolean = true,
    val enableMouseBackForward: Boolean = true,
    val remoteDesktopMouseMode: Boolean = false,

    // 5. Pengaturan Kontrol di Layar
    val showOnScreenControls: Boolean = true,
    val onScreenHaptic: Boolean = true,
    val onlyL3R3: Boolean = false,
    val showGuideButton: Boolean = false,
    val cameraSensitivity: Float = 1.0f,

    // 6. Pengaturan Lanjutan
    val unlockAllFps: Boolean = false,
    val allowRefreshRateDrop: Boolean = false,
    val disableWarnings: Boolean = false,
    val codecPref: String = "auto", // auto, h264, hevc, jpeg
    val enableHdr: Boolean = false,
    val forceFullRange: Boolean = false,
    val showPerfStats: Boolean = true,
    val showPostStreamLatency: Boolean = true,

    // 7. Tema Warna Aplikasi
    val themeId: String = "blue", // blue, emerald, violet, crimson, amber, cyan, rose
) {
    fun toGamepadConfig(): GamepadConfig = GamepadConfig(
        deadzonePct = deadzonePct.coerceIn(1, 30),
        autoDetectGamepad = autoDetectGamepad,
        usbXboxDriverEnabled = usbXboxDriverEnabled,
        overrideNativeXbox = overrideNativeXbox,
        gamepadMouseEmulation = gamepadMouseEmulation,
        analogStickScroll = analogStickScroll,
        emulateRumbleWithPhoneVibration = emulateRumbleWithPhoneVibration,
        swapFaceButtons = swapFaceButtons,
        touchpadAsMouse = touchpadAsMouse,
        enableMotionSensors = enableMotionSensors,
        emulateMotionWithPhoneGyro = emulateMotionWithPhoneGyro,
        gyroSensitivity = gyroSensitivity.coerceIn(0.3f, 3.0f),
        enableMouseBackForward = enableMouseBackForward,
    )

    fun resolveEffectiveFps(panelHz: Int): Int {
        val raw = if (fpsPreset == "custom") {
            customFps.toIntOrNull() ?: 60
        } else {
            fpsPreset.toIntOrNull() ?: 60
        }
        val maxAllowed = if (unlockAllFps) 240 else panelHz.coerceIn(60, 120)
        return raw.coerceIn(15, maxAllowed)
    }

    fun isPhoneDisplayMode(): Boolean = resPreset == "phone"

    fun resolveStreamDimensions(
        negotiatedW: Int,
        negotiatedH: Int,
        phoneSizeProvider: () -> Pair<Int, Int>,
    ): Pair<Int, Int> {
        fun even(v: Int, lo: Int, hi: Int): Int = (v.coerceIn(lo, hi) and 1.inv()).coerceAtLeast(lo)
        return when (resPreset) {
            "phone" -> phoneSizeProvider()
            "360p" -> 640 to 360
            "720p" -> 1280 to 720
            "1080p" -> 1920 to 1080
            "1440p" -> 2560 to 1440
            "4k" -> 3840 to 2160
            "custom" -> {
                val w = even(customWidth.toIntOrNull() ?: 1920, 320, 3840)
                val h = even(customHeight.toIntOrNull() ?: 1080, 180, 2160)
                w to h
            }
            else -> even(negotiatedW, 320, 3840) to even(negotiatedH, 180, 2160)
        }
    }

    fun resolveCodecId(supportsHevc: Boolean, targetHeight: Int): Int = when (codecPref) {
        "jpeg" -> 0
        "h264" -> 1
        "hevc" -> if (supportsHevc) 2 else 1
        else -> if (supportsHevc && (enableHdr || targetHeight > 1080)) 2 else 1
    }

    fun resolveManualBitrateKbps(): Int =
        if (autoBitrate) 0 else (manualBitrateMbps.coerceIn(1f, 100f) * 1000f).roundToInt()

    fun save(prefs: SharedPreferences) {
        prefs.edit()
            .putString("ml_res_preset", resPreset)
            .putString("ml_custom_w", customWidth)
            .putString("ml_custom_h", customHeight)
            .putString("ml_fps_preset", fpsPreset)
            .putString("ml_custom_fps", customFps)
            .putBoolean("ml_auto_bitrate", autoBitrate)
            .putFloat("ml_manual_bitrate_mbps", manualBitrateMbps)
            .putString("ml_frame_pacing", framePacing.name)
            .putBoolean("ml_stretch_fullscreen", stretchToFullscreen)
            .putInt("ml_surround_ch", surroundChannels)
            .putBoolean("ml_sys_eq", enableSystemEqualizer)
            .putInt("ml_deadzone_pct", deadzonePct.coerceIn(1, 30))
            .putBoolean("ml_auto_detect_pad", autoDetectGamepad)
            .putBoolean("ml_usb_xbox_drv", usbXboxDriverEnabled)
            .putBoolean("ml_override_xbox", overrideNativeXbox)
            .putBoolean("ml_pad_mouse_emu", gamepadMouseEmulation)
            .putBoolean("ml_stick_scroll", analogStickScroll)
            .putBoolean("ml_rumble_vibe", emulateRumbleWithPhoneVibration)
            .putBoolean("ml_swap_abxy", swapFaceButtons)
            .putBoolean("ml_touchpad_mouse", touchpadAsMouse)
            .putBoolean("ml_motion_sensors", enableMotionSensors)
            .putBoolean("ml_emulate_motion", emulateMotionWithPhoneGyro)
            .putFloat("ml_gyro_sens", gyroSensitivity.coerceIn(0.3f, 3.0f))
            .putBoolean("ml_touch_trackpad", touchscreenAsTrackpad)
            .putBoolean("ml_mouse_back_fwd", enableMouseBackForward)
            .putBoolean("ml_remote_desktop_mouse", remoteDesktopMouseMode)
            .putBoolean("ml_show_osc", showOnScreenControls)
            .putBoolean("ml_osc_haptic", onScreenHaptic)
            .putBoolean("ml_only_l3r3", onlyL3R3)
            .putBoolean("ml_show_guide", showGuideButton)
            .putFloat("ml_cam_sens", cameraSensitivity.coerceIn(0.3f, 3.0f))
            .putBoolean("ml_unlock_fps", unlockAllFps)
            .putBoolean("ml_allow_hz_drop", allowRefreshRateDrop)
            .putBoolean("ml_disable_warnings", disableWarnings)
            .putString("ml_codec_pref", codecPref)
            .putBoolean("ml_enable_hdr", enableHdr)
            .putBoolean("ml_force_full_range", forceFullRange)
            .putBoolean("ml_show_perf_stats", showPerfStats)
            .putBoolean("ml_show_post_latency", showPostStreamLatency)
            .putString("ml_theme_id", themeId)
            .apply()
    }

    companion object {
        fun load(
            prefs: SharedPreferences,
            panelHz: Int,
            hasPhysicalGamepad: Boolean,
        ): MoonlightSettingsState {
            val defaultFps = when {
                panelHz >= 120 -> "120"
                panelHz >= 90 -> "90"
                else -> "60"
            }
            val pacingName = prefs.getString("ml_frame_pacing", FramePacingMode.MIN_LATENCY.name)
                ?: FramePacingMode.MIN_LATENCY.name
            val pacing = runCatching { FramePacingMode.valueOf(pacingName) }
                .getOrDefault(FramePacingMode.MIN_LATENCY)
            return MoonlightSettingsState(
                resPreset = prefs.getString("ml_res_preset", "720p") ?: "720p",
                customWidth = prefs.getString("ml_custom_w", "1920") ?: "1920",
                customHeight = prefs.getString("ml_custom_h", "1080") ?: "1080",
                fpsPreset = prefs.getString("ml_fps_preset", defaultFps) ?: defaultFps,
                customFps = prefs.getString("ml_custom_fps", defaultFps) ?: defaultFps,
                autoBitrate = prefs.getBoolean("ml_auto_bitrate", true),
                manualBitrateMbps = prefs.getFloat("ml_manual_bitrate_mbps", 20f).coerceIn(1f, 100f),
                framePacing = pacing,
                stretchToFullscreen = prefs.getBoolean("ml_stretch_fullscreen", false),
                surroundChannels = prefs.getInt("ml_surround_ch", 2).let { if (it in listOf(2, 6, 8)) it else 2 },
                enableSystemEqualizer = prefs.getBoolean("ml_sys_eq", false),
                deadzonePct = prefs.getInt("ml_deadzone_pct", 8).coerceIn(1, 30),
                autoDetectGamepad = prefs.getBoolean("ml_auto_detect_pad", true),
                usbXboxDriverEnabled = prefs.getBoolean("ml_usb_xbox_drv", false),
                overrideNativeXbox = prefs.getBoolean("ml_override_xbox", false),
                gamepadMouseEmulation = prefs.getBoolean("ml_pad_mouse_emu", false),
                analogStickScroll = prefs.getBoolean("ml_stick_scroll", true),
                emulateRumbleWithPhoneVibration = prefs.getBoolean("ml_rumble_vibe", true),
                swapFaceButtons = prefs.getBoolean("ml_swap_abxy", false),
                touchpadAsMouse = prefs.getBoolean("ml_touchpad_mouse", true),
                enableMotionSensors = prefs.getBoolean("ml_motion_sensors", false),
                emulateMotionWithPhoneGyro = prefs.getBoolean("ml_emulate_motion", false),
                gyroSensitivity = prefs.getFloat("ml_gyro_sens", 1.0f).coerceIn(0.3f, 3.0f),
                touchscreenAsTrackpad = prefs.getBoolean("ml_touch_trackpad", true),
                enableMouseBackForward = prefs.getBoolean("ml_mouse_back_fwd", true),
                remoteDesktopMouseMode = prefs.getBoolean("ml_remote_desktop_mouse", false),
                showOnScreenControls = prefs.getBoolean("ml_show_osc", !hasPhysicalGamepad),
                onScreenHaptic = prefs.getBoolean("ml_osc_haptic", true),
                onlyL3R3 = prefs.getBoolean("ml_only_l3r3", false),
                showGuideButton = prefs.getBoolean("ml_show_guide", false),
                cameraSensitivity = prefs.getFloat("ml_cam_sens", 1.0f).coerceIn(0.3f, 3.0f),
                unlockAllFps = prefs.getBoolean("ml_unlock_fps", false),
                allowRefreshRateDrop = prefs.getBoolean("ml_allow_hz_drop", false),
                disableWarnings = prefs.getBoolean("ml_disable_warnings", false),
                codecPref = prefs.getString("ml_codec_pref", "auto") ?: "auto",
                enableHdr = prefs.getBoolean("ml_enable_hdr", false),
                forceFullRange = prefs.getBoolean("ml_force_full_range", false),
                showPerfStats = prefs.getBoolean("ml_show_perf_stats", true),
                showPostStreamLatency = prefs.getBoolean("ml_show_post_latency", true),
                themeId = prefs.getString("ml_theme_id", "blue") ?: "blue",
            )
        }
    }
}

data class VoyagerThemeColors(
    val id: String,
    val label: String,
    val primary: Color,
    val accent: Color,
    val onAccent: Color,
)

val VOYAGER_THEMES = listOf(
    VoyagerThemeColors("blue", "Voyager Blue", Color(0xFF2563EB), Color(0xFF38BDF8), Color(0xFF041428)),
    VoyagerThemeColors("emerald", "Emerald", Color(0xFF0E7C5A), Color(0xFF34D399), Color(0xFF061B14)),
    VoyagerThemeColors("violet", "Cosmic Violet", Color(0xFF7C3AED), Color(0xFFA78BFA), Color(0xFF1A0A33)),
    VoyagerThemeColors("cyan", "Cyber Cyan", Color(0xFF0891B2), Color(0xFF22D3EE), Color(0xFF051C24)),
    VoyagerThemeColors("crimson", "Crimson", Color(0xFFDC2626), Color(0xFFF87171), Color(0xFF2B0707)),
    VoyagerThemeColors("amber", "Amber Gold", Color(0xFFD97706), Color(0xFFFBBF24), Color(0xFF241403)),
    VoyagerThemeColors("rose", "Rose Pink", Color(0xFFDB2777), Color(0xFFF472B6), Color(0xFF2B0718)),
)

fun resolveVoyagerTheme(themeId: String): VoyagerThemeColors =
    VOYAGER_THEMES.firstOrNull { it.id == themeId } ?: VOYAGER_THEMES.first()

private enum class SettingsCategory(val label: String) {
    ALL("Semua"),
    BASIC("Dasar"),
    AUDIO("Audio"),
    GAMEPAD("Gamepad"),
    INPUT("Masukan"),
    ONSCREEN("Kontrol Layar"),
    ADVANCED("Lanjutan"),
}

@Composable
fun MoonlightSettingsSection(
    settings: MoonlightSettingsState,
    onChange: (MoonlightSettingsState) -> Unit,
    onResetDefaults: () -> Unit,
    onOpenLayoutEditor: () -> Unit,
    panelHz: Int,
    decoderCaps: HardwareDecoderCapabilities,
    detectedGamepadCount: Int,
    surface: Color,
    surfaceElevated: Color,
    border: Color,
    playGreen: Color,
    accent: Color,
    muted: Color,
) {
    var selectedCategory by remember { mutableStateOf(SettingsCategory.ALL) }

    Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
        // Header + Quick Category Filter Pills
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column {
                Text(
                    text = "Pengaturan Stream",
                    color = Color.White,
                    fontSize = 20.sp,
                    fontWeight = FontWeight.ExtraBold,
                )
                Text(
                    text = "Panel ${panelHz}Hz · ${if (decoderCaps.supportsHevc) "HEVC + H.264" else "H.264"} · Tersimpan otomatis",
                    color = muted,
                    fontSize = 12.sp,
                )
            }
            TextButton(onClick = onResetDefaults) {
                Text("Reset Default", color = accent, fontSize = 12.sp, fontWeight = FontWeight.Bold)
            }
        }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            SettingsCategory.entries.forEach { cat ->
                val active = selectedCategory == cat
                Box(
                    modifier = Modifier
                        .height(40.dp)
                        .clip(RoundedCornerShape(999.dp))
                        .background(if (active) Color(0xFFF5F6F8) else surfaceElevated)
                        .border(1.dp, if (active) Color.White else border, RoundedCornerShape(999.dp))
                        .clickable { selectedCategory = cat }
                        .padding(horizontal = 14.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = cat.label,
                        color = if (active) Color(0xFF151619) else Color.White,
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Bold,
                    )
                }
            }
        }

        // 0. TEMA WARNA APLIKASI (selalu tampil di Semua atau Dasar)
        if (selectedCategory == SettingsCategory.ALL || selectedCategory == SettingsCategory.BASIC) {
            SettingsCard(
                title = "Tema Warna Aplikasi",
                subtitle = "Default Voyager Blue, bisa diganti sesuai selera (dot online ikut berubah)",
                surface = surface,
                border = border,
                muted = muted,
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    VOYAGER_THEMES.forEach { theme ->
                        val active = settings.themeId == theme.id
                        Row(
                            modifier = Modifier
                                .height(42.dp)
                                .clip(RoundedCornerShape(999.dp))
                                .background(if (active) theme.primary.copy(alpha = 0.28f) else surfaceElevated)
                                .border(1.5.dp, if (active) theme.accent else border, RoundedCornerShape(999.dp))
                                .clickable { onChange(settings.copy(themeId = theme.id)) }
                                .padding(horizontal = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(16.dp)
                                    .clip(RoundedCornerShape(999.dp))
                                    .background(theme.primary)
                                    .border(1.5.dp, theme.accent, RoundedCornerShape(999.dp)),
                            )
                            Text(
                                text = theme.label,
                                color = if (active) theme.accent else Color.White,
                                fontSize = 12.sp,
                                fontWeight = FontWeight.Bold,
                            )
                        }
                    }
                }
            }
        }

        // 1. PENGATURAN DASAR
        if (selectedCategory == SettingsCategory.ALL || selectedCategory == SettingsCategory.BASIC) {
            SettingsCard(
                title = "Pengaturan Dasar",
                subtitle = "Resolusi, FPS, bitrate, frame pacing, dan rasio layar",
                surface = surface,
                border = border,
                muted = muted,
            ) {
                // Resolusi video
                Text("Resolusi video", color = Color.White, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                val resOptions = listOf(
                    "auto" to "Auto",
                    "360p" to "360p",
                    "720p" to "720p",
                    "1080p" to "1080p",
                    "1440p" to "1440p",
                    "4k" to "4K",
                    "phone" to "Layar HP",
                    "custom" to "Custom",
                )
                ChipRowSelector(
                    options = resOptions,
                    selectedKey = settings.resPreset,
                    surfaceElevated = surfaceElevated,
                    border = border,
                    playGreen = playGreen,
                    accent = accent,
                    onSelect = { onChange(settings.copy(resPreset = it)) },
                )
                if (settings.resPreset == "custom") {
                    val wVal = settings.customWidth.toIntOrNull()
                    val hVal = settings.customHeight.toIntOrNull()
                    val valid = wVal != null && hVal != null && wVal in 320..3840 && hVal in 180..2160
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        OutlinedTextField(
                            value = settings.customWidth,
                            onValueChange = { txt ->
                                onChange(settings.copy(customWidth = txt.filter(Char::isDigit).take(4)))
                            },
                            label = { Text("Lebar (px)") },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                            modifier = Modifier.weight(1f),
                        )
                        OutlinedTextField(
                            value = settings.customHeight,
                            onValueChange = { txt ->
                                onChange(settings.copy(customHeight = txt.filter(Char::isDigit).take(4)))
                            },
                            label = { Text("Tinggi (px)") },
                            singleLine = true,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                            modifier = Modifier.weight(1f),
                        )
                    }
                    Text(
                        text = if (valid) {
                            val ew = (wVal!! and 1.inv()).coerceIn(320, 3840)
                            val eh = (hVal!! and 1.inv()).coerceIn(180, 2160)
                            "Resolusi custom aktif: ${ew} x ${eh}"
                        } else {
                            "Masukkan lebar 320-3840 dan tinggi 180-2160"
                        },
                        color = if (valid) accent else Color(0xFFF59E0B),
                        fontSize = 12.sp,
                    )
                }

                HorizontalDivider(color = border)

                // Kecepatan bingkai video
                val maxFpsCap = if (settings.unlockAllFps) 240 else panelHz.coerceIn(60, 120)
                Text(
                    text = "Kecepatan bingkai video (Maks ${maxFpsCap} fps)",
                    color = Color.White,
                    fontSize = 14.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                val fpsOptions = buildList {
                    add("30" to "30 fps")
                    add("45" to "45 fps")
                    add("60" to "60 fps")
                    if (maxFpsCap >= 90) add("90" to "90 fps")
                    if (maxFpsCap >= 120) add("120" to "120 fps")
                    if (settings.unlockAllFps) {
                        add("144" to "144 fps")
                        add("240" to "240 fps")
                    }
                    add("custom" to "Custom FPS")
                }
                ChipRowSelector(
                    options = fpsOptions,
                    selectedKey = settings.fpsPreset,
                    surfaceElevated = surfaceElevated,
                    border = border,
                    playGreen = playGreen,
                    accent = accent,
                    onSelect = { onChange(settings.copy(fpsPreset = it)) },
                )
                if (settings.fpsPreset == "custom") {
                    val fpsNum = settings.customFps.toIntOrNull()
                    val fpsValid = fpsNum != null && fpsNum in 15..maxFpsCap
                    OutlinedTextField(
                        value = settings.customFps,
                        onValueChange = { txt ->
                            onChange(settings.copy(customFps = txt.filter(Char::isDigit).take(3)))
                        },
                        label = { Text("Custom FPS (15-$maxFpsCap)") },
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Text(
                        text = if (fpsValid) {
                            "Target FPS custom: ${fpsNum} fps"
                        } else {
                            "Masukkan angka 15 sampai $maxFpsCap (aktifkan Buka Kunci FPS untuk hingga 240)"
                        },
                        color = if (fpsValid) accent else Color(0xFFF59E0B),
                        fontSize = 12.sp,
                    )
                }

                HorizontalDivider(color = border)

                // Kecepatan bit video
                SettingsToggleRow(
                    title = "Kecepatan bit otomatis (Dynamic ABR)",
                    subtitle = "Sesuaikan bitrate otomatis mengikuti kondisi jaringan",
                    checked = settings.autoBitrate,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(autoBitrate = it)) },
                )
                if (!settings.autoBitrate) {
                    val mbps = settings.manualBitrateMbps.coerceIn(1f, 100f)
                    val kbps = (mbps * 1000f).roundToInt()
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text("Kecepatan bit video (Manual)", color = Color.White, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                        Text(
                            text = "${String.format("%.1f", mbps)} Mbps ($kbps kbps)",
                            color = accent,
                            fontSize = 13.sp,
                            fontWeight = FontWeight.Bold,
                        )
                    }
                    Slider(
                        value = mbps,
                        onValueChange = { v ->
                            val snapped = (v * 2f).roundToInt() / 2f
                            onChange(settings.copy(manualBitrateMbps = snapped.coerceIn(1f, 100f)))
                        },
                        valueRange = 1f..100f,
                        colors = SliderDefaults.colors(
                            thumbColor = accent,
                            activeTrackColor = playGreen,
                            inactiveTrackColor = surfaceElevated,
                        ),
                    )
                    ChipRowSelector(
                        options = listOf("5" to "5 Mbps", "10" to "10 Mbps", "20" to "20 Mbps", "35" to "35 Mbps", "50" to "50 Mbps", "80" to "80 Mbps", "100" to "100 Mbps"),
                        selectedKey = mbps.roundToInt().toString(),
                        surfaceElevated = surfaceElevated,
                        border = border,
                        playGreen = playGreen,
                        accent = accent,
                        onSelect = { key ->
                            key.toFloatOrNull()?.let { onChange(settings.copy(manualBitrateMbps = it)) }
                        },
                    )
                }

                HorizontalDivider(color = border)

                // Video frame pacing
                Text("Video frame pacing", color = Color.White, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                val pacingOptions = listOf(
                    FramePacingMode.MIN_LATENCY to ("Latency Terendah (Raw)" to "Render langsung tanpa tunggu VSync, delay terkecil"),
                    FramePacingMode.BALANCED to ("Seimbang (Balanced)" to "Keseimbangan stabil antara kelancaran & respons cepat"),
                    FramePacingMode.PREFER_SMOOTHNESS_VSYNC to ("Utamakan Kehalusan (VSync)" to "Sinkronisasi Choreographer VSync untuk gerakan mulus"),
                    FramePacingMode.CAP_TO_FPS to ("Batasi Sesuai FPS" to "Tahan ritme tampilan sesuai target frame rate"),
                )
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    pacingOptions.forEach { (mode, info) ->
                        val active = settings.framePacing == mode
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp)
                                .clip(RoundedCornerShape(8.dp))
                                .background(if (active) playGreen.copy(alpha = 0.25f) else surfaceElevated)
                                .border(1.dp, if (active) accent else border, RoundedCornerShape(8.dp))
                                .clickable { onChange(settings.copy(framePacing = mode)) }
                                .padding(horizontal = 12.dp, vertical = 10.dp),
                        ) {
                            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(info.first, color = if (active) accent else Color.White, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                                Text(info.second, color = muted, fontSize = 11.sp)
                            }
                        }
                    }
                }

                HorizontalDivider(color = border)

                // Regangkan video ke layar penuh
                SettingsToggleRow(
                    title = "Regangkan video ke layar penuh",
                    subtitle = "Rentangkan gambar memenuhi seluruh tepi layar HP tanpa letterboxing",
                    checked = settings.stretchToFullscreen,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(stretchToFullscreen = it)) },
                )
            }
        }

        // 2. PENGATURAN AUDIO
        if (selectedCategory == SettingsCategory.ALL || selectedCategory == SettingsCategory.AUDIO) {
            SettingsCard(
                title = "Pengaturan Audio",
                subtitle = "Konfigurasi kanal suara surround dan equalizer sistem",
                surface = surface,
                border = border,
                muted = muted,
            ) {
                Text("Konfigurasi suara surround", color = Color.White, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                ChipRowSelector(
                    options = listOf(
                        "2" to "Stereo (2.0)",
                        "6" to "5.1 Surround",
                        "8" to "7.1 Surround",
                    ),
                    selectedKey = settings.surroundChannels.toString(),
                    surfaceElevated = surfaceElevated,
                    border = border,
                    playGreen = playGreen,
                    accent = accent,
                    onSelect = { key ->
                        key.toIntOrNull()?.let { onChange(settings.copy(surroundChannels = it)) }
                    },
                )
                HorizontalDivider(color = border)
                SettingsToggleRow(
                    title = "Aktifkan dukungan equalizer sistem",
                    subtitle = "Izinkan Dolby Atmos atau equalizer bawaan Android memproses audio game",
                    checked = settings.enableSystemEqualizer,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(enableSystemEqualizer = it)) },
                )
            }
        }

        // 3. SETELAN GAMEPAD
        if (selectedCategory == SettingsCategory.ALL || selectedCategory == SettingsCategory.GAMEPAD) {
            SettingsCard(
                title = "Setelan Gamepad",
                subtitle = if (detectedGamepadCount > 0) {
                    "$detectedGamepadCount gamepad fisik terdeteksi"
                } else {
                    "Kalibrasi stik analog, driver USB, mouse emulasi, rumble & gyro"
                },
                surface = surface,
                border = border,
                muted = muted,
            ) {
                // Deadzone slider
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("Sesuaikan zona mati stik analog", color = Color.White, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                    Text("${settings.deadzonePct}%", color = accent, fontSize = 14.sp, fontWeight = FontWeight.Bold)
                }
                Slider(
                    value = settings.deadzonePct.toFloat(),
                    onValueChange = { v -> onChange(settings.copy(deadzonePct = v.roundToInt().coerceIn(1, 30))) },
                    valueRange = 1f..30f,
                    steps = 28,
                    colors = SliderDefaults.colors(
                        thumbColor = accent,
                        activeTrackColor = playGreen,
                        inactiveTrackColor = surfaceElevated,
                    ),
                )

                HorizontalDivider(color = border)
                SettingsToggleRow(
                    title = "Deteksi kehadiran gamepad otomatis",
                    subtitle = "Pantau kontroler Bluetooth/USB yang tersambung secara otomatis",
                    checked = settings.autoDetectGamepad,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(autoDetectGamepad = it)) },
                )
                SettingsToggleRow(
                    title = "Xbox 360/One driver gamepad USB",
                    subtitle = "Aktifkan rute driver USB OTG khusus untuk stik Xbox kabel",
                    checked = settings.usbXboxDriverEnabled,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(usbXboxDriverEnabled = it)) },
                )
                SettingsToggleRow(
                    title = "Ganti dukungan gamepad Xbox asli",
                    subtitle = "Timpa driver bawaan Android jika stik USB sudah dikenali sistem",
                    checked = settings.overrideNativeXbox,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(overrideNativeXbox = it)) },
                )
                SettingsToggleRow(
                    title = "Emulasi mouse melalui gamepad",
                    subtitle = "Tahan tombol Start 1.5 detik untuk kendalikan kursor dengan stik",
                    checked = settings.gamepadMouseEmulation,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(gamepadMouseEmulation = it)) },
                )
                SettingsToggleRow(
                    title = "Use an analog stick to scroll",
                    subtitle = "Gunakan stik kanan untuk menggulir halaman saat mode mouse aktif",
                    checked = settings.analogStickScroll,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(analogStickScroll = it)) },
                )
                SettingsToggleRow(
                    title = "Meniru dukungan gemuruh dengan getaran",
                    subtitle = "Teruskan sinyal rumble Xbox dari PC menjadi getaran motor HP",
                    checked = settings.emulateRumbleWithPhoneVibration,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(emulateRumbleWithPhoneVibration = it)) },
                )
                SettingsToggleRow(
                    title = "Balikkan tombol wajah",
                    subtitle = "Tukar tata letak A dengan B serta X dengan Y (gaya Nintendo)",
                    checked = settings.swapFaceButtons,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(swapFaceButtons = it)) },
                )
                SettingsToggleRow(
                    title = "Selalu kendalikan mouse dengan touchpad",
                    subtitle = "Gunakan touchpad kontroler DualShock/DualSense sebagai trackpad mouse",
                    checked = settings.touchpadAsMouse,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(touchpadAsMouse = it)) },
                )
                SettingsToggleRow(
                    title = "Perbolehkan penggunaan sensor motion gamepad",
                    subtitle = "Baca sensor gyroscope kontroler untuk bidikan atau arah kursor",
                    checked = settings.enableMotionSensors,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(enableMotionSensors = it)) },
                )
                SettingsToggleRow(
                    title = "Emulasikan dukungan sensor motion gamepad",
                    subtitle = "Gunakan gyroscope bawaan HP bila kontroler tidak memiliki sensor gerak (default OFF)",
                    checked = settings.emulateMotionWithPhoneGyro,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(emulateMotionWithPhoneGyro = it)) },
                )
                HorizontalDivider(color = border)
                SensitivityControlBlock(
                    title = "Sensitivitas Gyro",
                    value = settings.gyroSensitivity,
                    surfaceElevated = surfaceElevated,
                    border = border,
                    playGreen = playGreen,
                    accent = accent,
                    onValueChange = { onChange(settings.copy(gyroSensitivity = it)) },
                )
            }
        }

        // 4. PENGATURAN MASUKAN
        if (selectedCategory == SettingsCategory.ALL || selectedCategory == SettingsCategory.INPUT) {
            SettingsCard(
                title = "Pengaturan Masukan",
                subtitle = "Perilaku layar sentuh dan tombol tambahan mouse",
                surface = surface,
                border = border,
                muted = muted,
            ) {
                SettingsToggleRow(
                    title = "Gunakan layar sentuh sebagai trackpad",
                    subtitle = "Geser 1 jari gerakkan kursor relatif, ketuk klik kiri, 2 jari klik kanan/scroll",
                    checked = settings.touchscreenAsTrackpad,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { checked ->
                        onChange(
                            settings.copy(
                                touchscreenAsTrackpad = checked,
                                remoteDesktopMouseMode = if (checked) false else settings.remoteDesktopMouseMode,
                            ),
                        )
                    },
                )
                SettingsToggleRow(
                    title = "Aktifkan tombol mouse mundur dan maju",
                    subtitle = "Kirim tombol samping Back & Forward dari mouse fisik ke PC",
                    checked = settings.enableMouseBackForward,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(enableMouseBackForward = it)) },
                )
                SettingsToggleRow(
                    title = "Mode mouse desktop jarak jauh",
                    subtitle = "Ketuk langsung posisi layar untuk memindahkan & mengeklik kursor secara absolut",
                    checked = settings.remoteDesktopMouseMode,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { checked ->
                        onChange(
                            settings.copy(
                                remoteDesktopMouseMode = checked,
                                touchscreenAsTrackpad = if (checked) false else settings.touchscreenAsTrackpad,
                            ),
                        )
                    },
                )
            }
        }

        // 5. PENGATURAN KONTROL DI LAYAR
        if (selectedCategory == SettingsCategory.ALL || selectedCategory == SettingsCategory.ONSCREEN) {
            SettingsCard(
                title = "Pengaturan Kontrol di Layar",
                subtitle = "Tampilan overlay gamepad virtual, haptik, L3/R3, dan tombol Guide",
                surface = surface,
                border = border,
                muted = muted,
            ) {
                SettingsToggleRow(
                    title = "Tampilkan kontrol di layar",
                    subtitle = "Tampilkan tombol virtual Xbox transparan di atas layar stream",
                    checked = settings.showOnScreenControls,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(showOnScreenControls = it)) },
                )
                SettingsToggleRow(
                    title = "Aktifkan getaran",
                    subtitle = "Berikan umpan balik getar haptik saat menekan tombol kontrol di layar",
                    checked = settings.onScreenHaptic,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(onScreenHaptic = it)) },
                )
                SettingsToggleRow(
                    title = "Hanya tampilkan L3 dan R3",
                    subtitle = "Sembunyikan tombol lain dan sisakan L3/R3 sebagai pelengkap stik fisik",
                    checked = settings.onlyL3R3,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(onlyL3R3 = it)) },
                )
                SettingsToggleRow(
                    title = "Show Guide Button",
                    subtitle = "Tampilkan tombol tengah Xbox Guide (0x0400) pada kontrol layar",
                    checked = settings.showGuideButton,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(showGuideButton = it)) },
                )
                HorizontalDivider(color = border)
                SensitivityControlBlock(
                    title = "Sensitivitas Kamera Layar (Touch-Look)",
                    value = settings.cameraSensitivity,
                    surfaceElevated = surfaceElevated,
                    border = border,
                    playGreen = playGreen,
                    accent = accent,
                    onValueChange = { onChange(settings.copy(cameraSensitivity = it)) },
                )
                Button(
                    onClick = onOpenLayoutEditor,
                    modifier = Modifier.fillMaxWidth().height(46.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = playGreen, contentColor = Color.White),
                    shape = RoundedCornerShape(8.dp),
                ) {
                    Text("Buka Editor Layout Controller (Pro)", fontWeight = FontWeight.Bold)
                }
            }
        }

        // 6. PENGATURAN LANJUTAN
        if (selectedCategory == SettingsCategory.ALL || selectedCategory == SettingsCategory.ADVANCED) {
            SettingsCard(
                title = "Pengaturan Lanjutan",
                subtitle = "Refresh rate, codec video, HDR, full range, dan statistik latency",
                surface = surface,
                border = border,
                muted = muted,
            ) {
                SettingsToggleRow(
                    title = "Buka kunci semua frekuensi gambar yang memungkinkan",
                    subtitle = "Buka pilihan hingga 240 FPS melewati batas default refresh rate layar",
                    checked = settings.unlockAllFps,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(unlockAllFps = it)) },
                )
                SettingsToggleRow(
                    title = "Izinkan pengurangan kecepatan penyegaran",
                    subtitle = "Sesuaikan Hz layar Android mengikuti FPS stream agar stabil dan hemat daya",
                    checked = settings.allowRefreshRateDrop,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(allowRefreshRateDrop = it)) },
                )
                SettingsToggleRow(
                    title = "Nonaktifkan pesan peringatan",
                    subtitle = "Sembunyikan banner peringatan koneksi atau recovery saat sedang bermain",
                    checked = settings.disableWarnings,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(disableWarnings = it)) },
                )

                HorizontalDivider(color = border)
                Text("Ganti setelan codec", color = Color.White, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                ChipRowSelector(
                    options = listOf(
                        "auto" to "Otomatis",
                        "h264" to "H.264",
                        "hevc" to if (decoderCaps.supportsHevc) "HEVC (H.265)" else "HEVC (Fallback)",
                        "jpeg" to "JPEG",
                    ),
                    selectedKey = settings.codecPref,
                    surfaceElevated = surfaceElevated,
                    border = border,
                    playGreen = playGreen,
                    accent = accent,
                    onSelect = { onChange(settings.copy(codecPref = it)) },
                )

                HorizontalDivider(color = border)
                SettingsToggleRow(
                    title = "Aktifkan HDR (Experimental)",
                    subtitle = "Gunakan profil 10-bit HDR10 dengan fallback otomatis ke SDR bila tidak didukung",
                    checked = settings.enableHdr,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(enableHdr = it)) },
                )
                SettingsToggleRow(
                    title = "Paksa full range video (Experimental)",
                    subtitle = "Gunakan rentang warna penuh 0-255 untuk hitam lebih pekat dan warna tajam",
                    checked = settings.forceFullRange,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(forceFullRange = it)) },
                )
                SettingsToggleRow(
                    title = "Show performance stats while streaming",
                    subtitle = "Tampilkan overlay metrik FPS, ping RTT, decode ms, dan packet loss di kanan atas",
                    checked = settings.showPerfStats,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(showPerfStats = it)) },
                )
                SettingsToggleRow(
                    title = "Show latency message after streaming",
                    subtitle = "Tampilkan ringkasan rata-rata latency & frame drop setelah sesi ditutup",
                    checked = settings.showPostStreamLatency,
                    muted = muted,
                    accent = accent,
                    playGreen = playGreen,
                    onCheckedChange = { onChange(settings.copy(showPostStreamLatency = it)) },
                )
            }
        }
    }
}

@Composable
private fun SensitivityControlBlock(
    title: String,
    value: Float,
    surfaceElevated: Color,
    border: Color,
    playGreen: Color,
    accent: Color,
    onValueChange: (Float) -> Unit,
) {
    val presets = listOf(
        "0.6" to "Slow",
        "1.0" to "Medium",
        "1.5" to "Fast",
        "2.2" to "Pro",
    )
    val selectedKey = presets.minByOrNull { kotlin.math.abs(it.first.toFloat() - value) }
        ?.takeIf { kotlin.math.abs(it.first.toFloat() - value) < 0.08f }?.first ?: ""
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(title, color = Color.White, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
            Text(
                text = "${String.format(java.util.Locale.US, "%.2f", value)}x",
                color = accent,
                fontSize = 13.sp,
                fontWeight = FontWeight.Bold,
            )
        }
        ChipRowSelector(
            options = presets,
            selectedKey = selectedKey,
            surfaceElevated = surfaceElevated,
            border = border,
            playGreen = playGreen,
            accent = accent,
            onSelect = { key -> key.toFloatOrNull()?.let(onValueChange) },
        )
        Slider(
            value = value.coerceIn(0.3f, 3.0f),
            onValueChange = { v ->
                val snapped = (v * 20f).roundToInt() / 20f
                onValueChange(snapped.coerceIn(0.3f, 3.0f))
            },
            valueRange = 0.3f..3.0f,
            colors = SliderDefaults.colors(
                thumbColor = accent,
                activeTrackColor = playGreen,
                inactiveTrackColor = surfaceElevated,
            ),
        )
    }
}

@Composable
private fun SettingsCard(
    title: String,
    subtitle: String,
    surface: Color,
    border: Color,
    muted: Color,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(surface)
            .border(1.dp, border, RoundedCornerShape(12.dp))
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, color = Color.White, fontSize = 16.sp, fontWeight = FontWeight.Bold)
            Text(subtitle, color = muted, fontSize = 12.sp)
        }
        content()
    }
}

@Composable
private fun SettingsToggleRow(
    title: String,
    subtitle: String,
    checked: Boolean,
    muted: Color,
    accent: Color,
    playGreen: Color,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable { onCheckedChange(!checked) }
            .padding(vertical = 2.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(
            modifier = Modifier
                .weight(1f)
                .padding(end = 12.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(title, color = Color.White, fontSize = 14.sp, fontWeight = FontWeight.Medium)
            Text(subtitle, color = muted, fontSize = 11.sp, lineHeight = 15.sp)
        }
        Switch(
            checked = checked,
            onCheckedChange = onCheckedChange,
            colors = SwitchDefaults.colors(
                checkedThumbColor = Color.White,
                checkedTrackColor = playGreen,
                checkedBorderColor = accent,
            ),
        )
    }
}

@Composable
private fun ChipRowSelector(
    options: List<Pair<String, String>>,
    selectedKey: String,
    surfaceElevated: Color,
    border: Color,
    playGreen: Color,
    accent: Color,
    onSelect: (String) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        options.forEach { (key, label) ->
            val active = selectedKey == key
            Box(
                modifier = Modifier
                    .height(42.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .background(if (active) playGreen.copy(alpha = 0.28f) else surfaceElevated)
                    .border(1.dp, if (active) accent else border, RoundedCornerShape(8.dp))
                    .clickable { onSelect(key) }
                    .padding(horizontal = 14.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = label,
                    color = if (active) accent else Color.White,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.Bold,
                )
            }
        }
    }
}
