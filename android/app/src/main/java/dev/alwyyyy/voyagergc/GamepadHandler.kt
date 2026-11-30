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
    private var lastSentState: MobileGamepadState? = null
    private val deadzone = 0.08f

    private fun emitIfChanged() {
        val snapshot = state.copy()
        if (snapshot != lastSentState) {
            lastSentState = snapshot
            onInputChanged(snapshot)
        }
    }

    fun handleKeyEvent(event: KeyEvent): Boolean {
        if (!isGamepadSource(event)) return false
        val bit = keyCodeToXusbBit(event.keyCode) ?: return false
        if (event.repeatCount > 0) return true
        val pressed = event.action == KeyEvent.ACTION_DOWN
        state.buttonsMask = if (pressed) {
            state.buttonsMask or bit
        } else {
            state.buttonsMask and bit.inv()
        }
        emitIfChanged()
        return true
    }

    fun handleMotionEvent(event: MotionEvent): Boolean {
        if (!isGamepadSource(event)) return false
        state.leftStickX = axisToI16(event.getAxisValue(MotionEvent.AXIS_X))
        state.leftStickY = axisToI16(-event.getAxisValue(MotionEvent.AXIS_Y))

        val rxRaw = event.getAxisValue(MotionEvent.AXIS_Z).let {
            if (abs(it) > 0.01f) it else event.getAxisValue(MotionEvent.AXIS_RX)
        }
        val ryRaw = event.getAxisValue(MotionEvent.AXIS_RZ).let {
            if (abs(it) > 0.01f) it else event.getAxisValue(MotionEvent.AXIS_RY)
        }
        state.rightStickX = axisToI16(rxRaw)
        state.rightStickY = axisToI16(-ryRaw)

        val ltRaw = maxOf(
            event.getAxisValue(MotionEvent.AXIS_LTRIGGER),
            event.getAxisValue(MotionEvent.AXIS_BRAKE),
        )
        val rtRaw = maxOf(
            event.getAxisValue(MotionEvent.AXIS_RTRIGGER),
            event.getAxisValue(MotionEvent.AXIS_GAS),
        )
        state.leftTrigger = (ltRaw.coerceIn(0f, 1f) * 255).toInt()
        state.rightTrigger = (rtRaw.coerceIn(0f, 1f) * 255).toInt()

        // Physical controllers on Android typically report D-Pad via AXIS_HAT_X / AXIS_HAT_Y.
        val hatX = event.getAxisValue(MotionEvent.AXIS_HAT_X)
        val hatY = event.getAxisValue(MotionEvent.AXIS_HAT_Y)
        var mask = state.buttonsMask and (0x0001 or 0x0002 or 0x0004 or 0x0008).inv()
        if (hatY < -0.5f) mask = mask or 0x0001
        if (hatY > 0.5f) mask = mask or 0x0002
        if (hatX < -0.5f) mask = mask or 0x0004
        if (hatX > 0.5f) mask = mask or 0x0008
        state.buttonsMask = mask

        emitIfChanged()
        return true
    }

    private fun axisToI16(raw: Float): Short {
        val v = if (abs(raw) < deadzone) 0f else raw.coerceIn(-1f, 1f)
        return (v * Short.MAX_VALUE).toInt().toShort()
    }

    private fun isGamepadSource(event: android.view.InputEvent): Boolean {
        val src = event.source or (event.device?.sources ?: 0)
        return (src and InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD ||
            (src and InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK ||
            (src and InputDevice.SOURCE_DPAD) == InputDevice.SOURCE_DPAD
    }

    // Xbox 360 XUSB_REPORT wButtons bitmask expected by ViGEmBus.
    private fun keyCodeToXusbBit(keyCode: Int): Int? = when (keyCode) {
        KeyEvent.KEYCODE_DPAD_UP -> 0x0001
        KeyEvent.KEYCODE_DPAD_DOWN -> 0x0002
        KeyEvent.KEYCODE_DPAD_LEFT -> 0x0004
        KeyEvent.KEYCODE_DPAD_RIGHT -> 0x0008
        KeyEvent.KEYCODE_BUTTON_START -> 0x0010
        KeyEvent.KEYCODE_BUTTON_SELECT -> 0x0020
        KeyEvent.KEYCODE_BUTTON_THUMBL -> 0x0040
        KeyEvent.KEYCODE_BUTTON_THUMBR -> 0x0080
        KeyEvent.KEYCODE_BUTTON_L1 -> 0x0100
        KeyEvent.KEYCODE_BUTTON_R1 -> 0x0200
        KeyEvent.KEYCODE_BUTTON_A -> 0x1000
        KeyEvent.KEYCODE_BUTTON_B -> 0x2000
        KeyEvent.KEYCODE_BUTTON_X -> 0x4000
        KeyEvent.KEYCODE_BUTTON_Y -> 0x8000
        else -> null
    }
}
