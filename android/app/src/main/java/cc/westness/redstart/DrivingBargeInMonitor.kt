package cc.westness.redstart

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.AudioEffect
import android.media.audiofx.NoiseSuppressor
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.core.content.ContextCompat
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.sqrt

private const val BARGE_IN_SAMPLE_RATE_HZ = 16_000
private const val BARGE_IN_FRAME_MS = 20
private const val BARGE_IN_FRAME_SAMPLES = (BARGE_IN_SAMPLE_RATE_HZ * BARGE_IN_FRAME_MS) / 1000
private const val BARGE_IN_STOP_JOIN_MS = 250L
private const val MAX_CONSECUTIVE_ZERO_READS = 20
private const val REARM_NONE = -1L
private const val REARM_DEFAULT = 0L

internal data class BargeInConfig(
    val onsetGraceMs: Long = 450L,
    val sustainedSpeechMs: Long = 240L,
    val maxDipToleranceMs: Long = 45L,
    val minAbsoluteRms: Float = 0.095f,
    val snrMultiplier: Float = 2.6f,
    val initialNoiseFloorRms: Float = 0.032f,
    val maxNoiseFloorRms: Float = 0.20f,
    val noiseFloorAlpha: Float = 0.08f,
) {
    companion object {
        val HARDWARE_AEC = BargeInConfig()
        val SOFTWARE_FALLBACK = BargeInConfig(
            onsetGraceMs = 550L,
            sustainedSpeechMs = 300L,
            maxDipToleranceMs = 40L,
            minAbsoluteRms = 0.16f,
            snrMultiplier = 3.2f,
            initialNoiseFloorRms = 0.045f,
        )
    }
}

/**
 * Pure, deterministic voice-activity detector for acoustic-echo-cancelled barge-in.
 * Suppresses TTS onset transients and road/cabin noise while triggering reliably on sustained speech.
 */
internal class DrivingBargeInDetector(
    private val config: BargeInConfig = BargeInConfig.HARDWARE_AEC,
) {
    private var armedAtMs: Long = -1L
    private var activeGraceMs: Long = config.onsetGraceMs
    private var noiseFloorRms: Float = config.initialNoiseFloorRms
    private var speechStartMs: Long = -1L
    private var lastSpeechFrameMs: Long = -1L
    private var triggered: Boolean = false

    fun reset(nowMs: Long = 0L) {
        armedAtMs = nowMs
        activeGraceMs = config.onsetGraceMs
        noiseFloorRms = config.initialNoiseFloorRms
        speechStartMs = -1L
        lastSpeechFrameMs = -1L
        triggered = false
    }

    fun rearmOnsetGrace(nowMs: Long, graceMs: Long = config.onsetGraceMs) {
        armedAtMs = nowMs
        activeGraceMs = graceMs.coerceAtLeast(0L)
        speechStartMs = -1L
        lastSpeechFrameMs = -1L
        noiseFloorRms = maxOf(noiseFloorRms, config.initialNoiseFloorRms)
    }

    fun defaultOnsetGraceMs(): Long = config.onsetGraceMs

    fun currentNoiseFloor(): Float = noiseFloorRms

    /**
     * Feeds one PCM frame's normalized RMS in `[0f, 1f]`.
     * Returns `true` exactly once when sustained speech exceeds the adaptive threshold.
     */
    fun onRmsFrame(rms: Float, nowMs: Long): Boolean {
        if (triggered || !rms.isFinite() || rms < 0f) return false
        val clamped = rms.coerceIn(0f, 1f)
        if (armedAtMs < 0L) armedAtMs = nowMs

        if (nowMs - armedAtMs < activeGraceMs) {
            updateNoiseFloor(clamped)
            return false
        }

        val threshold = maxOf(config.minAbsoluteRms, noiseFloorRms * config.snrMultiplier)
        if (clamped >= threshold) {
            if (speechStartMs < 0L) {
                speechStartMs = nowMs
            }
            lastSpeechFrameMs = nowMs
            if (nowMs - speechStartMs >= config.sustainedSpeechMs) {
                triggered = true
                return true
            }
            return false
        }

        updateNoiseFloor(clamped)
        if (speechStartMs >= 0L && nowMs - lastSpeechFrameMs > config.maxDipToleranceMs) {
            speechStartMs = -1L
            lastSpeechFrameMs = -1L
        }
        return false
    }

    private fun updateNoiseFloor(rms: Float) {
        val updated = noiseFloorRms + config.noiseFloorAlpha * (rms - noiseFloorRms)
        noiseFloorRms = updated.coerceIn(0.005f, config.maxNoiseFloorRms)
    }

    companion object {
        fun computeNormalizedRms(samples: ShortArray, count: Int): Float {
            val safeCount = count.coerceIn(0, samples.size)
            if (safeCount <= 0) return 0f
            var sumSq = 0.0
            for (i in 0 until safeCount) {
                val norm = samples[i].toDouble() / Short.MAX_VALUE.toDouble()
                sumSq += norm * norm
            }
            val rms = sqrt(sumSq / safeCount.toDouble()).toFloat()
            return if (rms.isFinite()) rms.coerceIn(0f, 1f) else 0f
        }
    }
}

