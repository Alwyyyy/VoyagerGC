package dev.alwyyyy.voyagergc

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
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.hypot
import kotlin.math.roundToInt

/**
 * Semi-transparent multi-touch virtual Xbox gamepad overlay so games can be played
 * directly on the phone touchscreen when no Bluetooth/USB controller is attached.
 */
@Composable
fun VirtualGamepadOverlay(
    modifier: Modifier = Modifier,
    onGamepadState: (MobileGamepadState) -> Unit,
) {
    val state = remember { MobileGamepadState() }

    fun emit() {
        onGamepadState(state.copy())
    }

    fun setButton(bit: Int, pressed: Boolean) {
        val next = if (pressed) state.buttonsMask or bit else state.buttonsMask and bit.inv()
        if (next != state.buttonsMask) {
            state.buttonsMask = next
            emit()
        }
    }

    fun setLeftTrigger(pressed: Boolean) {
        val v = if (pressed) 255 else 0
        if (v != state.leftTrigger) {
            state.leftTrigger = v
            emit()
        }
    }

    fun setRightTrigger(pressed: Boolean) {
        val v = if (pressed) 255 else 0
        if (v != state.rightTrigger) {
            state.rightTrigger = v
            emit()
        }
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .padding(horizontal = 20.dp, vertical = 14.dp),
    ) {
        // Left shoulder triggers (LT / LB)
        Row(
            modifier = Modifier
                .align(Alignment.TopStart)
                .padding(top = 46.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            TouchPillButton("LT", onPressChanged = { setLeftTrigger(it) })
            TouchPillButton("LB", onPressChanged = { setButton(1 shl 4, it) })
        }

        // Right shoulder triggers (RB / RT)
        Row(
            modifier = Modifier
                .align(Alignment.TopEnd)
                .padding(top = 46.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            TouchPillButton("RB", onPressChanged = { setButton(1 shl 5, it) })
            TouchPillButton("RT", onPressChanged = { setRightTrigger(it) })
        }

        // Bottom-left: Virtual Left Stick + D-Pad
        Row(
            modifier = Modifier.align(Alignment.BottomStart),
            verticalAlignment = Alignment.Bottom,
            horizontalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            VirtualAnalogStick(
                size = 116.dp,
                label = "L",
                onMoved = { nx, ny ->
                    state.leftStickX = (nx.coerceIn(-1f, 1f) * Short.MAX_VALUE).roundToInt().toShort()
                    state.leftStickY = ((-ny).coerceIn(-1f, 1f) * Short.MAX_VALUE).roundToInt().toShort()
                    emit()
                },
            )
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                TouchCircleButton("U", 38.dp) { setButton(1 shl 10, it) }
                Row(horizontalArrangement = Arrangement.spacedBy(26.dp)) {
                    TouchCircleButton("L", 38.dp) { setButton(1 shl 12, it) }
                    TouchCircleButton("R", 38.dp) { setButton(1 shl 13, it) }
                }
                TouchCircleButton("D", 38.dp) { setButton(1 shl 11, it) }
            }
        }

        // Bottom-center: Select / Start
        Row(
            modifier = Modifier.align(Alignment.BottomCenter),
            horizontalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            TouchPillButton("VIEW", onPressChanged = { setButton(1 shl 6, it) })
            TouchPillButton("MENU", onPressChanged = { setButton(1 shl 7, it) })
        }

        // Bottom-right: Right Stick + ABXY Diamond
        Row(
            modifier = Modifier.align(Alignment.BottomEnd),
            verticalAlignment = Alignment.Bottom,
            horizontalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            VirtualAnalogStick(
                size = 96.dp,
                label = "R",
                onMoved = { nx, ny ->
                    state.rightStickX = (nx.coerceIn(-1f, 1f) * Short.MAX_VALUE).roundToInt().toShort()
                    state.rightStickY = ((-ny).coerceIn(-1f, 1f) * Short.MAX_VALUE).roundToInt().toShort()
                    emit()
                },
            )
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                TouchCircleButton("Y", 46.dp, accent = Color(0xFFF59E0B)) { setButton(1 shl 3, it) }
                Row(horizontalArrangement = Arrangement.spacedBy(34.dp)) {
                    TouchCircleButton("X", 46.dp, accent = Color(0xFF38BDF8)) { setButton(1 shl 2, it) }
                    TouchCircleButton("B", 46.dp, accent = Color(0xFFEF4444)) { setButton(1 shl 1, it) }
                }
                TouchCircleButton("A", 46.dp, accent = Color(0xFF22C55E)) { setButton(1 shl 0, it) }
            }
        }
    }
}

@Composable
private fun TouchCircleButton(
    label: String,
    size: Dp,
    accent: Color = Color(0xFFE2E8F0),
    onPressChanged: (Boolean) -> Unit,
) {
    var pressed by remember { mutableStateOf(false) }
    Box(
        modifier = Modifier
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
                    awaitFirstDown(requireUnconsumed = false)
                    pressed = true
                    onPressChanged(true)
                    do {
                        val event = awaitPointerEvent()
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
            fontSize = 13.sp,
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
            .background(
                if (pressed) Color(0x99F59E0B) else Color(0x660D1014),
                RoundedCornerShape(10.dp),
            )
            .border(
                1.dp,
                if (pressed) Color(0xFFF59E0B) else Color(0x88CBD5E1),
                RoundedCornerShape(10.dp),
            )
            .pointerInput(Unit) {
                awaitEachGesture {
                    awaitFirstDown(requireUnconsumed = false)
                    pressed = true
                    onPressChanged(true)
                    do {
                        val event = awaitPointerEvent()
                    } while (event.changes.any { it.pressed })
                    pressed = false
                    onPressChanged(false)
                }
            }
            .padding(horizontal = 14.dp, vertical = 9.dp),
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
                .background(Color(0x99F59E0B), CircleShape)
                .border(1.5.dp, Color.White, CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = label,
                color = Color(0xFF0D1014),
                fontSize = 12.sp,
                fontWeight = FontWeight.Bold,
            )
        }
    }
}
