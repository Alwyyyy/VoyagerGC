package dev.alwyyyy.voyagergc

import android.content.Context
import android.os.Build
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.view.HapticFeedbackConstants
import android.view.View
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.roundToInt

/**
 * Modern tactile mobile-shooter & customizable Xbox virtual controller overlay.
 * Features:
 * - Depth/3D press-in tactile buttons with customizable vector action icons
 * - Right-screen Touch-Look Camera Zone mapped cleanly to Right Analog Stick
 * - Per-button "Ikut Gerak Kamera" (Aim-While-Shooting) support
 * - Full interactive Pro Layout Editor (drag, resize, opacity, icon swap, camera zone resize, presets)
 * - Companion Only-L3/R3 mode + Guide button + Background Trackpad/Direct Mouse layer
 */
@Composable
fun VirtualGamepadOverlay(
    modifier: Modifier = Modifier,
    layout: ControllerLayoutState,
    onLayoutChanged: (ControllerLayoutState) -> Unit,
    editMode: Boolean = false,
    onExitEditMode: () -> Unit = {},
    showOnScreenControls: Boolean = true,
    onlyL3R3: Boolean = false,
    showGuideButton: Boolean = false,
    enableHaptic: Boolean = true,
    swapFaceButtons: Boolean = false,
    deadzonePct: Int = 8,
    cameraSensitivity: Float = 1.0f,
    autoSprintForward: Boolean = false,
    sprintLockPopup: Boolean = false,
    autoSprintButton: String = "L3",
    autoSprintBehavior: String = "hold",
    strings: VoyagerStrings = stringsFor(AppLanguage.EN),
    themePrimary: Color = Color(0xFF2563EB),
    themeAccent: Color = Color(0xFF38BDF8),
    touchscreenAsTrackpad: Boolean = false,
    remoteDesktopMouseMode: Boolean = false,
    onGamepadState: (MobileGamepadState) -> Unit,
    onMouseInput: (dx: Int, dy: Int, absX: Int, absY: Int, isAbsolute: Boolean, buttons: Int, wheelY: Int) -> Unit = { _, _, _, _, _, _, _ -> },
) {
    val state = remember { MobileGamepadState() }
    var manualButtonsMask by remember { mutableIntStateOf(0) }
    var manualLeftTrigger by remember { mutableIntStateOf(0) }
    var manualRightTrigger by remember { mutableIntStateOf(0) }
    var manualLeftStickX by remember { mutableStateOf<Short>(0) }
    var manualLeftStickY by remember { mutableStateOf<Short>(0) }

    var autoSprintEngaged by remember { mutableStateOf(false) }
    var prevLogicalSprinting by remember { mutableStateOf(false) }
    var sprintLocked by remember { mutableStateOf(false) }
    var thresholdSprinting by remember { mutableStateOf(false) }
    var leftStickDragging by remember { mutableStateOf(false) }
    var showLockPopupDuringDrag by remember { mutableStateOf(false) }
    var lockZoneHovered by remember { mutableStateOf(false) }

    val ctx = LocalContext.current
    val view = LocalView.current
    val vibrator = remember(ctx) { resolveVibrator(ctx) }
    val density = LocalDensity.current
    val scope = rememberCoroutineScope()
    val deadzone = (deadzonePct.coerceIn(1, 30)) / 100f
    var camDecayJob by remember { mutableStateOf<Job?>(null) }
    var sprintPulseJob by remember { mutableStateOf<Job?>(null) }

    // Editor selection state
    var selectedBtnId by remember { mutableStateOf<VirtualControlId?>(VirtualControlId.RT) }
    var editingCameraZone by remember { mutableStateOf(false) }

    fun hapticTap(strong: Boolean = false) {
        if (!enableHaptic) return
        triggerControlHaptic(vibrator, view, strong)
    }

    fun resolveBit(id: VirtualControlId): Int = when (id) {
        VirtualControlId.A -> if (swapFaceButtons) 0x2000 else 0x1000
        VirtualControlId.B -> if (swapFaceButtons) 0x1000 else 0x2000
        VirtualControlId.X -> if (swapFaceButtons) 0x8000 else 0x4000
        VirtualControlId.Y -> if (swapFaceButtons) 0x4000 else 0x8000
        else -> id.xusbBit
    }

    fun resolveSprintControl(): VirtualControlId =
        VirtualControlId.entries.firstOrNull { it.name == autoSprintButton } ?: VirtualControlId.L3

    fun emit() {
        val sprintCtrl = resolveSprintControl()
        val addBit = if (autoSprintEngaged && !sprintCtrl.isLeftTrigger && !sprintCtrl.isRightTrigger) {
            resolveBit(sprintCtrl)
        } else {
            0
        }
        val addLt = if (autoSprintEngaged && sprintCtrl.isLeftTrigger) 255 else 0
        val addRt = if (autoSprintEngaged && sprintCtrl.isRightTrigger) 255 else 0
        state.buttonsMask = manualButtonsMask or addBit
        state.leftTrigger = maxOf(manualLeftTrigger, addLt)
        state.rightTrigger = maxOf(manualRightTrigger, addRt)
        state.leftStickX = if (sprintLocked) 0 else manualLeftStickX
        state.leftStickY = if (sprintLocked) Short.MAX_VALUE else manualLeftStickY
        onGamepadState(state.copy())
    }

    fun updateLogicalSprinting(sprinting: Boolean) {
        if (sprinting == prevLogicalSprinting) return
        prevLogicalSprinting = sprinting
        if (autoSprintBehavior == "pulse") {
            if (sprinting) {
                sprintPulseJob?.cancel()
                sprintPulseJob = scope.launch {
                    autoSprintEngaged = true
                    emit()
                    delay(95L)
                    autoSprintEngaged = false
                    emit()
                }
            } else {
                sprintPulseJob?.cancel()
                autoSprintEngaged = false
                emit()
            }
        } else {
            sprintPulseJob?.cancel()
            autoSprintEngaged = sprinting
            emit()
        }
    }

    fun resolveTextLabel(id: VirtualControlId): String = when (id) {
        VirtualControlId.A -> if (swapFaceButtons) "B" else "A"
        VirtualControlId.B -> if (swapFaceButtons) "A" else "B"
        VirtualControlId.X -> if (swapFaceButtons) "Y" else "X"
        VirtualControlId.Y -> if (swapFaceButtons) "X" else "Y"
        else -> id.defaultLabel
    }

    fun setControlPressed(id: VirtualControlId, pressed: Boolean) {
        if (id.isLeftTrigger) {
            val v = if (pressed) 255 else 0
            if (v != manualLeftTrigger) {
                if (pressed) hapticTap(true)
                manualLeftTrigger = v
                emit()
            }
            return
        }
        if (id.isRightTrigger) {
            val v = if (pressed) 255 else 0
            if (v != manualRightTrigger) {
                if (pressed) hapticTap(true)
                manualRightTrigger = v
                emit()
            }
            return
        }
        val bit = resolveBit(id)
        val next = if (pressed) manualButtonsMask or bit else manualButtonsMask and bit.inv()
        if (next != manualButtonsMask) {
            if (pressed) hapticTap(id == VirtualControlId.L3 || id == VirtualControlId.R3 || id == VirtualControlId.GUIDE)
            manualButtonsMask = next
            emit()
        }
    }

    fun applyDeadzone(raw: Float): Short {
        val v = if (abs(raw) < deadzone) 0f else raw.coerceIn(-1f, 1f)
        return (v * Short.MAX_VALUE).roundToInt().toShort()
    }

    // Converts right-screen touch-look drag delta into smooth Right Analog Stick velocity.
    fun feedCameraDrag(dxPx: Float, dyPx: Float) {
        val basePx = with(density) { 18.dp.toPx() }.coerceAtLeast(10f)
        val sens = cameraSensitivity.coerceIn(0.3f, 3.0f)
        val nx = ((dxPx / basePx) * sens).coerceIn(-1f, 1f)
        val ny = ((-dyPx / basePx) * sens).coerceIn(-1f, 1f)
        state.rightStickX = (nx * Short.MAX_VALUE).roundToInt().toShort()
        state.rightStickY = (ny * Short.MAX_VALUE).roundToInt().toShort()
        emit()
        camDecayJob?.cancel()
        camDecayJob = scope.launch {
            delay(55L)
            if (state.rightStickX != 0.toShort() || state.rightStickY != 0.toShort()) {
                state.rightStickX = 0
                state.rightStickY = 0
                emit()
            }
        }
    }

    fun resetCameraStick() {
        camDecayJob?.cancel()
        if (state.rightStickX != 0.toShort() || state.rightStickY != 0.toShort()) {
            state.rightStickX = 0
            state.rightStickY = 0
            emit()
        }
    }

    // Release any held virtual buttons when overlay mode is disabled or entering editor.
    DisposableEffect(showOnScreenControls, onlyL3R3, editMode, autoSprintForward, sprintLockPopup) {
        onDispose {
            camDecayJob?.cancel()
            sprintPulseJob?.cancel()
            manualButtonsMask = 0
            manualLeftTrigger = 0
            manualRightTrigger = 0
            manualLeftStickX = 0
            manualLeftStickY = 0
            autoSprintEngaged = false
            prevLogicalSprinting = false
            sprintLocked = false
            thresholdSprinting = false
            leftStickDragging = false
            showLockPopupDuringDrag = false
            lockZoneHovered = false
            state.rightStickX = 0
            state.rightStickY = 0
            emit()
        }
    }

    BoxWithConstraints(modifier = modifier.fillMaxSize()) {
        val screenWpx = with(density) { maxWidth.toPx() }.coerceAtLeast(1f)
        val screenHpx = with(density) { maxHeight.toPx() }.coerceAtLeast(1f)

        // Layer 1: Background Touchscreen Mouse Layer (active outside edit mode)
        if (!editMode && (touchscreenAsTrackpad || remoteDesktopMouseMode)) {
            TouchMouseCanvas(
                modifier = Modifier.fillMaxSize(),
                directDesktopMode = remoteDesktopMouseMode,
                onMouseInput = onMouseInput,
            )
        }

        // Layer 2: Right-Screen Touch-Look Camera Zone (only when full controls active & cameraZone enabled)
        val camActive = (showOnScreenControls || editMode) && !onlyL3R3 && layout.cameraZone.enabled
        if (camActive) {
            val cz = layout.cameraZone
            val czLeftPx = (cz.leftFrac * screenWpx).roundToInt()
            val czTopPx = (cz.topFrac * screenHpx).roundToInt()
            val czW = with(density) { ((cz.rightFrac - cz.leftFrac).coerceAtLeast(0.15f) * screenWpx).toDp() }
            val czH = with(density) { ((cz.bottomFrac - cz.topFrac).coerceAtLeast(0.15f) * screenHpx).toDp() }

            Box(
                modifier = Modifier
                    .offset { IntOffset(czLeftPx, czTopPx) }
                    .size(czW, czH)
                    .then(
                        if (!editMode) {
                            Modifier.pointerInput(cameraSensitivity) {
                                awaitEachGesture {
                                    // requireUnconsumed = true guarantees buttons on top NEVER leak into camera movement
                                    val down = awaitFirstDown(requireUnconsumed = true)
                                    var prev = down.position
                                    do {
                                        val ev = awaitPointerEvent()
                                        val ch = ev.changes.firstOrNull { it.id == down.id }
                                        if (ch != null && ch.pressed && !ch.isConsumed) {
                                            val d = ch.position - prev
                                            prev = ch.position
                                            if (d.x != 0f || d.y != 0f) {
                                                feedCameraDrag(d.x, d.y)
                                            }
                                            ch.consume()
                                        }
                                    } while (ev.changes.any { it.id == down.id && it.pressed })
                                    resetCameraStick()
                                }
                            }
                        } else {
                            Modifier
                        },
                    ),
            ) {
                if (editMode) {
                    // Dashed translucent visual preview of Camera Zone in Editor
                    Canvas(modifier = Modifier.fillMaxSize()) {
                        drawRoundRect(
                            color = themePrimary.copy(alpha = if (editingCameraZone) 0.24f else 0.12f),
                            cornerRadius = CornerRadius(14.dp.toPx(), 14.dp.toPx()),
                        )
                        drawRoundRect(
                            color = if (editingCameraZone) themeAccent else themeAccent.copy(alpha = 0.55f),
                            cornerRadius = CornerRadius(14.dp.toPx(), 14.dp.toPx()),
                            style = Stroke(
                                width = 2.dp.toPx(),
                                pathEffect = PathEffect.dashPathEffect(floatArrayOf(14f, 10f), 0f),
                            ),
                        )
                    }
                    Text(
                        text = strings.editorCamZoneLabel,
                        color = themeAccent,
                        fontSize = 10.sp,
                        fontWeight = FontWeight.ExtraBold,
                        modifier = Modifier
                            .align(Alignment.TopStart)
                            .padding(8.dp)
                            .background(Color(0xAA0D1014), RoundedCornerShape(6.dp))
                            .padding(horizontal = 6.dp, vertical = 3.dp),
                    )

                    if (editingCameraZone) {
                        // Top-Left corner resize handle
                        Box(
                            modifier = Modifier
                                .align(Alignment.TopStart)
                                .size(34.dp)
                                .background(themePrimary, CircleShape)
                                .border(2.dp, Color.White, CircleShape)
                                .pointerInput(cz, screenWpx, screenHpx) {
                                    awaitEachGesture {
                                        val down = awaitFirstDown(requireUnconsumed = false)
                                        down.consume()
                                        var cur = cz
                                        do {
                                            val ev = awaitPointerEvent()
                                            val ch = ev.changes.firstOrNull { it.id == down.id }
                                            if (ch != null && ch.pressed) {
                                                val delta = ch.position - ch.previousPosition
                                                val nl = (cur.leftFrac + delta.x / screenWpx).coerceIn(0.05f, cur.rightFrac - 0.18f)
                                                val nt = (cur.topFrac + delta.y / screenHpx).coerceIn(0.05f, cur.bottomFrac - 0.18f)
                                                cur = cur.copy(leftFrac = nl, topFrac = nt)
                                                onLayoutChanged(layout.copy(presetName = "custom", cameraZone = cur))
                                                ch.consume()
                                            }
                                        } while (ev.changes.any { it.pressed })
                                    }
                                },
                            contentAlignment = Alignment.Center,
                        ) {
                            Text("TL", color = Color.White, fontSize = 9.sp, fontWeight = FontWeight.Bold)
                        }

                        // Bottom-Right corner resize handle
                        Box(
                            modifier = Modifier
                                .align(Alignment.BottomEnd)
                                .size(34.dp)
                                .background(themePrimary, CircleShape)
                                .border(2.dp, Color.White, CircleShape)
                                .pointerInput(cz, screenWpx, screenHpx) {
                                    awaitEachGesture {
                                        val down = awaitFirstDown(requireUnconsumed = false)
                                        down.consume()
                                        var cur = cz
                                        do {
                                            val ev = awaitPointerEvent()
                                            val ch = ev.changes.firstOrNull { it.id == down.id }
                                            if (ch != null && ch.pressed) {
                                                val delta = ch.position - ch.previousPosition
                                                val nr = (cur.rightFrac + delta.x / screenWpx).coerceIn(cur.leftFrac + 0.18f, 0.99f)
                                                val nb = (cur.bottomFrac + delta.y / screenHpx).coerceIn(cur.topFrac + 0.18f, 0.99f)
                                                cur = cur.copy(rightFrac = nr, bottomFrac = nb)
                                                onLayoutChanged(layout.copy(presetName = "custom", cameraZone = cur))
                                                ch.consume()
                                            }
                                        } while (ev.changes.any { it.pressed })
                                    }
                                },
                            contentAlignment = Alignment.Center,
                        ) {
                            Text("BR", color = Color.White, fontSize = 9.sp, fontWeight = FontWeight.Bold)
                        }
                    }
                }
            }
        }

        // Layer 3: On-Screen Controls
        if (showOnScreenControls || editMode) {
            if (onlyL3R3 && !editMode) {
                // Companion mode: Only L3, R3, and optional Xbox Guide button
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(horizontal = 22.dp, vertical = 18.dp),
                ) {
                    TactileVirtualButton(
                        config = VirtualButtonConfig(VirtualControlId.L3, 0f, 0f, 58f, 0.85f, ControllerIcon.SPRINT),
                        fallbackText = "L3",
                        themePrimary = themePrimary,
                        themeAccent = themeAccent,
                        selectedInEditor = false,
                        editMode = false,
                        onPressChanged = { setControlPressed(VirtualControlId.L3, it) },
                        onCameraDrag = { _, _ -> },
                        onCameraRelease = {},
                        onEditorSelect = {},
                        onEditorDrag = { _, _ -> },
                        modifier = Modifier.align(Alignment.BottomStart),
                    )
                    if (showGuideButton) {
                        TactileVirtualButton(
                            config = VirtualButtonConfig(VirtualControlId.GUIDE, 0f, 0f, 54f, 0.85f, ControllerIcon.GUIDE),
                            fallbackText = "XBOX",
                            themePrimary = themePrimary,
                            themeAccent = themeAccent,
                            selectedInEditor = false,
                            editMode = false,
                            onPressChanged = { setControlPressed(VirtualControlId.GUIDE, it) },
                            onCameraDrag = { _, _ -> },
                            onCameraRelease = {},
                            onEditorSelect = {},
                            onEditorDrag = { _, _ -> },
                            modifier = Modifier.align(Alignment.BottomCenter),
                        )
                    }
                    TactileVirtualButton(
                        config = VirtualButtonConfig(VirtualControlId.R3, 0f, 0f, 58f, 0.85f, ControllerIcon.MELEE),
                        fallbackText = "R3",
                        themePrimary = themePrimary,
                        themeAccent = themeAccent,
                        selectedInEditor = false,
                        editMode = false,
                        onPressChanged = { setControlPressed(VirtualControlId.R3, it) },
                        onCameraDrag = { _, _ -> },
                        onCameraRelease = {},
                        onEditorSelect = {},
                        onEditorDrag = { _, _ -> },
                        modifier = Modifier.align(Alignment.BottomEnd),
                    )
                }
            } else {
                // Left Analog Stick (draggable in editMode) + Auto-Sprint / PUBG Sprint Lock Pop-up
                val lsSize = layout.leftStickSizeDp.dp
                val lsHalfPx = with(density) { (lsSize / 2).toPx() }
                val lsCenterX = layout.leftStickX * screenWpx
                val lsCenterY = layout.leftStickY * screenHpx
                val lockZoneExtraPx = with(density) { 22.dp.toPx() }

                VirtualAnalogStick(
                    size = lsSize,
                    label = "L",
                    themePrimary = themePrimary,
                    themeAccent = themeAccent,
                    editMode = editMode,
                    onMoved = { nx, ny ->
                        manualLeftStickX = applyDeadzone(nx)
                        manualLeftStickY = applyDeadzone(-ny)
                        if (autoSprintForward && !editMode) {
                            val forwardPct = -ny
                            val nextThreshold = if (thresholdSprinting) {
                                forwardPct >= 0.68f && abs(nx) <= 0.55f
                            } else {
                                forwardPct >= 0.84f && abs(nx) <= 0.48f
                            }
                            if (nextThreshold != thresholdSprinting) {
                                thresholdSprinting = nextThreshold
                                if (nextThreshold) hapticTap(false)
                                updateLogicalSprinting(nextThreshold || sprintLocked)
                            }
                        } else if (thresholdSprinting) {
                            thresholdSprinting = false
                            updateLogicalSprinting(sprintLocked)
                        }
                        emit()
                    },
                    onRawDrag = { rawDx, rawDy, maxRadPx, released ->
                        if (!sprintLockPopup || editMode) {
                            leftStickDragging = false
                            showLockPopupDuringDrag = false
                            lockZoneHovered = false
                            return@VirtualAnalogStick
                        }
                        if (!released) {
                            // Touching/moving left stick clears an existing sprint lock so the player regains manual control
                            if (!leftStickDragging && sprintLocked) {
                                sprintLocked = false
                                updateLogicalSprinting(thresholdSprinting)
                                emit()
                            }
                            leftStickDragging = true
                            showLockPopupDuringDrag = rawDy < -maxRadPx * 0.28f
                            val inLockZone = rawDy < -(maxRadPx + lockZoneExtraPx) && abs(rawDx) <= maxRadPx * 0.82f
                            if (inLockZone != lockZoneHovered) {
                                lockZoneHovered = inLockZone
                                if (inLockZone) hapticTap(true)
                            }
                        } else {
                            val lockOnRelease = lockZoneHovered
                            leftStickDragging = false
                            showLockPopupDuringDrag = false
                            lockZoneHovered = false
                            if (lockOnRelease) {
                                sprintLocked = true
                                hapticTap(true)
                                updateLogicalSprinting(true)
                                emit()
                            }
                        }
                    },
                    onEditorDrag = { dxPx, dyPx ->
                        val nx = (layout.leftStickX + dxPx / screenWpx).coerceIn(0.08f, 0.92f)
                        val ny = (layout.leftStickY + dyPx / screenHpx).coerceIn(0.12f, 0.90f)
                        onLayoutChanged(layout.copy(presetName = "custom", leftStickX = nx, leftStickY = ny))
                    },
                    modifier = Modifier.offset {
                        IntOffset(
                            (lsCenterX - lsHalfPx).roundToInt(),
                            (lsCenterY - lsHalfPx).roundToInt(),
                        )
                    },
                )

                // Floating PUBG-style Sprint Lock Pop-up / Auto-Run status badge right above the Left Stick
                val showPopupBadge = !editMode && (
                    (sprintLockPopup && (showLockPopupDuringDrag || sprintLocked)) ||
                        (autoSprintForward && thresholdSprinting)
                    )
                if (showPopupBadge) {
                    val badgeW = 92.dp
                    val badgeHalfW = with(density) { (badgeW / 2).toPx() }
                    val badgeGapPx = with(density) { 58.dp.toPx() }
                    val highlighted = lockZoneHovered || sprintLocked || thresholdSprinting
                    Column(
                        modifier = Modifier
                            .offset {
                                IntOffset(
                                    (lsCenterX - badgeHalfW).roundToInt(),
                                    (lsCenterY - lsHalfPx - badgeGapPx).roundToInt().coerceAtLeast(12),
                                )
                            }
                            .width(badgeW)
                            .clip(RoundedCornerShape(999.dp))
                            .background(
                                if (highlighted) themePrimary.copy(alpha = 0.88f) else Color(0xCC151619),
                            )
                            .border(
                                width = if (highlighted) 1.8.dp else 1.2.dp,
                                color = if (highlighted) Color.White else themeAccent.copy(alpha = 0.85f),
                                shape = RoundedCornerShape(999.dp),
                            )
                            .clickable(enabled = sprintLocked) {
                                sprintLocked = false
                                updateLogicalSprinting(false)
                                emit()
                            }
                            .padding(horizontal = 10.dp, vertical = 7.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(5.dp),
                        ) {
                            ControllerActionIcon(
                                icon = ControllerIcon.SPRINT,
                                tint = if (highlighted) Color.White else themeAccent,
                                modifier = Modifier.size(14.dp),
                            )
                            Text(
                                text = strings.sprintLockBadge,
                                color = Color.White,
                                fontSize = 9.sp,
                                fontWeight = FontWeight.ExtraBold,
                                maxLines = 1,
                            )
                        }
                        if (sprintLocked) {
                            Text(
                                text = "Tap",
                                color = Color(0xFFE2E8F0),
                                fontSize = 8.sp,
                                fontWeight = FontWeight.SemiBold,
                            )
                        }
                    }
                }

                // Optional Right Analog Stick (shown in Classic preset or if enabled in editor)
                if (layout.rightStickVisible) {
                    val rsSize = layout.rightStickSizeDp.dp
                    val rsHalfPx = with(density) { (rsSize / 2).toPx() }
                    VirtualAnalogStick(
                        size = rsSize,
                        label = "R",
                        themePrimary = themePrimary,
                        themeAccent = themeAccent,
                        editMode = editMode,
                        onMoved = { nx, ny ->
                            state.rightStickX = applyDeadzone(nx)
                            state.rightStickY = applyDeadzone(-ny)
                            emit()
                        },
                        onEditorDrag = { dxPx, dyPx ->
                            val nx = (layout.rightStickX + dxPx / screenWpx).coerceIn(0.08f, 0.92f)
                            val ny = (layout.rightStickY + dyPx / screenHpx).coerceIn(0.12f, 0.90f)
                            onLayoutChanged(layout.copy(presetName = "custom", rightStickX = nx, rightStickY = ny))
                        },
                        modifier = Modifier.offset {
                            IntOffset(
                                (layout.rightStickX * screenWpx - rsHalfPx).roundToInt(),
                                (layout.rightStickY * screenHpx - rsHalfPx).roundToInt(),
                            )
                        },
                    )
                }

                // All customizable tactile action buttons
                layout.buttons.forEach { btn ->
                    val shouldShow = when {
                        editMode -> true
                        btn.id == VirtualControlId.GUIDE -> showGuideButton && btn.visible
                        else -> btn.visible
                    }
                    if (!shouldShow) return@forEach

                    val halfPx = with(density) { (btn.sizeDp.dp / 2).toPx() }
                    TactileVirtualButton(
                        config = btn,
                        fallbackText = resolveTextLabel(btn.id),
                        themePrimary = themePrimary,
                        themeAccent = themeAccent,
                        selectedInEditor = editMode && selectedBtnId == btn.id && !editingCameraZone,
                        editMode = editMode,
                        onPressChanged = { pressed -> setControlPressed(btn.id, pressed) },
                        onCameraDrag = { dx, dy ->
                            if (btn.followCamera) feedCameraDrag(dx, dy)
                        },
                        onCameraRelease = {
                            if (btn.followCamera) resetCameraStick()
                        },
                        onEditorSelect = {
                            editingCameraZone = false
                            selectedBtnId = btn.id
                        },
                        onEditorDrag = { dxPx, dyPx ->
                            val nx = (btn.xFrac + dxPx / screenWpx).coerceIn(0.04f, 0.96f)
                            val ny = (btn.yFrac + dyPx / screenHpx).coerceIn(0.06f, 0.94f)
                            val updated = layout.buttons.map {
                                if (it.id == btn.id) it.copy(xFrac = nx, yFrac = ny) else it
                            }
                            onLayoutChanged(layout.copy(presetName = "custom", buttons = updated))
                        },
                        modifier = Modifier.offset {
                            IntOffset(
                                (btn.xFrac * screenWpx - halfPx).roundToInt(),
                                (btn.yFrac * screenHpx - halfPx).roundToInt(),
                            )
                        },
                    )
                }
            }
        }

        // Layer 4: Full Pro Layout Editor Floating Inspector
        if (editMode) {
            ControllerLayoutEditorHud(
                layout = layout,
                selectedBtnId = selectedBtnId,
                editingCameraZone = editingCameraZone,
                strings = strings,
                themePrimary = themePrimary,
                themeAccent = themeAccent,
                onSelectCameraZone = { editingCameraZone = it },
                onLayoutChanged = onLayoutChanged,
                onDone = onExitEditMode,
            )
        }
    }
}

