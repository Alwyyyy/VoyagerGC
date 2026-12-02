package dev.alwyyyy.voyagergc

import android.content.Context
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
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
    private val config: GamepadConfig,
    private val onMouseDelta: ((dx: Int, dy: Int, wheelY: Int, buttonsMask: Int) -> Unit)? = null,
    private val onInputChanged: (MobileGamepadState) -> Unit,
) : AutoCloseable {
    constructor(onInputChanged: (MobileGamepadState) -> Unit) :
        this(GamepadConfig(), null, onInputChanged)

    private val handler = Handler(Looper.getMainLooper())
    private var state = MobileGamepadState()
    private var lastSentState: MobileGamepadState? = null
    private var lastMotionEmitNanos = 0L
    private val deadzone = config.deadzonePct / 100f
    private var mouseMode = false
    private var startHeld = false
    private var startConsumed = false
    private var mouseButtons = 0
    private var physicalButtons = 0
    private var touchButtons = 0
    private var touchDevice = -1
    private var touchX = 0f
    private var touchY = 0f
    private var touchTravel = 0f
    private var touchDown = false
    private var touchClicked = false
    private var carryX = 0f
    private var carryY = 0f
    private var carryWheel = 0f
    private var gyroX = 0f
    private var gyroY = 0f
    private var keyButtons = 0
    private var hatButtons = 0
    private var vibrator: Vibrator? = null

    private var motionScheduled = false
    private var mouseScheduled = false

    private val sendMotion = Runnable {
        motionScheduled = false
        lastMotionEmitNanos = System.nanoTime()
        emitIfChanged()
    }

    private val mouseTick = object : Runnable {
        override fun run() {
            mouseScheduled = false
            if (!mouseMode) return
            val scroll = if (config.analogStickScroll) state.rightStickY / 32767f * 24f else 0f
            moveMouse(state.leftStickX / 32767f * 16f, -state.leftStickY / 32767f * 16f, scroll)
            if (hasMouseMotion()) {
                mouseScheduled = true
                handler.postDelayed(this, 8)
            }
        }
    }

    private val toggleMouseMode = Runnable {
        if (!startHeld) return@Runnable
        startConsumed = true
        mouseMode = !mouseMode
        handler.removeCallbacks(sendMotion)
        motionScheduled = false
        mouseButtons = 0
        carryX = 0f
        carryY = 0f
        carryWheel = 0f
        keyButtons = 0
        hatButtons = 0
        state = MobileGamepadState()
        emitMouse()
        emitIfChanged()
    }

    private fun emitMouse(dx: Int = 0, dy: Int = 0, wheelY: Int = 0) {
        onMouseDelta?.invoke(dx, dy, wheelY, mouseButtons or touchButtons or physicalButtons)
    }

    private fun moveMouse(dx: Float, dy: Float, wheelY: Float = 0f) {
        if (!dx.isFinite() || !dy.isFinite() || !wheelY.isFinite()) return
        carryX += dx
        carryY += dy
        carryWheel += wheelY
        val x = carryX.toInt()
        val y = carryY.toInt()
        val wheel = carryWheel.toInt()
        carryX -= x
        carryY -= y
        carryWheel -= wheel
        if (x != 0 || y != 0 || wheel != 0) emitMouse(x, y, wheel)
    }

    private fun hasMouseMotion(): Boolean =
        state.leftStickX != 0.toShort() || state.leftStickY != 0.toShort() ||
            (config.analogStickScroll && state.rightStickY != 0.toShort())

    /** Connect this to ControllerSensorHelper, selecting pointer or right-stick aim. */
    fun applyGyro(yaw: Float, pitch: Float, seconds: Float, asMouse: Boolean = mouseMode) {
        if (!config.enableMotionSensors || !yaw.isFinite() || !pitch.isFinite()) return
        val sens = config.gyroSensitivity.coerceIn(0.25f, 3.5f)
        if (asMouse && onMouseDelta != null) {
            gyroX = 0f
            gyroY = 0f
            emitIfChanged()
            if (seconds.isFinite()) {
                val dt = seconds.coerceIn(0f, 0.05f)
                moveMouse(
                    yaw.coerceIn(-20f, 20f) * dt * 220f * sens,
                    pitch.coerceIn(-20f, 20f) * dt * 220f * sens,
                )
            }
        } else if (!mouseMode) {
            gyroX = (yaw * 0.16f * sens).coerceIn(-0.85f, 0.85f)
            gyroY = (-pitch * 0.16f * sens).coerceIn(-0.85f, 0.85f)
            emitIfChanged()
        }
    }

    /** Requires the app to declare android.permission.VIBRATE. */
    @Suppress("DEPRECATION")
    fun onGamepadRumble(context: Context, low: Int, high: Int) {
        if (!config.emulateRumbleWithPhoneVibration) return
        val motor = vibrator ?: (if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            context.getSystemService(VibratorManager::class.java)?.defaultVibrator
        } else {
            context.getSystemService(Vibrator::class.java)
        })?.also { vibrator = it } ?: return
        if (!motor.hasVibrator()) return
        val amplitude = maxOf(low, high).coerceIn(0, 255)
        try {
            if (amplitude == 0) motor.cancel()
            else motor.vibrate(VibrationEffect.createOneShot(250, amplitude))
        } catch (_: SecurityException) {
            // The caller may be using a build without the vibration permission.
        }
    }

    override fun close() {
        handler.removeCallbacksAndMessages(null)
        motionScheduled = false
        mouseScheduled = false
        startHeld = false
        startConsumed = false
        mouseMode = false
        gyroX = 0f
        gyroY = 0f
        keyButtons = 0
        hatButtons = 0
        touchDown = false
        touchDevice = -1
        if ((mouseButtons or touchButtons or physicalButtons) != 0) {
            mouseButtons = 0
            touchButtons = 0
            physicalButtons = 0
            emitMouse()
        }
        state = MobileGamepadState()
        emitIfChanged()
        runCatching { vibrator?.cancel() }
    }

    private fun emitIfChanged() {
        if (mouseMode) return
        val snapshot = state.copy(
            rightStickX = (state.rightStickX + gyroX * 32767f).toInt().coerceIn(-32767, 32767).toShort(),
            rightStickY = (state.rightStickY + gyroY * 32767f).toInt().coerceIn(-32767, 32767).toShort(),
        )
        if (snapshot != lastSentState) {
            lastSentState = snapshot
            onInputChanged(snapshot)
        }
    }

    fun handleKeyEvent(event: KeyEvent): Boolean {
        if (onMouseDelta != null && config.enableMouseBackForward &&
            event.isFromSource(InputDevice.SOURCE_MOUSE) && event.keyCode == KeyEvent.KEYCODE_BACK
        ) {
            val next = when (event.action) {
                KeyEvent.ACTION_DOWN -> physicalButtons or 8
                KeyEvent.ACTION_UP -> physicalButtons and 8.inv()
                else -> return false
            }
            if (next != physicalButtons) {
                physicalButtons = next
                emitMouse()
            }
            return true
        }
        if (!isGamepadSource(event)) return false
        if (event.action != KeyEvent.ACTION_DOWN && event.action != KeyEvent.ACTION_UP) return false
        val pressed = event.action == KeyEvent.ACTION_DOWN
        if (config.gamepadMouseEmulation && onMouseDelta != null && event.keyCode == KeyEvent.KEYCODE_BUTTON_START) {
            if (pressed && event.repeatCount == 0) {
                startHeld = true
                startConsumed = false
                handler.postDelayed(toggleMouseMode, 1500)
            } else if (!pressed && startHeld) {
                startHeld = false
                handler.removeCallbacks(toggleMouseMode)
                if (!startConsumed && !mouseMode && !event.isCanceled) {
                    state.buttonsMask = state.buttonsMask or 0x0010
                    emitIfChanged()
                    state.buttonsMask = state.buttonsMask and 0x0010.inv()
                    emitIfChanged()
                }
            }
            return true
        }
        if (mouseMode) {
            val mask = when (event.keyCode) {
                KeyEvent.KEYCODE_BUTTON_A -> 1
                KeyEvent.KEYCODE_BUTTON_B -> 2
                else -> return keyCodeToXusbBit(event.keyCode) != null
            }
            val next = if (pressed) mouseButtons or mask else mouseButtons and mask.inv()
            if (next != mouseButtons) {
                mouseButtons = next
                emitMouse()
            }
            return true
        }
        val bit = keyCodeToXusbBit(event.keyCode) ?: return false
        if (event.repeatCount > 0) return true
        keyButtons = if (pressed) keyButtons or bit else keyButtons and bit.inv()
        state.buttonsMask = keyButtons or hatButtons
        emitIfChanged()
        return true
    }

    fun handleMotionEvent(event: MotionEvent): Boolean {
        if (onMouseDelta != null && config.touchpadAsMouse && event.isFromSource(InputDevice.SOURCE_TOUCHPAD)) {
            return handleTouchpad(event)
        }
        if (onMouseDelta != null && config.enableMouseBackForward && event.isFromSource(InputDevice.SOURCE_MOUSE)) {
            val changed = event.actionButton
            val next = mouseNavigationButtons(event.buttonState)
            if (physicalButtons != next || changed == MotionEvent.BUTTON_BACK || changed == MotionEvent.BUTTON_FORWARD) {
                physicalButtons = next
                emitMouse()
                return true
            }
        }
        if (event.actionMasked != MotionEvent.ACTION_MOVE || !event.isFromSource(InputDevice.SOURCE_JOYSTICK)) return false
        state.leftStickX = axisToI16(event.getAxisValue(MotionEvent.AXIS_X))
        state.leftStickY = axisToI16(-event.getAxisValue(MotionEvent.AXIS_Y))

        val rxRaw = rightAxis(event, MotionEvent.AXIS_Z, MotionEvent.AXIS_RX)
        val ryRaw = rightAxis(event, MotionEvent.AXIS_RZ, MotionEvent.AXIS_RY)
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
        var mask = 0
        if (hatY < -0.5f) mask = mask or 0x0001
        if (hatY > 0.5f) mask = mask or 0x0002
        if (hatX < -0.5f) mask = mask or 0x0004
        if (hatX > 0.5f) mask = mask or 0x0008
        hatButtons = mask
        state.buttonsMask = keyButtons or hatButtons

        if (mouseMode) {
            if (hasMouseMotion() && !mouseScheduled) {
                mouseScheduled = true
                handler.post(mouseTick)
            }
        } else {
            val elapsed = System.nanoTime() - lastMotionEmitNanos
            if (elapsed >= 8_000_000L) {
                handler.removeCallbacks(sendMotion)
                sendMotion.run()
            } else if (!motionScheduled) {
                motionScheduled = true
                handler.postDelayed(sendMotion, (8_000_000L - elapsed + 999_999L) / 1_000_000L)
            }
        }
        return true
    }

    private fun rightAxis(event: MotionEvent, primary: Int, alternative: Int): Float {
        val axis = if (event.device?.getMotionRange(primary, event.source) != null) primary else alternative
        return event.getAxisValue(axis)
    }

    private fun mouseNavigationButtons(buttons: Int): Int {
        if (!config.enableMouseBackForward) return 0
        return (if (buttons and MotionEvent.BUTTON_BACK != 0) 8 else 0) or
            (if (buttons and MotionEvent.BUTTON_FORWARD != 0) 16 else 0)
    }

    private fun handleTouchpad(event: MotionEvent): Boolean {
        val action = event.actionMasked
        val previousButtons = touchButtons
        touchButtons = (event.buttonState and 7) or mouseNavigationButtons(event.buttonState)
        if (previousButtons != touchButtons) {
            if (touchButtons != 0) touchClicked = true
            emitMouse()
        }
        when (action) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_HOVER_ENTER -> {
                touchDevice = event.deviceId
                touchX = event.x
                touchY = event.y
                touchTravel = 0f
                touchClicked = touchButtons != 0
                touchDown = action == MotionEvent.ACTION_DOWN
            }
            MotionEvent.ACTION_MOVE, MotionEvent.ACTION_HOVER_MOVE -> {
                if (touchDevice == event.deviceId) {
                    val dx = event.x - touchX
                    val dy = event.y - touchY
                    touchTravel += abs(dx) + abs(dy)
                    moveMouse(dx, dy)
                }
                touchDevice = event.deviceId
                touchX = event.x
                touchY = event.y
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_HOVER_EXIT -> {
                if (action == MotionEvent.ACTION_UP && touchDown && !touchClicked && touchTravel < 8f &&
                    event.eventTime - event.downTime < 200 && previousButtons == 0 && touchButtons == 0
                ) {
                    touchButtons = 1
                    emitMouse()
                    touchButtons = 0
                    emitMouse()
                }
                touchDown = false
                touchDevice = -1
                if (touchButtons != 0) {
                    touchButtons = 0
                    emitMouse()
                }
            }
        }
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
        KeyEvent.KEYCODE_BUTTON_MODE -> 0x0400
        KeyEvent.KEYCODE_BUTTON_A -> if (config.swapFaceButtons) 0x2000 else 0x1000
        KeyEvent.KEYCODE_BUTTON_B -> if (config.swapFaceButtons) 0x1000 else 0x2000
        KeyEvent.KEYCODE_BUTTON_X -> if (config.swapFaceButtons) 0x8000 else 0x4000
        KeyEvent.KEYCODE_BUTTON_Y -> if (config.swapFaceButtons) 0x4000 else 0x8000
        else -> null
    }
}
