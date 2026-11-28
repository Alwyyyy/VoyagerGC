package dev.alwyyyy.voyagergc

import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import kotlin.math.abs

data class MobileGamepadState(
    var buttonsMask: Int = 0,
    var leftTrigger: Int = 0,
    var rightTrigger: Int = 0,
    var leftStickX: Short = 0,
    var leftStickY: Short = 0,
    var rightStickX: Short = 0,
    var rightStickY: Short = 0,
)

/**
 * Translates Android telescopic Bluetooth/USB controller events (e.g., JK03 / Xbox mode)
 * into Voyager GC's compact binary GamepadState payload.
 */
class GamepadHandler(
    private val onInputChanged: (MobileGamepadState) -> Unit,
) {
    private val state = MobileGamepadState()
    private val deadzone = 0.08f

    fun handleKeyEvent(event: KeyEvent): Boolean {
        if (!isGamepadSource(event.source)) return false
        val bit = keyCodeToBit(event.keyCode) ?: return false
        val pressed = event.action == KeyEvent.ACTION_DOWN
        state.buttonsMask = if (pressed) {
            state.buttonsMask or bit
        } else {
            state.buttonsMask and bit.inv()
        }
        onInputChanged(state.copy())
        return true
    }

    fun handleMotionEvent(event: MotionEvent): Boolean {
        if (!isGamepadSource(event.source)) return false
        state.leftStickX = axisToI16(event.getAxisValue(MotionEvent.AXIS_X))
        state.leftStickY = axisToI16(-event.getAxisValue(MotionEvent.AXIS_Y))
        state.rightStickX = axisToI16(event.getAxisValue(MotionEvent.AXIS_Z))
        state.rightStickY = axisToI16(-event.getAxisValue(MotionEvent.AXIS_RZ))
        state.leftTrigger = (event.getAxisValue(MotionEvent.AXIS_LTRIGGER).coerceIn(0f, 1f) * 255).toInt()
        state.rightTrigger = (event.getAxisValue(MotionEvent.AXIS_RTRIGGER).coerceIn(0f, 1f) * 255).toInt()
        onInputChanged(state.copy())
        return true
    }

    private fun axisToI16(raw: Float): Short {
        val v = if (abs(raw) < deadzone) 0f else raw.coerceIn(-1f, 1f)
        return (v * Short.MAX_VALUE).toInt().toShort()
    }

    private fun isGamepadSource(source: Int): Boolean =
        (source and InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD ||
            (source and InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK

    private fun keyCodeToBit(keyCode: Int): Int? = when (keyCode) {
        KeyEvent.KEYCODE_BUTTON_A -> 1 shl 0
        KeyEvent.KEYCODE_BUTTON_B -> 1 shl 1
        KeyEvent.KEYCODE_BUTTON_X -> 1 shl 2
        KeyEvent.KEYCODE_BUTTON_Y -> 1 shl 3
        KeyEvent.KEYCODE_BUTTON_L1 -> 1 shl 4
        KeyEvent.KEYCODE_BUTTON_R1 -> 1 shl 5
        KeyEvent.KEYCODE_BUTTON_SELECT -> 1 shl 6
        KeyEvent.KEYCODE_BUTTON_START -> 1 shl 7
        KeyEvent.KEYCODE_BUTTON_THUMBL -> 1 shl 8
        KeyEvent.KEYCODE_BUTTON_THUMBR -> 1 shl 9
        KeyEvent.KEYCODE_DPAD_UP -> 1 shl 10
        KeyEvent.KEYCODE_DPAD_DOWN -> 1 shl 11
        KeyEvent.KEYCODE_DPAD_LEFT -> 1 shl 12
        KeyEvent.KEYCODE_DPAD_RIGHT -> 1 shl 13
        else -> null
    }
}