@Composable
private fun ControllerLayoutEditorHud(
    layout: ControllerLayoutState,
    selectedBtnId: VirtualControlId?,
    editingCameraZone: Boolean,
    strings: VoyagerStrings,
    themePrimary: Color,
    themeAccent: Color,
    onSelectCameraZone: (Boolean) -> Unit,
    onLayoutChanged: (ControllerLayoutState) -> Unit,
    onDone: () -> Unit,
) {
    val selectedBtn = layout.buttons.firstOrNull { it.id == selectedBtnId }

    Box(modifier = Modifier.fillMaxSize().padding(10.dp)) {
        // Top-Center Preset & Done Bar
        Row(
            modifier = Modifier
                .align(Alignment.TopCenter)
                .clip(RoundedCornerShape(12.dp))
                .background(Color(0xDE151619))
                .border(1.dp, Color(0xFF343946), RoundedCornerShape(12.dp))
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 10.dp, vertical = 7.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            EditorPill(
                label = strings.editorPresetShooter,
                active = layout.presetName == "shooter",
                themePrimary = themePrimary,
                themeAccent = themeAccent,
                onClick = { onLayoutChanged(ControllerLayoutState.shooterPreset()) },
            )
            EditorPill(
                label = strings.editorPresetClassic,
                active = layout.presetName == "classic",
                themePrimary = themePrimary,
                themeAccent = themeAccent,
                onClick = { onLayoutChanged(ControllerLayoutState.classicPreset()) },
            )
            EditorPill(
                label = if (layout.cameraZone.enabled) "Cam Zone: ON" else "Cam Zone: OFF",
                active = editingCameraZone,
                themePrimary = themePrimary,
                themeAccent = themeAccent,
                onClick = {
                    if (!layout.cameraZone.enabled) {
                        onLayoutChanged(layout.copy(presetName = "custom", cameraZone = layout.cameraZone.copy(enabled = true)))
                        onSelectCameraZone(true)
                    } else if (!editingCameraZone) {
                        onSelectCameraZone(true)
                    } else {
                        onLayoutChanged(layout.copy(presetName = "custom", cameraZone = layout.cameraZone.copy(enabled = false)))
                        onSelectCameraZone(false)
                    }
                },
            )
            EditorPill(
                label = if (layout.rightStickVisible) "Stick R: ON" else "Stick R: OFF",
                active = layout.rightStickVisible,
                themePrimary = themePrimary,
                themeAccent = themeAccent,
                onClick = {
                    onLayoutChanged(layout.copy(presetName = "custom", rightStickVisible = !layout.rightStickVisible))
                },
            )
            Box(
                modifier = Modifier
                    .height(34.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .background(themePrimary)
                    .clickable(onClick = onDone)
                    .padding(horizontal = 14.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(strings.editorSaveDone, color = Color.White, fontSize = 11.sp, fontWeight = FontWeight.ExtraBold)
            }
        }

        // Bottom-Center Button Inspector (when a button is selected)
        if (selectedBtn != null && !editingCameraZone) {
            fun mutateBtn(transform: (VirtualButtonConfig) -> VirtualButtonConfig) {
                val next = layout.buttons.map { if (it.id == selectedBtn.id) transform(it) else it }
                onLayoutChanged(layout.copy(presetName = "custom", buttons = next))
            }

            Column(
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .widthIn(max = 560.dp)
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(14.dp))
                    .background(Color(0xE6151619))
                    .border(1.dp, themeAccent.copy(alpha = 0.55f), RoundedCornerShape(14.dp))
                    .padding(horizontal = 12.dp, vertical = 9.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = "${selectedBtn.id.defaultLabel}",
                        color = Color.White,
                        fontSize = 12.sp,
                        fontWeight = FontWeight.Bold,
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        EditorPill(
                            label = "${strings.editorFollowCam}: ${if (selectedBtn.followCamera) "ON" else "OFF"}",
                            active = selectedBtn.followCamera,
                            themePrimary = themePrimary,
                            themeAccent = themeAccent,
                            onClick = { mutateBtn { it.copy(followCamera = !it.followCamera) } },
                        )
                        EditorPill(
                            label = if (selectedBtn.visible) strings.editorVisible else strings.editorHidden,
                            active = selectedBtn.visible,
                            themePrimary = themePrimary,
                            themeAccent = themeAccent,
                            onClick = { mutateBtn { it.copy(visible = !it.visible) } },
                        )
                    }
                }

                // Size & Opacity sliders side-by-side
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Row(modifier = Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                        Text("Size ${selectedBtn.sizeDp.toInt()}", color = Color(0xFFA3A8B5), fontSize = 10.sp)
                        Slider(
                            value = selectedBtn.sizeDp,
                            onValueChange = { v -> mutateBtn { it.copy(sizeDp = v) } },
                            valueRange = 36f..92f,
                            colors = SliderDefaults.colors(thumbColor = themeAccent, activeTrackColor = themePrimary),
                            modifier = Modifier.weight(1f).height(26.dp),
                        )
                    }
                    Row(modifier = Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                        Text("Opac ${(selectedBtn.opacity * 100).toInt()}%", color = Color(0xFFA3A8B5), fontSize = 10.sp)
                        Slider(
                            value = selectedBtn.opacity,
                            onValueChange = { v -> mutateBtn { it.copy(opacity = v) } },
                            valueRange = 0.2f..1f,
                            colors = SliderDefaults.colors(thumbColor = themeAccent, activeTrackColor = themePrimary),
                            modifier = Modifier.weight(1f).height(26.dp),
                        )
                    }
                }

                // Icon Picker Row
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    ControllerIcon.entries.forEach { ic ->
                        val active = selectedBtn.icon == ic
                        Row(
                            modifier = Modifier
                                .height(32.dp)
                                .clip(RoundedCornerShape(8.dp))
                                .background(if (active) themePrimary.copy(alpha = 0.35f) else Color(0xFF23252B))
                                .border(1.dp, if (active) themeAccent else Color(0xFF343946), RoundedCornerShape(8.dp))
                                .clickable { mutateBtn { it.copy(icon = ic) } }
                                .padding(horizontal = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(5.dp),
                        ) {
                            if (ic != ControllerIcon.TEXT) {
                                ControllerActionIcon(
                                    icon = ic,
                                    tint = if (active) themeAccent else Color.White,
                                    modifier = Modifier.size(14.dp),
                                )
                            }
                            Text(
                                text = ic.localizedLabel(strings),
                                color = if (active) themeAccent else Color.White,
                                fontSize = 10.sp,
                                fontWeight = FontWeight.SemiBold,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun EditorPill(
    label: String,
    active: Boolean,
    themePrimary: Color,
    themeAccent: Color,
    onClick: () -> Unit,
) {
    Box(
        modifier = Modifier
            .height(34.dp)
            .clip(RoundedCornerShape(8.dp))
            .background(if (active) themePrimary.copy(alpha = 0.32f) else Color(0xFF23252B))
            .border(1.dp, if (active) themeAccent else Color(0xFF343946), RoundedCornerShape(8.dp))
            .clickable(onClick = onClick)
            .padding(horizontal = 10.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = label,
            color = if (active) themeAccent else Color.White,
            fontSize = 10.sp,
            fontWeight = FontWeight.Bold,
        )
    }
}

/**
 * Tactile 3D depth-effect virtual controller button with custom vector icon and optional
 * Aim-While-Shooting (followCamera) drag forwarding.
 */
@Composable
private fun TactileVirtualButton(
    config: VirtualButtonConfig,
    fallbackText: String,
    themePrimary: Color,
    themeAccent: Color,
    selectedInEditor: Boolean,
    editMode: Boolean,
    onPressChanged: (Boolean) -> Unit,
    onCameraDrag: (Float, Float) -> Unit,
    onCameraRelease: () -> Unit,
    onEditorSelect: () -> Unit,
    onEditorDrag: (Float, Float) -> Unit,
    modifier: Modifier = Modifier,
) {
    var pressed by remember { mutableStateOf(false) }
    val scale by animateFloatAsState(
        targetValue = if (pressed) 0.89f else 1f,
        animationSpec = tween(70),
        label = "btnScale",
    )
    val depthOffset by animateDpAsState(
        targetValue = if (pressed) 2.5.dp else 0.dp,
        animationSpec = tween(70),
        label = "btnDepth",
    )
    val effectiveAlpha = if (editMode && !config.visible) 0.25f else config.opacity
    val ringColor = when {
        selectedInEditor -> themeAccent
        pressed -> themeAccent
        config.icon == ControllerIcon.FIRE -> themeAccent.copy(alpha = 0.85f)
        else -> Color.White.copy(alpha = 0.42f)
    }

    Box(
        modifier = modifier
            .size(config.sizeDp.dp)
            .offset(y = depthOffset)
            .scale(scale)
            .pointerInput(editMode, config.id, config.followCamera) {
                if (editMode) {
                    awaitEachGesture {
                        val down = awaitFirstDown(requireUnconsumed = false)
                        onEditorSelect()
                        down.consume()
                        do {
                            val ev = awaitPointerEvent()
                            val ch = ev.changes.firstOrNull { it.id == down.id }
                            if (ch != null && ch.pressed) {
                                val delta = ch.position - ch.previousPosition
                                if (delta.x != 0f || delta.y != 0f) {
                                    onEditorDrag(delta.x, delta.y)
                                }
                                ch.consume()
                            }
                        } while (ev.changes.any { it.pressed })
                    }
                } else {
                    awaitEachGesture {
                        val down = awaitFirstDown(requireUnconsumed = false)
                        down.consume()
                        pressed = true
                        onPressChanged(true)
                        var prev = down.position
                        do {
                            val ev = awaitPointerEvent()
                            val ch = ev.changes.firstOrNull { it.id == down.id }
                            if (ch != null && ch.pressed) {
                                if (config.followCamera) {
                                    val d = ch.position - prev
                                    prev = ch.position
                                    if (d.x != 0f || d.y != 0f) {
                                        onCameraDrag(d.x, d.y)
                                    }
                                }
                                ch.consume()
                            }
                        } while (ev.changes.any { it.id == down.id && it.pressed })
                        pressed = false
                        onPressChanged(false)
                        if (config.followCamera) onCameraRelease()
                    }
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        // Tactile 3D base shadow + frosted radial glass dome
        Canvas(modifier = Modifier.fillMaxSize()) {
            val r = size.minDimension / 2f
            // Subtle bottom depth lip when unpressed
            if (!pressed) {
                drawCircle(
                    color = Color(0x88000000),
                    radius = r,
                    center = Offset(center.x, center.y + 2.5.dp.toPx()),
                )
            }
            // Main frosted glass body
            drawCircle(
                brush = Brush.radialGradient(
                    colors = if (pressed) {
                        listOf(
                            themePrimary.copy(alpha = (effectiveAlpha * 0.85f).coerceIn(0.2f, 0.95f)),
                            themePrimary.copy(alpha = (effectiveAlpha * 0.45f).coerceIn(0.15f, 0.7f)),
                        )
                    } else {
                        listOf(
                            Color(0xFF232732).copy(alpha = (effectiveAlpha * 0.72f).coerceIn(0.15f, 0.88f)),
                            Color(0xFF10131A).copy(alpha = (effectiveAlpha * 0.84f).coerceIn(0.18f, 0.94f)),
                        )
                    },
                    center = Offset(center.x, center.y - r * 0.25f),
                    radius = r * 1.15f,
                ),
                radius = r - 1.dp.toPx(),
            )
            // Outer metallic/theme rim
            drawCircle(
                color = ringColor.copy(alpha = if (pressed || selectedInEditor) 1f else effectiveAlpha),
                radius = r - 1.2.dp.toPx(),
                style = Stroke(width = if (pressed || selectedInEditor) 2.2.dp.toPx() else 1.4.dp.toPx()),
            )
            // Inner top specular rim highlight for 3D depth
            if (!pressed) {
                drawCircle(
                    color = Color.White.copy(alpha = 0.14f * effectiveAlpha),
                    radius = r - 3.5.dp.toPx(),
                    style = Stroke(width = 1.dp.toPx()),
                )
            }
        }

        if (config.icon == ControllerIcon.TEXT) {
            Text(
                text = fallbackText,
                color = Color.White.copy(alpha = (effectiveAlpha + 0.15f).coerceAtMost(1f)),
                fontSize = (config.sizeDp * 0.27f).coerceIn(10f, 18f).sp,
                fontWeight = FontWeight.ExtraBold,
            )
        } else {
            ControllerActionIcon(
                icon = config.icon,
                tint = if (pressed) Color.White else Color.White.copy(alpha = (effectiveAlpha + 0.15f).coerceAtMost(1f)),
                modifier = Modifier.size((config.sizeDp * 0.48f).dp),
            )
        }

        // Small indicator dot in editor when followCamera is ON
        if (editMode && config.followCamera) {
            Box(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .size(10.dp)
                    .clip(CircleShape)
                    .background(themeAccent)
                    .border(1.dp, Color.Black, CircleShape),
            )
        }
    }
}

/**
 * Crisp custom vector icons for modern mobile shooter & action controller buttons.
 */
@Composable
fun ControllerActionIcon(
    icon: ControllerIcon,
    tint: Color,
    modifier: Modifier = Modifier,
) {
    Canvas(modifier = modifier) {
        val sw = (size.minDimension * 0.095f).coerceIn(1.5.dp.toPx(), 3.dp.toPx())
        val stroke = Stroke(width = sw, cap = StrokeCap.Round, join = StrokeJoin.Round)
        val w = size.width
        val h = size.height
        val cx = w / 2f
        val cy = h / 2f

        when (icon) {
            ControllerIcon.FIRE -> {
                // Crosshair + center bullet dot
                val r = size.minDimension * 0.34f
                drawCircle(tint, radius = r, style = stroke)
                drawCircle(tint, radius = size.minDimension * 0.10f)
                drawLine(tint, Offset(cx, h * 0.04f), Offset(cx, h * 0.25f), sw, StrokeCap.Round)
                drawLine(tint, Offset(cx, h * 0.75f), Offset(cx, h * 0.96f), sw, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.04f, cy), Offset(w * 0.25f, cy), sw, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.75f, cy), Offset(w * 0.96f, cy), sw, StrokeCap.Round)
            }
            ControllerIcon.AIM -> {
                // Sniper ADS scope reticle
                drawCircle(tint, radius = size.minDimension * 0.42f, style = stroke)
                drawCircle(tint, radius = size.minDimension * 0.16f, style = stroke)
                drawLine(tint, Offset(cx, h * 0.08f), Offset(cx, h * 0.92f), sw * 0.7f, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.08f, cy), Offset(w * 0.92f, cy), sw * 0.7f, StrokeCap.Round)
            }
            ControllerIcon.SPRINT -> {
                // Forward sprint lightning bolt
                val p = Path().apply {
                    moveTo(w * 0.56f, h * 0.10f)
                    lineTo(w * 0.24f, h * 0.54f)
                    lineTo(w * 0.50f, h * 0.54f)
                    lineTo(w * 0.42f, h * 0.90f)
                    lineTo(w * 0.76f, h * 0.44f)
                    lineTo(w * 0.50f, h * 0.44f)
                    close()
                }
                drawPath(p, color = tint)
            }
            ControllerIcon.JUMP -> {
                // Double upward chevron (jump/vault)
                val p1 = Path().apply {
                    moveTo(w * 0.22f, h * 0.56f)
                    lineTo(cx, h * 0.24f)
                    lineTo(w * 0.78f, h * 0.56f)
                }
                val p2 = Path().apply {
                    moveTo(w * 0.28f, h * 0.80f)
                    lineTo(cx, h * 0.54f)
                    lineTo(w * 0.72f, h * 0.80f)
                }
                drawPath(p1, tint, style = stroke)
                drawPath(p2, tint, style = stroke)
            }
            ControllerIcon.CROUCH -> {
                // Downward crouch chevron + floor line
                val p = Path().apply {
                    moveTo(w * 0.22f, h * 0.26f)
                    lineTo(cx, h * 0.60f)
                    lineTo(w * 0.78f, h * 0.26f)
                }
                drawPath(p, tint, style = stroke)
                drawLine(tint, Offset(w * 0.22f, h * 0.78f), Offset(w * 0.78f, h * 0.78f), sw, StrokeCap.Round)
            }
            ControllerIcon.RELOAD -> {
                // Circular reload arrow
                drawArc(
                    color = tint,
                    startAngle = -55f,
                    sweepAngle = 290f,
                    useCenter = false,
                    topLeft = Offset(w * 0.16f, h * 0.16f),
                    size = Size(w * 0.68f, h * 0.68f),
                    style = stroke,
                )
                val arrow = Path().apply {
                    moveTo(w * 0.72f, h * 0.12f)
                    lineTo(w * 0.84f, h * 0.32f)
                    lineTo(w * 0.62f, h * 0.32f)
                    close()
                }
                drawPath(arrow, tint)
            }
            ControllerIcon.INTERACT -> {
                // Diamond action / interact icon
                val p = Path().apply {
                    moveTo(cx, h * 0.14f)
                    lineTo(w * 0.86f, cy)
                    lineTo(cx, h * 0.86f)
                    lineTo(w * 0.14f, cy)
                    close()
                }
                drawPath(p, tint, style = stroke)
                drawCircle(tint, radius = size.minDimension * 0.11f)
            }
            ControllerIcon.MELEE -> {
                // Diagonal combat knife / slash
                drawLine(tint, Offset(w * 0.20f, h * 0.80f), Offset(w * 0.82f, h * 0.18f), sw * 1.2f, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.24f, h * 0.56f), Offset(w * 0.44f, h * 0.76f), sw, StrokeCap.Round)
            }
            ControllerIcon.HEAL -> {
                // Medkit plus
                drawLine(tint, Offset(cx, h * 0.18f), Offset(cx, h * 0.82f), sw * 1.4f, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.18f, cy), Offset(w * 0.82f, cy), sw * 1.4f, StrokeCap.Round)
            }
            ControllerIcon.GRENADE -> {
                // Grenade body + top pin
                drawCircle(tint, radius = size.minDimension * 0.30f, center = Offset(cx, h * 0.58f), style = stroke)
                drawLine(tint, Offset(cx, h * 0.14f), Offset(cx, h * 0.28f), sw, StrokeCap.Round)
                drawLine(tint, Offset(cx, h * 0.16f), Offset(w * 0.72f, h * 0.24f), sw, StrokeCap.Round)
            }
            ControllerIcon.SWAP -> {
                // Opposite arrows (weapon swap)
                drawLine(tint, Offset(w * 0.18f, h * 0.35f), Offset(w * 0.82f, h * 0.35f), sw, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.66f, h * 0.20f), Offset(w * 0.82f, h * 0.35f), sw, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.82f, h * 0.65f), Offset(w * 0.18f, h * 0.65f), sw, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.34f, h * 0.80f), Offset(w * 0.18f, h * 0.65f), sw, StrokeCap.Round)
            }
            ControllerIcon.MENU -> {
                drawLine(tint, Offset(w * 0.20f, h * 0.28f), Offset(w * 0.80f, h * 0.28f), sw, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.20f, cy), Offset(w * 0.80f, cy), sw, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.20f, h * 0.72f), Offset(w * 0.80f, h * 0.72f), sw, StrokeCap.Round)
            }
            ControllerIcon.VIEW -> {
                drawRoundRect(tint, Offset(w * 0.16f, h * 0.22f), Size(w * 0.44f, h * 0.40f), CornerRadius(2.dp.toPx()), style = stroke)
                drawRoundRect(tint, Offset(w * 0.40f, h * 0.38f), Size(w * 0.44f, h * 0.40f), CornerRadius(2.dp.toPx()), style = stroke)
            }
            ControllerIcon.GUIDE -> {
                drawCircle(tint, radius = size.minDimension * 0.38f, style = stroke)
                drawLine(tint, Offset(w * 0.32f, h * 0.32f), Offset(w * 0.68f, h * 0.68f), sw, StrokeCap.Round)
                drawLine(tint, Offset(w * 0.68f, h * 0.32f), Offset(w * 0.32f, h * 0.68f), sw, StrokeCap.Round)
            }
            ControllerIcon.TEXT -> Unit
        }
    }
}

