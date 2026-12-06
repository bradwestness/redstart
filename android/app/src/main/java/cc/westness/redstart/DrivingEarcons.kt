package cc.westness.redstart

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.os.SystemClock
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.roundToInt
import kotlin.math.sin

internal const val EARCON_SAMPLE_RATE_HZ = 24_000
private const val EARCON_MIN_REPEAT_MS = 140L
private const val TWO_PI = 2.0 * PI

internal enum class DrivingEarcon {
    LISTENING,
    SENT,
    THINKING,
    INTERRUPTED,
    NEEDS_INPUT,
    CONFIRMED,
    SCREEN_ONLY,
}

internal interface DrivingEarconSink {
    fun play(earcon: DrivingEarcon)
    fun release()
}

internal data class EarconToneStep(
    val frequencyHz: Double,
    val durationMs: Int,
    val gain: Double,
    val gapAfterMs: Int = 0,
)

/**
 * Pure PCM waveform synthesizer for subtle, non-startling Driving Mode audio cues.
 * Every tone uses a raised-cosine envelope so playback starts and ends at zero amplitude
 * without clicks or pops on car speakers or Bluetooth headsets.
 */
internal object DrivingEarconSynthesizer {
    fun stepsFor(earcon: DrivingEarcon): List<EarconToneStep> = when (earcon) {
        DrivingEarcon.LISTENING -> listOf(
            EarconToneStep(frequencyHz = 523.25, durationMs = 55, gain = 0.18, gapAfterMs = 18),
            EarconToneStep(frequencyHz = 659.25, durationMs = 75, gain = 0.21),
        )
        DrivingEarcon.SENT -> listOf(
            EarconToneStep(frequencyHz = 659.25, durationMs = 42, gain = 0.16, gapAfterMs = 14),
            EarconToneStep(frequencyHz = 783.99, durationMs = 58, gain = 0.19),
        )
        DrivingEarcon.THINKING -> listOf(
            EarconToneStep(frequencyHz = 329.63, durationMs = 68, gain = 0.13),
        )
        DrivingEarcon.INTERRUPTED -> listOf(
            EarconToneStep(frequencyHz = 783.99, durationMs = 38, gain = 0.18, gapAfterMs = 14),
            EarconToneStep(frequencyHz = 587.33, durationMs = 56, gain = 0.16),
        )
        DrivingEarcon.NEEDS_INPUT -> listOf(
            EarconToneStep(frequencyHz = 698.46, durationMs = 65, gain = 0.21, gapAfterMs = 38),
            EarconToneStep(frequencyHz = 880.00, durationMs = 85, gain = 0.22),
        )
        DrivingEarcon.CONFIRMED -> listOf(
            EarconToneStep(frequencyHz = 783.99, durationMs = 45, gain = 0.18, gapAfterMs = 16),
            EarconToneStep(frequencyHz = 987.77, durationMs = 72, gain = 0.20),
        )
        DrivingEarcon.SCREEN_ONLY -> listOf(
            EarconToneStep(frequencyHz = 659.25, durationMs = 52, gain = 0.17, gapAfterMs = 18),
            EarconToneStep(frequencyHz = 523.25, durationMs = 52, gain = 0.16, gapAfterMs = 18),
            EarconToneStep(frequencyHz = 440.00, durationMs = 78, gain = 0.15),
        )
    }

    fun synthesize(earcon: DrivingEarcon, sampleRateHz: Int = EARCON_SAMPLE_RATE_HZ): ShortArray {
        val steps = stepsFor(earcon)
        val totalSamples = steps.sumOf { step ->
            msToSamples(step.durationMs, sampleRateHz) + msToSamples(step.gapAfterMs, sampleRateHz)
        }
        if (totalSamples <= 0) return ShortArray(0)
        val buffer = ShortArray(totalSamples)
        var offset = 0
        for (step in steps) {
            val toneSamples = msToSamples(step.durationMs, sampleRateHz)
            writeToneStep(buffer, offset, toneSamples, step.frequencyHz, step.gain, sampleRateHz)
            offset += toneSamples + msToSamples(step.gapAfterMs, sampleRateHz)
        }
        return buffer
    }

    private fun msToSamples(ms: Int, sampleRateHz: Int): Int =
        ((ms.coerceAtLeast(0).toLong() * sampleRateHz.toLong()) / 1000L).toInt()

    private fun writeToneStep(
        buffer: ShortArray,
        offset: Int,
        toneSamples: Int,
        frequencyHz: Double,
        gain: Double,
        sampleRateHz: Int,
    ) {
        if (toneSamples <= 1) return
        val fadeSamples = (toneSamples / 5).coerceIn(1, (sampleRateHz * 0.012).toInt().coerceAtLeast(1))
        val safeGain = gain.coerceIn(0.0, 0.35)
        for (i in 0 until toneSamples) {
            val env = raisedCosineEnvelope(i, toneSamples, fadeSamples)
            val phase = TWO_PI * frequencyHz * i.toDouble() / sampleRateHz.toDouble()
            // Subtle 2nd harmonic adds warmth without sounding harsh or piercing in a car cabin.
            val wave = 0.88 * sin(phase) + 0.12 * sin(2.0 * phase)
            val sample = (wave * env * safeGain * Short.MAX_VALUE).roundToInt()
                .coerceIn(Short.MIN_VALUE.toInt(), Short.MAX_VALUE.toInt())
                .toShort()
            buffer[offset + i] = sample
        }
    }

