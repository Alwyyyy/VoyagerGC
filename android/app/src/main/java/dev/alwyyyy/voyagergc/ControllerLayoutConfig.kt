package dev.alwyyyy.voyagergc

import android.content.SharedPreferences
import org.json.JSONArray
import org.json.JSONObject

enum class ControllerIcon(val label: String) {
    TEXT("Teks"),
    FIRE("Tembak"),
    AIM("Bidik"),
    SPRINT("Lari"),
    JUMP("Lompat"),
    CROUCH("Jongkok"),
    RELOAD("Reload"),
    INTERACT("Aksi"),
    MELEE("Melee"),
    HEAL("Heal"),
    GRENADE("Granat"),
    SWAP("Senjata"),
    MENU("Menu"),
    VIEW("Map"),
    GUIDE("Xbox"),
}

enum class VirtualControlId(
    val defaultLabel: String,
    val xusbBit: Int,
    val isLeftTrigger: Boolean = false,
    val isRightTrigger: Boolean = false,
) {
    LT("LT", 0, isLeftTrigger = true),
    RT("RT", 0, isRightTrigger = true),
    LB("LB", 0x0100),
    RB("RB", 0x0200),
    L3("L3", 0x0040),
    R3("R3", 0x0080),
    A("A", 0x1000),
    B("B", 0x2000),
    X("X", 0x4000),
    Y("Y", 0x8000),
    DPAD_UP("U", 0x0001),
    DPAD_DOWN("D", 0x0002),
    DPAD_LEFT("L", 0x0004),
    DPAD_RIGHT("R", 0x0008),
    VIEW("VIEW", 0x0020),
    MENU("MENU", 0x0010),
    GUIDE("XBOX", 0x0400),
}

data class VirtualButtonConfig(
    val id: VirtualControlId,
    val xFrac: Float,
    val yFrac: Float,
    val sizeDp: Float = 52f,
    val opacity: Float = 0.78f,
    val icon: ControllerIcon = ControllerIcon.TEXT,
    val followCamera: Boolean = false,
    val visible: Boolean = true,
)

data class CameraZoneConfig(
    val enabled: Boolean = false,
    val leftFrac: Float = 0.45f,
    val topFrac: Float = 0.12f,
    val rightFrac: Float = 0.99f,
    val bottomFrac: Float = 0.98f,
    val opacity: Float = 0.24f,
)