@Composable
private fun TouchMouseCanvas(
    modifier: Modifier,
    directDesktopMode: Boolean,
    onMouseInput: (dx: Int, dy: Int, absX: Int, absY: Int, isAbsolute: Boolean, buttons: Int, wheelY: Int) -> Unit,
) {
    val tapSlopPx = with(LocalDensity.current) { 12.dp.toPx() }
    val scrollStepPx = with(LocalDensity.current) { 26.dp.toPx() }

    Box(
        modifier = modifier.pointerInput(directDesktopMode) {
            awaitEachGesture {
                val firstDown = awaitFirstDown(requireUnconsumed = true)
                val downTime = firstDown.uptimeMillis
                var prevPos = firstDown.position
                var travel = 0f
                var maxPointers = 1
                var carryX = 0f
                var carryY = 0f
                var carryScroll = 0f
                var twoFingerPrevY: Float? = null
                var directHeld = false

                fun toAbs(pos: Offset): Pair<Int, Int> {
                    val w = size.width.coerceAtLeast(1)
                    val h = size.height.coerceAtLeast(1)
                    val ax = ((pos.x / w) * 65535f).roundToInt().coerceIn(0, 65535)
                    val ay = ((pos.y / h) * 65535f).roundToInt().coerceIn(0, 65535)
                    return ax to ay
                }

                if (directDesktopMode) {
                    val (ax, ay) = toAbs(firstDown.position)
                    directHeld = true
                    onMouseInput(0, 0, ax, ay, true, VoyagerBridge.MOUSE_LEFT, 0)
                }

                var lastReleasePos = firstDown.position
                var lastUpTime = downTime

                do {
                    val event = awaitPointerEvent()
                    val active = event.changes.filter { it.pressed }
                    if (active.size > maxPointers) maxPointers = active.size

                    if (active.size >= 2) {
                        if (directHeld) {
                            val (ax, ay) = toAbs(active.first().position)
                            directHeld = false
                            onMouseInput(0, 0, ax, ay, true, 0, 0)
                        }
                        val avgY = active.take(2).map { it.position.y }.average().toFloat()
                        val prevY = twoFingerPrevY
                        twoFingerPrevY = avgY
                        if (prevY != null) {
                            val dy = avgY - prevY
                            travel += abs(dy)
                            carryScroll += dy
                            val detents = (carryScroll / scrollStepPx).toInt()
                            if (detents != 0) {
                                carryScroll -= detents * scrollStepPx
                                onMouseInput(0, 0, 0, 0, false, 0, detents * 120)
                            }
                        }
                        active.forEach { it.consume() }
                    } else if (active.size == 1 && maxPointers == 1) {
                        val cur = active.first()
                        val delta = cur.position - prevPos
                        prevPos = cur.position
                        lastReleasePos = cur.position
                        lastUpTime = cur.uptimeMillis
                        travel += hypot(delta.x, delta.y)

                        if (directDesktopMode) {
                            val (ax, ay) = toAbs(cur.position)
                            onMouseInput(0, 0, ax, ay, true, VoyagerBridge.MOUSE_LEFT, 0)
                        } else {
                            carryX += delta.x * 1.45f
                            carryY += delta.y * 1.45f
                            val dx = carryX.toInt()
                            val dy = carryY.toInt()
                            carryX -= dx
                            carryY -= dy
                            if (dx != 0 || dy != 0) {
                                onMouseInput(dx, dy, 0, 0, false, 0, 0)
                            }
                        }
                        cur.consume()
                    } else {
                        event.changes.firstOrNull()?.let {
                            lastReleasePos = it.position
                            lastUpTime = it.uptimeMillis
                        }
                    }
                } while (event.changes.any { it.pressed })

                val elapsed = lastUpTime - downTime
                if (directDesktopMode) {
                    val (ax, ay) = toAbs(lastReleasePos)
                    if (directHeld) {
                        onMouseInput(0, 0, ax, ay, true, 0, 0)
                    }
                    if (maxPointers >= 2 && travel < tapSlopPx * 2f && elapsed < 320L) {
                        onMouseInput(0, 0, ax, ay, true, VoyagerBridge.MOUSE_RIGHT, 0)
                        onMouseInput(0, 0, ax, ay, true, 0, 0)
                    }
                } else {
                    if (maxPointers >= 2 && travel < tapSlopPx * 2f && elapsed < 320L) {
                        onMouseInput(0, 0, 0, 0, false, VoyagerBridge.MOUSE_RIGHT, 0)
                        onMouseInput(0, 0, 0, 0, false, 0, 0)
                    } else if (maxPointers == 1 && travel < tapSlopPx && elapsed < 240L) {
                        onMouseInput(0, 0, 0, 0, false, VoyagerBridge.MOUSE_LEFT, 0)
                        onMouseInput(0, 0, 0, 0, false, 0, 0)
                    }
                }
            }
        },
    )
}