    private fun raisedCosineEnvelope(index: Int, totalSamples: Int, fadeSamples: Int): Double = when {
        index < fadeSamples -> 0.5 * (1.0 - cos(PI * index.toDouble() / fadeSamples.toDouble()))
        index >= totalSamples - fadeSamples -> {
            val remaining = (totalSamples - 1 - index).coerceAtLeast(0)
            0.5 * (1.0 - cos(PI * remaining.toDouble() / fadeSamples.toDouble()))
        }
        else -> 1.0
    }
}

/**
 * Serialized background [AudioTrack] player for Driving Mode earcons.
 * Pre-renders small PCM buffers on demand and fails silently on headless/test devices.
 */
internal class DrivingEarconPlayer : DrivingEarconSink {
    private val released = AtomicBoolean(false)
    private val playGen = AtomicLong(0L)
    private val trackLock = Any()
    private val pcmCache = HashMap<DrivingEarcon, ShortArray>()
    private var activeTrack: AudioTrack? = null
    private var lastEarcon: DrivingEarcon? = null
    private var lastPlayAtMs: Long = 0L

    private val executor: ExecutorService = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "redstart-driving-earcon").apply { isDaemon = true }
    }

    override fun play(earcon: DrivingEarcon) {
        if (released.get()) return
        val now = SystemClock.uptimeMillis()
        synchronized(trackLock) {
            if (lastEarcon == earcon && now - lastPlayAtMs < EARCON_MIN_REPEAT_MS) return
            lastEarcon = earcon
            lastPlayAtMs = now
        }
        val gen = playGen.incrementAndGet()
        stopActiveTrackLocked()
        runCatching {
            executor.execute {
                if (released.get() || playGen.get() != gen) return@execute
                playBlocking(earcon, gen)
            }
        }
    }

    override fun release() {
        if (!released.compareAndSet(false, true)) return
        playGen.incrementAndGet()
        stopActiveTrackLocked()
        runCatching { executor.shutdownNow() }
    }

    private fun stopActiveTrackLocked() {
        synchronized(trackLock) {
            val track = activeTrack
            activeTrack = null
            if (track != null) {
                runCatching { track.pause() }
                runCatching { track.stop() }
            }
        }
    }

    private fun isCurrent(gen: Long): Boolean = !released.get() && playGen.get() == gen

    private fun createStaticTrack(byteCount: Int): AudioTrack? {
        val track = runCatching {
            AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_ASSISTANT)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                        .build(),
                )
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setSampleRate(EARCON_SAMPLE_RATE_HZ)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                        .build(),
                )
                .setTransferMode(AudioTrack.MODE_STATIC)
                .setBufferSizeInBytes(byteCount)
                .build()
        }.getOrNull() ?: return null
        if (track.state != AudioTrack.STATE_INITIALIZED) {
            runCatching { track.release() }
            return null
        }
        return track
    }

    private fun waitForPlaybackEnd(durationMs: Long, gen: Long) {
        val deadline = SystemClock.uptimeMillis() + durationMs
        while (isCurrent(gen) && SystemClock.uptimeMillis() < deadline && !Thread.interrupted()) {
            try {
                Thread.sleep(15L)
            } catch (_: InterruptedException) {
                break
            }
        }
    }

    private fun playBlocking(earcon: DrivingEarcon, gen: Long) {
        val samples = synchronized(pcmCache) {
            pcmCache.getOrPut(earcon) { DrivingEarconSynthesizer.synthesize(earcon) }
        }
        if (samples.isEmpty() || !isCurrent(gen)) return

        val track = createStaticTrack(samples.size * 2) ?: return
        try {
            val written = track.write(samples, 0, samples.size)
            if (written > 0) {
                val started = synchronized(trackLock) {
                    if (!isCurrent(gen)) {
                        false
                    } else {
                        activeTrack = track
                        track.play()
                        true
                    }
                }
                if (started) {
                    val durationMs = ((samples.size * 1000L) / EARCON_SAMPLE_RATE_HZ) + 25L
                    waitForPlaybackEnd(durationMs, gen)
                }
            }
        } catch (_: Throwable) {
            // Audio HAL or headless Robolectric environments can reject AudioTrack playback.
        } finally {
            synchronized(trackLock) {
                if (activeTrack === track) activeTrack = null
            }
            runCatching { track.stop() }
            runCatching { track.release() }
        }
    }
}
