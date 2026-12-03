package dev.alwyyyy.voyagergc

import android.content.Context
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.InputDevice
import android.view.Surface

/** Call start and close on the main thread. Rates are radians per second. */
class ControllerSensorHelper(
    context: Context,
    private val config: GamepadConfig,
    private val displayRotation: () -> Int,
    private val onGyro: (yaw: Float, pitch: Float, seconds: Float) -> Unit,
) : SensorEventListener, AutoCloseable {
    private val phoneSensors = context.getSystemService(SensorManager::class.java)
    private val handler = Handler(Looper.getMainLooper())
    private var manager: SensorManager? = null
    private var usingPhoneGyro = false
    private var lastTimestamp = 0L

    fun start(controller: InputDevice? = null): Boolean {
        close()
        if (!config.enableMotionSensors) return false
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
            register(controller?.sensorManager)
        ) return true
        usingPhoneGyro = config.emulateMotionWithPhoneGyro && register(phoneSensors)
        return usingPhoneGyro
    }

    private fun register(source: SensorManager?): Boolean {
        val sensor = source?.getDefaultSensor(Sensor.TYPE_GYROSCOPE) ?: return false
        if (!source.registerListener(this, sensor, 10_000, handler)) return false
        manager = source
        return true
    }

    override fun onSensorChanged(event: SensorEvent) {
        if (manager == null || event.values.size < 3) return
        val previous = lastTimestamp
        lastTimestamp = event.timestamp
        if (previous == 0L || event.timestamp <= previous) return
        val seconds = ((event.timestamp - previous) / 1_000_000_000f).coerceAtMost(0.05f)
        val x = event.values[0]
        val y = event.values[1]
        if (!x.isFinite() || !y.isFinite()) return
        if (!usingPhoneGyro) {
            onGyro(-y, x, seconds)
            return
        }

        // The Android gyro reports in the device's natural orientation.
        when (displayRotation()) {
            Surface.ROTATION_90 -> onGyro(-x, y, seconds)
            Surface.ROTATION_180 -> onGyro(y, x, seconds)
            Surface.ROTATION_270 -> onGyro(x, -y, seconds)
            else -> onGyro(-y, -x, seconds)
        }
    }

    override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) = Unit

    override fun close() {
        manager?.unregisterListener(this)
        manager = null
        usingPhoneGyro = false
        lastTimestamp = 0L
        onGyro(0f, 0f, 0f)
    }
}
