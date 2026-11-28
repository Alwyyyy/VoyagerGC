package dev.alwyyyy.voyagergc

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.os.Build

/**
 * Low-latency stereo 16-bit PCM player backed by Android AudioTrack for decoded IMA-ADPCM frames.
 */
class AudioStreamPlayer {
    private var track: AudioTrack? = null
    private var currentSampleRate = 0

    @Synchronized
    fun submitPcm(samples: ShortArray, sampleRate: Int) {
        if (samples.isEmpty()) return
        val sr = sampleRate.coerceIn(16000, 48000)
        if (track == null || currentSampleRate != sr) {
            release()
            val minBuf = AudioTrack.getMinBufferSize(
                sr,
                AudioFormat.CHANNEL_OUT_STEREO,
                AudioFormat.ENCODING_PCM_16BIT,
            ).coerceAtLeast(3840)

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
                        .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
                        .build(),
                )
                .setTransferMode(AudioTrack.MODE_STREAM)
                .setBufferSizeInBytes(minBuf * 2)

            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                builder.setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
            }

            track = builder.build().apply { play() }
            currentSampleRate = sr
        }

        track?.write(samples, 0, samples.size, AudioTrack.WRITE_NON_BLOCKING)
    }

    @Synchronized
    fun release() {
        try {
            track?.pause()
            track?.flush()
            track?.release()
        } catch (_: Throwable) {
        }
        track = null
        currentSampleRate = 0
    }
}
