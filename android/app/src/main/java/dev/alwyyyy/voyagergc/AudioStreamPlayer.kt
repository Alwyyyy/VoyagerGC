package dev.alwyyyy.voyagergc

import android.content.Context
import android.content.Intent
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.media.audiofx.AudioEffect
import android.os.Build

/**
 * Low-latency interleaved 16-bit PCM player backed by Android AudioTrack for decoded IMA-ADPCM frames.
 */
class AudioStreamPlayer {
    private var track: AudioTrack? = null
    private var currentSampleRate = 0
    private var currentChannels = 0
    private var pendingSamples: ShortArray? = null
    private var pendingOffset = 0
    private var equalizerContext: Context? = null
    private var equalizerSessionId: Int? = null

    fun submitPcm(samples: ShortArray, sampleRate: Int) = submitPcm(samples, sampleRate, 2)

    @Synchronized
    fun submitPcm(samples: ShortArray, sampleRate: Int, channels: Int) {
        val channelMask = when (channels) {
            2 -> AudioFormat.CHANNEL_OUT_STEREO
            6 -> AudioFormat.CHANNEL_OUT_5POINT1
            8 -> AudioFormat.CHANNEL_OUT_7POINT1_SURROUND
            else -> return
        }
        if (samples.isEmpty() || samples.size % channels != 0) return
        val sr = sampleRate.coerceIn(16000, 48000)
        if (track == null || currentSampleRate != sr || currentChannels != channels) {
            release()
            val minBuf = AudioTrack.getMinBufferSize(
                sr,
                channelMask,
                AudioFormat.ENCODING_PCM_16BIT,
            )
            if (minBuf <= 0) return
            val bytesPerFrame = channels * Short.SIZE_BYTES
            val bufferSize = ((maxOf(minBuf, sr / 50 * bytesPerFrame) + bytesPerFrame - 1) /
                bytesPerFrame) * bytesPerFrame * 2

            val builder = AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_GAME)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                        .build(),
                )
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setSampleRate(sr)
                        .setChannelMask(channelMask)
                        .build(),
                )
                .setTransferMode(AudioTrack.MODE_STREAM)
                .setBufferSizeInBytes(bufferSize)

            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && equalizerContext == null) {
                builder.setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
            }

            val next = runCatching { builder.build() }.getOrNull() ?: return
            if (next.state != AudioTrack.STATE_INITIALIZED) {
                next.release()
                return
            }
            track = next
            openEqualizerSession()
            if (runCatching { next.setVolume(1.35f); next.play() }.isFailure) {
                release()
                return
            }
            currentChannels = channels
            currentSampleRate = sr
        }

        val active = track ?: return
        pendingSamples?.let { pending ->
            val written = active.write(pending, pendingOffset, pending.size - pendingOffset, AudioTrack.WRITE_NON_BLOCKING)
            if (written < 0) {
                release()
                return
            }
            pendingOffset += written
            if (pendingOffset < pending.size) return
            pendingSamples = null
        }
        val written = active.write(samples, 0, samples.size, AudioTrack.WRITE_NON_BLOCKING)
        if (written < 0) {
            release()
        } else if (written < samples.size) {
            pendingSamples = samples
            pendingOffset = written
        }
    }

    @Synchronized
    fun setSystemEqualizerEnabled(context: Context, enabled: Boolean) {
        if (enabled) {
            equalizerContext = context.applicationContext
            openEqualizerSession()
        } else {
            closeEqualizerSession()
            equalizerContext = null
        }
    }

    private fun openEqualizerSession() {
        val context = equalizerContext ?: return
        val sessionId = track?.audioSessionId ?: return
        if (sessionId <= 0 || equalizerSessionId == sessionId) return
        if (sendEqualizerBroadcast(context, AudioEffect.ACTION_OPEN_AUDIO_EFFECT_CONTROL_SESSION, sessionId)) {
            equalizerSessionId = sessionId
        }
    }

    private fun closeEqualizerSession() {
        val sessionId = equalizerSessionId ?: return
        equalizerSessionId = null
        equalizerContext?.let {
            sendEqualizerBroadcast(it, AudioEffect.ACTION_CLOSE_AUDIO_EFFECT_CONTROL_SESSION, sessionId)
        }
    }

    private fun sendEqualizerBroadcast(context: Context, action: String, sessionId: Int): Boolean =
        runCatching {
            context.sendBroadcast(
                Intent(action)
                    .putExtra(AudioEffect.EXTRA_AUDIO_SESSION, sessionId)
                    .putExtra(AudioEffect.EXTRA_PACKAGE_NAME, context.packageName)
                    .putExtra(AudioEffect.EXTRA_CONTENT_TYPE, AudioEffect.CONTENT_TYPE_GAME),
            )
        }.isSuccess

    @Synchronized
    fun release() {
        closeEqualizerSession()
        val old = track
        track = null
        pendingSamples = null
        pendingOffset = 0
        currentSampleRate = 0
        currentChannels = 0
        if (old != null) {
            runCatching { old.pause() }
            runCatching { old.flush() }
            runCatching { old.release() }
        }
    }
}
