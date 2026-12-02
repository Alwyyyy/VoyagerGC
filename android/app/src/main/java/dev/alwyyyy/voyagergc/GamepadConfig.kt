package dev.alwyyyy.voyagergc

import android.content.Context
import android.hardware.input.InputManager
import android.os.Handler
import android.os.Looper
import android.view.InputDevice

data class GamepadConfig(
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
    val enableMouseBackForward: Boolean = true,
) {
    init {
        require(deadzonePct in 1..30) { "Gamepad deadzone must be between 1% and 30%" }
    }

    /**
     * Use with a USB Xbox backend. A recognized controller already handled by
     * Android is routed to that backend only when override is enabled.
     */
    fun shouldUseUsbXboxDriver(nativeGamepadAvailable: Boolean): Boolean =
        usbXboxDriverEnabled && (overrideNativeXbox || !nativeGamepadAvailable)

    /** Call on the main thread and close when the owning UI is destroyed. */
    fun observeGamepads(context: Context, onChanged: (List<InputDevice>) -> Unit): AutoCloseable {
        if (!autoDetectGamepad) return AutoCloseable {}
        val manager = context.getSystemService(InputManager::class.java) ?: return AutoCloseable {}
        fun report() {
            onChanged(manager.inputDeviceIds.asSequence().mapNotNull(manager::getInputDevice)
                .filter { !it.isVirtual && (it.supportsSource(InputDevice.SOURCE_GAMEPAD) ||
                    it.supportsSource(InputDevice.SOURCE_JOYSTICK)) }.toList())
        }
        val listener = object : InputManager.InputDeviceListener {
            override fun onInputDeviceAdded(deviceId: Int) = report()
            override fun onInputDeviceChanged(deviceId: Int) = report()
            override fun onInputDeviceRemoved(deviceId: Int) = report()
        }
        manager.registerInputDeviceListener(listener, Handler(Looper.getMainLooper()))
        try {
            report()
        } catch (error: Exception) {
            manager.unregisterInputDeviceListener(listener)
            throw error
        }
        return AutoCloseable { manager.unregisterInputDeviceListener(listener) }
    }
}
