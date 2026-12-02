package dev.alwyyyy.voyagergc

import android.content.Context
import android.os.Build
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.view.HapticFeedbackConstants
import android.view.View
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.roundToInt

/**
 * Semi-transparent multi-touch virtual Xbox gamepad overlay + background Touchscreen
 * Trackpad / Direct Desktop Mouse layer.
 * Supports:
 * - Full Xbox overlay, or Only L3 & R3 mode for physical controller companions
 * - Optional central Xbox Guide button (0x0400)
 * - Low-latency haptic feedback vibration on button presses
 * - Swapped face buttons (A<->B, X<->Y) and configurable stick deadzone
 * - Relative Trackpad vs Direct Absolute Desktop Mouse touchscreen layer
 */
@Composable
fun VirtualGamepadOverlay(
    modifier: Modifier = Modifier,
    showOnScreenControls: Boolean = true,
    onlyL3R3: Boolean = false,
    showGuideButton: Boolean = false,
    enableHaptic: Boolean = true,
    swapFaceButtons: Boolean = false,
    deadzonePct: Int = 8,
    touchscreenAsTrackpad: Boolean = false,
    remoteDesktopMouseMode: Boolean = false,
    onGamepadState: (MobileGamepadState) -> Unit,
    onMouseInput: (dx: Int, dy: Int, absX: Int, absY: Int, isAbsolute: Boolean, buttons: Int, wheelY: Int) -> Unit = { _, _, _, _, _, _, _ -> },
) {
    val state = remember { MobileGamepadState() }
    val ctx = LocalContext.current
    val view = LocalView.current
    val vibrator = remember(ctx) { resolveVibrator(ctx) }
    val deadzone = (deadzonePct.coerceIn(1, 30)) / 100f

    fun hapticTap(strong: Boolean = false) {
        if (!enableHaptic) return
        triggerControlHaptic(vibrator, view, strong)
    }

    fun emit() {
        onGamepadState(state.copy())
    }

    fun setButton(bit: Int, pressed: Boolean, strongHaptic: Boolean = false) {
        val next = if (pressed) state.buttonsMask or bit else state.buttonsMask and bit.inv()
        if (next != state.buttonsMask) {
            if (pressed) hapticTap(strongHaptic)
            state.buttonsMask = next
            emit()
        }
    }

    fun setLeftTrigger(pressed: Boolean) {
        val v = if (pressed) 255 else 0
        if (v != state.leftTrigger) {
            if (pressed) hapticTap(true)
            state.leftTrigger = v
            emit()
        }
    }

    fun setRightTrigger(pressed: Boolean) {
        val v = if (pressed) 255 else 0
        if (v != state.rightTrigger) {
            if (pressed) hapticTap(true)
            state.rightTrigger = v
            emit()
        }
    }

    fun applyDeadzone(raw: Float): Short {
        val v = if (abs(raw) < deadzone) 0f else raw.coerceIn(-1f, 1f)
        return (v * Short.MAX_VALUE).roundToInt().toShort()
    }

    // Release any held virtual buttons when overlay mode is disabled or hidden.
    DisposableEffect(showOnScreenControls, onlyL3R3) {
        onDispose {
            if (state.buttonsMask != 0 || state.leftTrigger != 0 || state.rightTrigger != 0 ||
                state.leftStickX != 0.toShort() || state.leftStickY != 0.toShort() ||
                state.rightStickX != 0.toShort() || state.rightStickY != 0.toShort()
            ) {
                state.buttonsMask = 0
                state.leftTrigger = 0
                state.rightTrigger = 0
                state.leftStickX = 0
                state.leftStickY = 0
                state.rightStickX = 0
                state.rightStickY = 0
                emit()
            }
        }
    }

    Box(modifier = modifier.fillMaxSize()) {
        // Background Touchscreen Mouse Layer (Trackpad relative OR Remote Desktop absolute)
        if (touchscreenAsTrackpad || remoteDesktopMouseMode) {
            TouchMouseCanvas(
                modifier = Modifier.fillMaxSize(),
                directDesktopMode = remoteDesktopMouseMode,
                onMouseInput = onMouseInput,
            )
        }

        if (showOnScreenControls) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(horizontal = 20.dp, vertical = 14.dp),
            ) {
                if (onlyL3R3) {
                    // Companion mode: only L3, R3, and optional Xbox Guide button
                    TouchCircleButton(
                        label = "L3",
                        size = 56.dp,
                        accent = Color(0xFF34D399),
                        modifier = Modifier
                            .align(Alignment.BottomStart)
                            .padding(bottom = 14.dp),
                    ) { setButton(0x0040, it, strongHaptic = true) }

                    if (showGuideButton) {
                        TouchCircleButton(
                            label = "GUIDE",
                            size = 54.dp,
                            accent = Color(0xFF34D399),
                            fontSize = 10,
                            modifier = Modifier
                                .align(Alignment.BottomCenter)
                                .padding(bottom = 14.dp),
                        ) { setButton(0x0400, it, strongHaptic = true) }
                    }

                    TouchCircleButton(
                        label = "R3",
                        size = 56.dp,
                        accent = Color(0xFF34D399),
                        modifier = Modifier
                            .align(Alignment.BottomEnd)
                            .padding(bottom = 14.dp),
                    ) { setButton(0x0080, it, strongHaptic = true) }
                } else {
                    // Left shoulder triggers (LT / LB / L3)
                    Row(
                        modifier = Modifier
                            .align(Alignment.TopStart)
                            .padding(top = 46.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        TouchPillButton("LT", onPressChanged = { setLeftTrigger(it) })
                        TouchPillButton("LB", onPressChanged = { setButton(0x0100, it) })
                        TouchPillButton("L3", onPressChanged = { setButton(0x0040, it, strongHaptic = true) })
                    }

                    // Right shoulder triggers (R3 / RB / RT)
                    Row(
                        modifier = Modifier
                            .align(Alignment.TopEnd)
                            .padding(top = 46.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        TouchPillButton("R3", onPressChanged = { setButton(0x0080, it, strongHaptic = true) })
                        TouchPillButton("RB", onPressChanged = { setButton(0x0200, it) })
                        TouchPillButton("RT", onPressChanged = { setRightTrigger(it) })
                    }

                    // Bottom-left: Virtual Left Stick + D-Pad
                    Row(
                        modifier = Modifier.align(Alignment.BottomStart),
                        verticalAlignment = Alignment.Bottom,
                        horizontalArrangement = Arrangement.spacedBy(14.dp),
                    ) {
                        VirtualAnalogStick(
                            size = 116.dp,
                            label = "L",
                            onMoved = { nx, ny ->
                                state.leftStickX = applyDeadzone(nx)
                                state.leftStickY = applyDeadzone(-ny)
                                emit()
                            },
                        )
                        Column(
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            TouchCircleButton("U", 44.dp) { setButton(0x0001, it) }
                            Row(horizontalArrangement = Arrangement.spacedBy(26.dp)) {
                                TouchCircleButton("L", 44.dp) { setButton(0x0004, it) }
                                TouchCircleButton("R", 44.dp) { setButton(0x0008, it) }
                            }
                            TouchCircleButton("D", 44.dp) { setButton(0x0002, it) }
                        }
                    }

                    // Bottom-center: VIEW / optional GUIDE / MENU
                    Row(
                        modifier = Modifier.align(Alignment.BottomCenter),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        TouchPillButton("VIEW", onPressChanged = { setButton(0x0020, it) })
                        if (showGuideButton) {
                            TouchCircleButton(
                                label = "XBOX",
                                size = 46.dp,
                                accent = Color(0xFF34D399),
                                fontSize = 10,
                            ) { setButton(0x0400, it, strongHaptic = true) }
                        }
                        TouchPillButton("MENU", onPressChanged = { setButton(0x0010, it) })
                    }

                    // Bottom-right: Right Stick + ABXY Diamond (respects swapFaceButtons)
                    val topBit = if (swapFaceButtons) 0x4000 else 0x8000
                    val leftBit = if (swapFaceButtons) 0x8000 else 0x4000
                    val rightBit = if (swapFaceButtons) 0x1000 else 0x2000
                    val bottomBit = if (swapFaceButtons) 0x2000 else 0x1000
                    val topLabel = if (swapFaceButtons) "X" else "Y"
                    val leftLabel = if (swapFaceButtons) "Y" else "X"
                    val rightLabel = if (swapFaceButtons) "A" else "B"
                    val bottomLabel = if (swapFaceButtons) "B" else "A"

                    Row(
                        modifier = Modifier.align(Alignment.BottomEnd),
                        verticalAlignment = Alignment.Bottom,
                        horizontalArrangement = Arrangement.spacedBy(14.dp),
                    ) {
                        VirtualAnalogStick(
                            size = 98.dp,
                            label = "R",
                            onMoved = { nx, ny ->
                                state.rightStickX = applyDeadzone(nx)
                                state.rightStickY = applyDeadzone(-ny)
                                emit()
                            },
                        )
                        Column(
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            TouchCircleButton(topLabel, 46.dp, accent = Color(0xFFF59E0B)) { setButton(topBit, it) }
                            Row(horizontalArrangement = Arrangement.spacedBy(34.dp)) {
                                TouchCircleButton(leftLabel, 46.dp, accent = Color(0xFF38BDF8)) { setButton(leftBit, it) }
                                TouchCircleButton(rightLabel, 46.dp, accent = Color(0xFFEF4444)) { setButton(rightBit, it) }
                            }
                            TouchCircleButton(bottomLabel, 46.dp, accent = Color(0xFF22C55E)) { setButton(bottomBit, it) }
                        }
                    }
                }
            }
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
private fun TouchCircleButton(
    label: String,
    size: Dp,
    accent: Color = Color(0xFFE2E8F0),
    fontSize: Int = 13,
    modifier: Modifier = Modifier,
    onPressChanged: (Boolean) -> Unit,
) {
    var pressed by remember { mutableStateOf(false) }
    Box(
        modifier = modifier
            .size(size)
            .background(
                if (pressed) accent.copy(alpha = 0.45f) else Color(0x660D1014),
                CircleShape,
            )
            .border(
                1.5.dp,
                if (pressed) accent else accent.copy(alpha = 0.55f),
                CircleShape,
            )
            .pointerInput(Unit) {
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    down.consume()
                    pressed = true
                    onPressChanged(true)
                    do {
                        val event = awaitPointerEvent()
                        event.changes.forEach { it.consume() }
                    } while (event.changes.any { it.pressed })
                    pressed = false
                    onPressChanged(false)
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = label,
            color = Color.White,
            fontSize = fontSize.sp,
            fontWeight = FontWeight.Bold,
        )
    }
}

@Composable
private fun TouchPillButton(
    label: String,
    onPressChanged: (Boolean) -> Unit,
) {
    var pressed by remember { mutableStateOf(false) }
    Box(
        modifier = Modifier
            .heightIn(min = 44.dp)
            .background(
                if (pressed) Color(0x990E7C5A) else Color(0x660A0E17),
                RoundedCornerShape(10.dp),
            )
            .border(
                1.dp,
                if (pressed) Color(0xFF34D399) else Color(0x88CBD5E1),
                RoundedCornerShape(10.dp),
            )
            .pointerInput(Unit) {
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    down.consume()
                    pressed = true
                    onPressChanged(true)
                    do {
                        val event = awaitPointerEvent()
                        event.changes.forEach { it.consume() }
                    } while (event.changes.any { it.pressed })
                    pressed = false
                    onPressChanged(false)
                }
            }
            .padding(horizontal = 14.dp, vertical = 10.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = label,
            color = Color.White,
            fontSize = 11.sp,
            fontWeight = FontWeight.SemiBold,
        )
    }
}

@Composable
private fun VirtualAnalogStick(
    size: Dp,
    label: String,
    onMoved: (Float, Float) -> Unit,
) {
    val maxRadiusPx = with(LocalDensity.current) { (size / 2 - 20.dp).toPx().coerceAtLeast(12f) }
    var knobOffset by remember { mutableStateOf(Offset.Zero) }

    Box(
        modifier = Modifier
            .size(size)
            .background(Color(0x4D0D1014), CircleShape)
            .border(1.5.dp, Color(0x77CBD5E1), CircleShape)
            .pointerInput(maxRadiusPx) {
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    down.consume()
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
                    }

                    updateFrom(down.position)
                    do {
                        val event = awaitPointerEvent()
                        val change = event.changes.firstOrNull { it.id == down.id } ?: event.changes.firstOrNull()
                        if (change != null && change.pressed) {
                            updateFrom(change.position)
                            change.consume()
                        }
                    } while (event.changes.any { it.pressed })

                    knobOffset = Offset.Zero
                    onMoved(0f, 0f)
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .offset { IntOffset(knobOffset.x.roundToInt(), knobOffset.y.roundToInt()) }
                .size(44.dp)
                .background(Color(0x990E7C5A), CircleShape)
                .border(1.5.dp, Color(0xFF34D399), CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = label,
                color = Color.White,
                fontSize = 12.sp,
                fontWeight = FontWeight.Bold,
            )
        }
    }
}