internal interface DrivingBargeInController {
    val isMonitoring: Boolean
    fun start(onBargeInDetected: () -> Unit)
    fun rearmOnsetGrace(graceMs: Long? = null) {}
    fun stop()
    fun release()
}

/**
 * Hardware acoustic-echo-cancelled voice barge-in monitor backed by [AudioRecord] using
 * [MediaRecorder.AudioSource.VOICE_COMMUNICATION] + [AcousticEchoCanceler] + [NoiseSuppressor].
 *
 * Strictly mutually exclusive with [android.speech.SpeechRecognizer]: [stop] synchronously closes
 * [AudioRecord] and releases audio effects before returning so mic handoff never contends.
 */
internal class DrivingBargeInMonitor(
    private val context: Context,
) : DrivingBargeInController {
    private val lock = Any()
    private val mainHandler = Handler(Looper.getMainLooper())
    private val active = AtomicBoolean(false)
    private val released = AtomicBoolean(false)
    private val sessionGen = AtomicLong(0L)
    private val pendingRearmGraceMs = AtomicLong(REARM_NONE)
    private var workerThread: Thread? = null
    private var activeRecord: AudioRecord? = null

    override val isMonitoring: Boolean
        get() = active.get()

    override fun start(onBargeInDetected: () -> Unit) {
        if (released.get() || active.get()) return
        if (!hasRecordAudioPermission()) return
        val priorThread = synchronized(lock) { workerThread }
        if (priorThread != null && priorThread.isAlive && priorThread !== Thread.currentThread()) {
            runCatching { priorThread.join(BARGE_IN_STOP_JOIN_MS) }
        }
        synchronized(lock) {
            if (released.get() || active.get()) return
            if (workerThread?.isAlive == true) return
            pendingRearmGraceMs.set(REARM_NONE)
            val gen = sessionGen.incrementAndGet()
            active.set(true)
            val thread = Thread(
                { runCaptureLoop(gen, onBargeInDetected) },
                "redstart-driving-bargein-$gen",
            ).apply {
                isDaemon = true
            }
            workerThread = thread
            thread.start()
        }
    }

    override fun rearmOnsetGrace(graceMs: Long?) {
        if (!active.get()) return
        pendingRearmGraceMs.set(graceMs?.coerceAtLeast(1L) ?: REARM_DEFAULT)
    }

    override fun stop() {
        val threadToJoin: Thread?
        val recordToStop: AudioRecord?
        synchronized(lock) {
            sessionGen.incrementAndGet()
            active.set(false)
            pendingRearmGraceMs.set(REARM_NONE)
            threadToJoin = workerThread
            recordToStop = activeRecord
        }
        runCatching { recordToStop?.stop() }
        threadToJoin?.interrupt()
        if (threadToJoin != null && threadToJoin !== Thread.currentThread()) {
            runCatching { threadToJoin.join(BARGE_IN_STOP_JOIN_MS) }
        }
    }

    override fun release() {
        released.set(true)
        stop()
    }

    private fun hasRecordAudioPermission(): Boolean =
        ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.RECORD_AUDIO,
        ) == PackageManager.PERMISSION_GRANTED

    private fun isSessionActive(gen: Long): Boolean =
        !released.get() && active.get() && sessionGen.get() == gen

    @SuppressLint("MissingPermission")
    private fun openAudioRecord(): AudioRecord? {
        val minBuf = runCatching {
            AudioRecord.getMinBufferSize(
                BARGE_IN_SAMPLE_RATE_HZ,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            )
        }.getOrDefault(-1)
        if (minBuf <= 0) return null
        val bufBytes = maxOf(minBuf, BARGE_IN_FRAME_SAMPLES * 2 * 4)
        val record = runCatching {
            AudioRecord(
                MediaRecorder.AudioSource.VOICE_COMMUNICATION,
                BARGE_IN_SAMPLE_RATE_HZ,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                bufBytes,
            )
        }.getOrNull() ?: return null
        if (record.state != AudioRecord.STATE_INITIALIZED) {
            runCatching { record.release() }
            return null
        }
        return record
    }

    private fun installActiveRecord(record: AudioRecord, gen: Long): Boolean = synchronized(lock) {
        if (!isSessionActive(gen)) {
            false
        } else {
            activeRecord = record
            true
        }
    }

    private fun streamFramesUntilBargeIn(
        record: AudioRecord,
        detector: DrivingBargeInDetector,
        gen: Long,
    ): Boolean {
        if (!isSessionActive(gen)) return false
        record.startRecording()
        detector.reset(SystemClock.uptimeMillis())
        val frame = ShortArray(BARGE_IN_FRAME_SAMPLES)
        var zeroReads = 0
        while (isSessionActive(gen) && !Thread.currentThread().isInterrupted) {
            val read = record.read(frame, 0, frame.size)
            if (read < 0) return false
            if (read == 0) {
                zeroReads += 1
                if (zeroReads >= MAX_CONSECUTIVE_ZERO_READS) return false
                continue
            }
            zeroReads = 0
            val now = SystemClock.uptimeMillis()
            val pendingGrace = pendingRearmGraceMs.getAndSet(REARM_NONE)
            if (pendingGrace != REARM_NONE) {
                val grace = if (pendingGrace > 0L) pendingGrace else detector.defaultOnsetGraceMs()
                detector.rearmOnsetGrace(now, grace)
            }
            val rms = DrivingBargeInDetector.computeNormalizedRms(frame, read)
            if (detector.onRmsFrame(rms, now)) return true
        }
        return false
    }

    private fun runCaptureLoop(gen: Long, onBargeInDetected: () -> Unit) {
        var record: AudioRecord? = null
        var aec: AcousticEchoCanceler? = null
        var ns: NoiseSuppressor? = null
        var triggered = false
        try {
            record = openAudioRecord()
            if (record != null) {
                aec = attachEchoCanceler(record.audioSessionId)
                ns = attachNoiseSuppressor(record.audioSessionId)
                if (installActiveRecord(record, gen)) {
                    val detector = DrivingBargeInDetector(
                        if (aec != null) BargeInConfig.HARDWARE_AEC else BargeInConfig.SOFTWARE_FALLBACK,
                    )
                    triggered = streamFramesUntilBargeIn(record, detector, gen)
                }
            }
        } catch (_: Throwable) {
            triggered = false
        } finally {
            finishCaptureSession(gen, record, aec, ns, keepActiveForDispatch = triggered)
        }

        // AudioRecord is guaranteed released before dispatching so SpeechRecognizer can claim the mic cleanly.
        if (triggered) {
            dispatchBargeInOnMain(gen, onBargeInDetected)
        }
    }

    private fun finishCaptureSession(
        gen: Long,
        record: AudioRecord?,
        aec: AcousticEchoCanceler?,
        ns: NoiseSuppressor?,
        keepActiveForDispatch: Boolean,
    ) {
        synchronized(lock) {
            if (record != null && activeRecord === record) activeRecord = null
            val preserveActive = keepActiveForDispatch && !released.get() && sessionGen.get() == gen
            if (!preserveActive && sessionGen.get() == gen) active.set(false)
        }
        if (record != null) releaseResources(record, aec, ns)
        synchronized(lock) {
            if (workerThread === Thread.currentThread()) workerThread = null
        }
    }

    internal fun dispatchBargeInOnMain(gen: Long, onBargeInDetected: () -> Unit) {
        val stillValid = synchronized(lock) {
            if (!released.get() && sessionGen.get() == gen) {
                true
            } else {
                if (sessionGen.get() == gen) active.set(false)
                false
            }
        }
        if (!stillValid) return
        val posted = mainHandler.post {
            val shouldDispatch = synchronized(lock) {
                if (!released.get() && sessionGen.get() == gen) {
                    active.set(false)
                    true
                } else {
                    false
                }
            }
            if (shouldDispatch) onBargeInDetected()
        }
        if (!posted) {
            synchronized(lock) {
                if (sessionGen.get() == gen) active.set(false)
            }
        }
    }

    private fun attachEchoCanceler(audioSessionId: Int): AcousticEchoCanceler? {
        if (!runCatching { AcousticEchoCanceler.isAvailable() }.getOrDefault(false)) return null
        val effect = runCatching { AcousticEchoCanceler.create(audioSessionId) }.getOrNull() ?: return null
        val enabled = runCatching {
            effect.setEnabled(true) == AudioEffect.SUCCESS && effect.enabled
        }.getOrDefault(false)
        if (!enabled) {
            runCatching { effect.release() }
            return null
        }
        return effect
    }

    private fun attachNoiseSuppressor(audioSessionId: Int): NoiseSuppressor? {
        if (!runCatching { NoiseSuppressor.isAvailable() }.getOrDefault(false)) return null
        val effect = runCatching { NoiseSuppressor.create(audioSessionId) }.getOrNull() ?: return null
        val enabled = runCatching {
            effect.setEnabled(true) == AudioEffect.SUCCESS && effect.enabled
        }.getOrDefault(false)
        if (!enabled) {
            runCatching { effect.release() }
            return null
        }
        return effect
    }

    private fun releaseResources(
        record: AudioRecord,
        aec: AcousticEchoCanceler?,
        ns: NoiseSuppressor?,
    ) {
        runCatching { record.stop() }
        runCatching { aec?.release() }
        runCatching { ns?.release() }
        runCatching { record.release() }
    }
}