@Suppress("DEPRECATION")
private fun resolveVibrator(context: Context): Vibrator? = runCatching {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
        context.getSystemService(VibratorManager::class.java)?.defaultVibrator
    } else {
        context.getSystemService(Vibrator::class.java)
    }
}.getOrNull()

@Suppress("DEPRECATION")
private fun triggerControlHaptic(vibrator: Vibrator?, view: View, strong: Boolean) {
    val didVibrate = runCatching {
        if (vibrator != null && vibrator.hasVibrator()) {
            val ms = if (strong) 22L else 14L
            val amp = if (strong) 110 else 75
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                vibrator.vibrate(VibrationEffect.createOneShot(ms, amp))
            } else {
                vibrator.vibrate(ms)
            }
            true
        } else {
            false
        }
    }.getOrDefault(false)
    if (!didVibrate) {
        view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
    }
}

@Composable
private fun VirtualAnalogStick(
    size: Dp,
    label: String,
    themePrimary: Color,
    themeAccent: Color,
    editMode: Boolean,
    onMoved: (Float, Float) -> Unit,
    onRawDrag: (rawDx: Float, rawDy: Float, maxRadiusPx: Float, released: Boolean) -> Unit = { _, _, _, _ -> },
    onEditorDrag: (Float, Float) -> Unit,
    modifier: Modifier = Modifier,
) {
    val maxRadiusPx = with(LocalDensity.current) { (size / 2 - 22.dp).toPx().coerceAtLeast(12f) }
    var knobOffset by remember { mutableStateOf(Offset.Zero) }
    var active by remember { mutableStateOf(false) }

    Box(
        modifier = modifier
            .size(size)
            .background(Color(0x420D1014), CircleShape)
            .border(
                width = if (active || editMode) 1.8.dp else 1.2.dp,
                color = if (active || editMode) themeAccent.copy(alpha = 0.85f) else Color(0x66CBD5E1),
                shape = CircleShape,
            )
            .pointerInput(maxRadiusPx, editMode) {
                if (editMode) {
                    awaitEachGesture {
                        val down = awaitFirstDown(requireUnconsumed = false)
                        down.consume()
                        do {
                            val ev = awaitPointerEvent()
                            val ch = ev.changes.firstOrNull { it.id == down.id }
                            if (ch != null && ch.pressed) {
                                val delta = ch.position - ch.previousPosition
                                if (delta.x != 0f || delta.y != 0f) onEditorDrag(delta.x, delta.y)
                                ch.consume()
                            }
                        } while (ev.changes.any { it.pressed })
                    }
                } else {
                    awaitEachGesture {
                        val down = awaitFirstDown(requireUnconsumed = false)
                        down.consume()
                        active = true
                        val center = Offset(this.size.width / 2f, this.size.height / 2f)

                        fun updateFrom(pos: Offset) {
                            val dx = pos.x - center.x
                            val dy = pos.y - center.y
                            val dist = hypot(dx, dy)
                            val clamped = if (dist > maxRadiusPx && dist > 0f) {
                                Offset(dx / dist * maxRadiusPx, dy / dist * maxRadiusPx)
                            } else {
                                Offset(dx, dy)
                            }
                            knobOffset = clamped
                            onMoved(clamped.x / maxRadiusPx, clamped.y / maxRadiusPx)
                            onRawDrag(dx, dy, maxRadiusPx, false)
                        }

                        updateFrom(down.position)
                        do {
                            val event = awaitPointerEvent()
                            val change = event.changes.firstOrNull { it.id == down.id } ?: event.changes.firstOrNull()
                            if (change != null && change.pressed) {
                                updateFrom(change.position)
                                change.consume()
                            }
                        } while (event.changes.any { it.id == down.id && it.pressed })

                        active = false
                        knobOffset = Offset.Zero
                        onMoved(0f, 0f)
                        onRawDrag(0f, 0f, maxRadiusPx, true)
                    }
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .offset { IntOffset(knobOffset.x.roundToInt(), knobOffset.y.roundToInt()) }
                .size(46.dp)
                .background(
                    if (active) themePrimary.copy(alpha = 0.85f) else themePrimary.copy(alpha = 0.45f),
                    CircleShape,
                )
                .border(1.8.dp, if (active) Color.White else themeAccent, CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = label,
                color = Color.White,
                fontSize = 12.sp,
                fontWeight = FontWeight.ExtraBold,
            )
        }
    }
}