data class ControllerLayoutState(
    val presetName: String = "classic", // classic, shooter, custom
    val leftStickX: Float = 0.12f,
    val leftStickY: Float = 0.76f,
    val leftStickSizeDp: Float = 118f,
    val leftStickOpacity: Float = 0.8f,
    val rightStickVisible: Boolean = true,
    val rightStickX: Float = 0.71f,
    val rightStickY: Float = 0.78f,
    val rightStickSizeDp: Float = 102f,
    val rightStickOpacity: Float = 0.8f,
    val cameraZone: CameraZoneConfig = CameraZoneConfig(),
    val buttons: List<VirtualButtonConfig> = classicPreset().buttons,
) {
    fun save(prefs: SharedPreferences, profile: Int = 0) {
        val root = JSONObject().apply {
            put("presetName", presetName)
            put("leftStickX", leftStickX.toDouble())
            put("leftStickY", leftStickY.toDouble())
            put("leftStickSizeDp", leftStickSizeDp.toDouble())
            put("leftStickOpacity", leftStickOpacity.toDouble())
            put("rightStickOpacity", rightStickOpacity.toDouble())
            put("rightStickVisible", rightStickVisible)
            put("rightStickX", rightStickX.toDouble())
            put("rightStickY", rightStickY.toDouble())
            put("rightStickSizeDp", rightStickSizeDp.toDouble())
            put(
                "cameraZone",
                JSONObject().apply {
                    put("enabled", cameraZone.enabled)
                    put("opacity", cameraZone.opacity.toDouble())
                    put("leftFrac", cameraZone.leftFrac.toDouble())
                    put("topFrac", cameraZone.topFrac.toDouble())
                    put("rightFrac", cameraZone.rightFrac.toDouble())
                    put("bottomFrac", cameraZone.bottomFrac.toDouble())
                },
            )
            val arr = JSONArray()
            buttons.forEach { b ->
                arr.put(
                    JSONObject().apply {
                        put("id", b.id.name)
                        put("xFrac", b.xFrac.toDouble())
                        put("yFrac", b.yFrac.toDouble())
                        put("sizeDp", b.sizeDp.toDouble())
                        put("opacity", b.opacity.toDouble())
                        put("icon", b.icon.name)
                        put("followCamera", b.followCamera)
                        put("visible", b.visible)
                    },
                )
            }
            put("buttons", arr)
        }
        prefs.edit().putString(profileKey(profile), root.toString()).apply()
    }

    companion object {
        private const val PREF_KEY = "voyager_controller_layout_v3"

        fun shooterPreset(): ControllerLayoutState = ControllerLayoutState(
            presetName = "shooter",
            leftStickX = 0.14f,
            leftStickY = 0.74f,
            leftStickSizeDp = 122f,
            rightStickVisible = false,
            rightStickX = 0.72f,
            rightStickY = 0.76f,
            rightStickSizeDp = 104f,
            cameraZone = CameraZoneConfig(
                enabled = true,
                leftFrac = 0.44f,
                topFrac = 0.12f,
                rightFrac = 0.99f,
                bottomFrac = 0.98f,
            ),
            buttons = listOf(
                // Right-side primary shooter controls
                VirtualButtonConfig(VirtualControlId.RT, 0.86f, 0.68f, 70f, 0.86f, ControllerIcon.FIRE, followCamera = true),
                VirtualButtonConfig(VirtualControlId.LT, 0.91f, 0.42f, 58f, 0.82f, ControllerIcon.AIM, followCamera = true),
                VirtualButtonConfig(VirtualControlId.X, 0.74f, 0.80f, 52f, 0.78f, ControllerIcon.RELOAD),
                VirtualButtonConfig(VirtualControlId.A, 0.87f, 0.87f, 52f, 0.78f, ControllerIcon.JUMP),
                VirtualButtonConfig(VirtualControlId.B, 0.76f, 0.62f, 50f, 0.76f, ControllerIcon.CROUCH),
                VirtualButtonConfig(VirtualControlId.Y, 0.65f, 0.86f, 48f, 0.75f, ControllerIcon.SWAP),
                VirtualButtonConfig(VirtualControlId.RB, 0.79f, 0.40f, 48f, 0.74f, ControllerIcon.INTERACT),
                VirtualButtonConfig(VirtualControlId.R3, 0.66f, 0.68f, 48f, 0.74f, ControllerIcon.MELEE),

                // Left-side shooter movement & utility controls
                VirtualButtonConfig(VirtualControlId.L3, 0.14f, 0.43f, 52f, 0.78f, ControllerIcon.SPRINT),
                VirtualButtonConfig(VirtualControlId.LB, 0.08f, 0.27f, 48f, 0.74f, ControllerIcon.GRENADE),

                // Compact D-Pad cluster
                VirtualButtonConfig(VirtualControlId.DPAD_UP, 0.30f, 0.65f, 40f, 0.68f, ControllerIcon.HEAL),
                VirtualButtonConfig(VirtualControlId.DPAD_DOWN, 0.30f, 0.85f, 40f, 0.68f, ControllerIcon.TEXT),
                VirtualButtonConfig(VirtualControlId.DPAD_LEFT, 0.24f, 0.75f, 40f, 0.68f, ControllerIcon.TEXT),
                VirtualButtonConfig(VirtualControlId.DPAD_RIGHT, 0.36f, 0.75f, 40f, 0.68f, ControllerIcon.TEXT),

                // Center utility
                VirtualButtonConfig(VirtualControlId.VIEW, 0.45f, 0.90f, 44f, 0.66f, ControllerIcon.VIEW),
                VirtualButtonConfig(VirtualControlId.MENU, 0.55f, 0.90f, 44f, 0.66f, ControllerIcon.MENU),
                VirtualButtonConfig(VirtualControlId.GUIDE, 0.50f, 0.80f, 46f, 0.74f, ControllerIcon.GUIDE, visible = false),
            ),
        )

        fun classicPreset(): ControllerLayoutState = ControllerLayoutState(
            presetName = "classic",
            leftStickX = 0.12f,
            leftStickY = 0.76f,
            leftStickSizeDp = 118f,
            rightStickVisible = true,
            rightStickX = 0.71f,
            rightStickY = 0.78f,
            rightStickSizeDp = 102f,
            cameraZone = CameraZoneConfig(enabled = false),
            buttons = listOf(
                VirtualButtonConfig(VirtualControlId.LT, 0.07f, 0.24f, 50f, 0.78f, ControllerIcon.TEXT),
                VirtualButtonConfig(VirtualControlId.LB, 0.15f, 0.24f, 50f, 0.78f, ControllerIcon.TEXT),
                VirtualButtonConfig(VirtualControlId.L3, 0.23f, 0.24f, 46f, 0.72f, ControllerIcon.TEXT),
                VirtualButtonConfig(VirtualControlId.R3, 0.77f, 0.24f, 46f, 0.72f, ControllerIcon.TEXT),
                VirtualButtonConfig(VirtualControlId.RB, 0.85f, 0.24f, 50f, 0.78f, ControllerIcon.TEXT),
                VirtualButtonConfig(VirtualControlId.RT, 0.93f, 0.24f, 50f, 0.78f, ControllerIcon.TEXT),

                VirtualButtonConfig(VirtualControlId.Y, 0.89f, 0.61f, 48f, 0.82f, ControllerIcon.TEXT),
                VirtualButtonConfig(VirtualControlId.X, 0.83f, 0.73f, 48f, 0.82f, ControllerIcon.TEXT),
                VirtualButtonConfig(VirtualControlId.B, 0.95f, 0.73f, 48f, 0.82f, ControllerIcon.TEXT),
                VirtualButtonConfig(VirtualControlId.A, 0.89f, 0.85f, 48f, 0.82f, ControllerIcon.TEXT),

                VirtualButtonConfig(VirtualControlId.DPAD_UP, 0.27f, 0.64f, 42f, 0.74f, ControllerIcon.TEXT),
                VirtualButtonConfig(VirtualControlId.DPAD_DOWN, 0.27f, 0.86f, 42f, 0.74f, ControllerIcon.TEXT),
                VirtualButtonConfig(VirtualControlId.DPAD_LEFT, 0.21f, 0.75f, 42f, 0.74f, ControllerIcon.TEXT),
                VirtualButtonConfig(VirtualControlId.DPAD_RIGHT, 0.33f, 0.75f, 42f, 0.74f, ControllerIcon.TEXT),

                VirtualButtonConfig(VirtualControlId.VIEW, 0.45f, 0.89f, 46f, 0.70f, ControllerIcon.VIEW),
                VirtualButtonConfig(VirtualControlId.MENU, 0.55f, 0.89f, 46f, 0.70f, ControllerIcon.MENU),
                VirtualButtonConfig(VirtualControlId.GUIDE, 0.50f, 0.78f, 46f, 0.74f, ControllerIcon.GUIDE, visible = false),
            ),
        )

        private fun profileKey(profile: Int): String = if (profile == 0) PREF_KEY else "${PREF_KEY}_$profile"

        fun load(prefs: SharedPreferences, profile: Int = 0): ControllerLayoutState {
            val raw = prefs.getString(profileKey(profile), null) ?: return classicPreset()
            return runCatching {
                val obj = JSONObject(raw)
                val cz = obj.optJSONObject("cameraZone")
                val camZone = if (cz != null) {
                    CameraZoneConfig(
                        opacity = cz.optDouble("opacity", 0.24).toFloat().coerceIn(0.05f, 0.8f),
                        enabled = cz.optBoolean("enabled", false),
                        leftFrac = cz.optDouble("leftFrac", 0.44).toFloat().coerceIn(0f, 0.9f),
                        topFrac = cz.optDouble("topFrac", 0.12).toFloat().coerceIn(0f, 0.9f),
                        rightFrac = cz.optDouble("rightFrac", 0.99).toFloat().coerceIn(0.1f, 1f),
                        bottomFrac = cz.optDouble("bottomFrac", 0.98).toFloat().coerceIn(0.1f, 1f),
                    )
                } else {
                    CameraZoneConfig()
                }
                val defaults = classicPreset().buttons.associateBy { it.id }
                val parsed = mutableMapOf<VirtualControlId, VirtualButtonConfig>()
                val arr = obj.optJSONArray("buttons")
                if (arr != null) {
                    for (i in 0 until arr.length()) {
                        val b = arr.optJSONObject(i) ?: continue
                        val id = runCatching { VirtualControlId.valueOf(b.optString("id")) }.getOrNull() ?: continue
                        val icon = runCatching { ControllerIcon.valueOf(b.optString("icon")) }.getOrDefault(ControllerIcon.TEXT)
                        parsed[id] = VirtualButtonConfig(
                            id = id,
                            xFrac = b.optDouble("xFrac", 0.5).toFloat().coerceIn(0.04f, 0.96f),
                            yFrac = b.optDouble("yFrac", 0.5).toFloat().coerceIn(0.06f, 0.94f),
                            sizeDp = b.optDouble("sizeDp", 52.0).toFloat().coerceIn(34f, 96f),
                            opacity = b.optDouble("opacity", 0.78).toFloat().coerceIn(0.2f, 1f),
                            icon = icon,
                            followCamera = b.optBoolean("followCamera", false),
                            visible = b.optBoolean("visible", true),
                        )
                    }
                }
                val mergedButtons = VirtualControlId.entries.mapNotNull { id -> parsed[id] ?: defaults[id] }
                ControllerLayoutState(
                    presetName = obj.optString("presetName", "classic"),
                    leftStickOpacity = obj.optDouble("leftStickOpacity", 0.8).toFloat().coerceIn(0.2f, 1f),
                    rightStickOpacity = obj.optDouble("rightStickOpacity", 0.8).toFloat().coerceIn(0.2f, 1f),
                    leftStickX = obj.optDouble("leftStickX", 0.12).toFloat().coerceIn(0.06f, 0.94f),
                    leftStickY = obj.optDouble("leftStickY", 0.76).toFloat().coerceIn(0.1f, 0.92f),
                    leftStickSizeDp = obj.optDouble("leftStickSizeDp", 118.0).toFloat().coerceIn(80f, 170f),
                    rightStickVisible = obj.optBoolean("rightStickVisible", true),
                    rightStickX = obj.optDouble("rightStickX", 0.71).toFloat().coerceIn(0.06f, 0.94f),
                    rightStickY = obj.optDouble("rightStickY", 0.78).toFloat().coerceIn(0.1f, 0.92f),
                    rightStickSizeDp = obj.optDouble("rightStickSizeDp", 102.0).toFloat().coerceIn(76f, 160f),
                    cameraZone = camZone,
                    buttons = mergedButtons,
                )
            }.getOrElse { classicPreset() }
        }
    }
}
