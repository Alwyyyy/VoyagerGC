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

/** Call start and close on the main thread. Rates are radians per second. */
class ControllerSensorHelper(
    context: Context,
    private val config: GamepadConfig,
    private val onGyro: (yaw: Float, pitch: Float, seconds: Float) -> Unit,
) : SensorEventListener, AutoCloseable {
    private val phoneSensors = context.getSystemService(SensorManager::class.java)
    private val handler = Handler(Looper.getMainLooper())
    private var manager: SensorManager? = null
    private var lastTimestamp = 0L

    fun start(controller: InputDevice? = null): Boolean {
        close()
        if (!config.enableMotionSensors) return false
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S &&
            register(controller?.sensorManager)
        ) return true
        return config.emulateMotionWithPhoneGyro && register(phoneSensors)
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
        val yaw = -event.values[1]
        val pitch = event.values[0]
        if (yaw.isFinite() && pitch.isFinite()) onGyro(yaw, pitch, seconds)
    }

    override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) = Unit

    override fun close() {
        manager?.unregisterListener(this)
        manager = null
        lastTimestamp = 0L
        onGyro(0f, 0f, 0f)
    }
}
