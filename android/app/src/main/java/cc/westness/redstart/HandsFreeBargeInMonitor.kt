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
private const val BARGE_IN_MAX_FRAME_STEP_MS = 60L
// ~300 Hz 1st-order high-pass filter at 16 kHz to attenuate engine drone, tire roar, HVAC, and pothole thuds.
private const val BARGE_IN_HIGH_PASS_ALPHA = 0.8946f
private const val MAX_CONSECUTIVE_ZERO_READS = 20
private const val REARM_NONE = -1L

internal data class BargeInConfig(
    val onsetGraceMs: Long = 800L,
    val sustainedSpeechMs: Long = 520L,
    val maxDipToleranceMs: Long = 60L,
    val minAbsoluteRms: Float = 0.16f,
    val snrMultiplier: Float = 3.2f,
    val initialNoiseFloorRms: Float = 0.045f,
    val maxNoiseFloorRms: Float = 0.15f,
    val noiseFloorRiseAlpha: Float = 0.10f,
    val noiseFloorDecayAlpha: Float = 0.04f,
) {
    companion object {
        val HARDWARE_AEC = BargeInConfig()
        val SOFTWARE_FALLBACK = BargeInConfig(
            onsetGraceMs = 950L,
            sustainedSpeechMs = 600L,
            maxDipToleranceMs = 55L,
            minAbsoluteRms = 0.22f,
            snrMultiplier = 3.6f,
            initialNoiseFloorRms = 0.055f,
            maxNoiseFloorRms = 0.18f,
        )
    }
}

/**
 * Stateful 1st-order high-pass filter (~300 Hz @ 16 kHz) that removes DC mic bias and low-frequency
 * road/engine/HVAC rumble while preserving human vocal formants for car-cabin barge-in detection.
 */
internal class SpeechBandHighPassFilter(
    private val alpha: Float = BARGE_IN_HIGH_PASS_ALPHA,
) {
    private var prevInput: Double = 0.0
    private var prevOutput: Double = 0.0

    fun reset() {
        prevInput = 0.0
        prevOutput = 0.0
    }

    fun computeNormalizedRms(samples: ShortArray, count: Int): Float {
        val safeCount = count.coerceIn(0, samples.size)
        if (safeCount <= 0) return 0f
        var sumSq = 0.0
        var xPrev = prevInput
        var yPrev = prevOutput
        val a = alpha.toDouble()
        for (i in 0 until safeCount) {
            val x = samples[i].toDouble() / Short.MAX_VALUE.toDouble()
            val y = a * (yPrev + x - xPrev)
            xPrev = x
            yPrev = y
            sumSq += y * y
        }
        prevInput = xPrev
        prevOutput = yPrev
        val rms = sqrt(sumSq / safeCount.toDouble()).toFloat()
        return if (rms.isFinite()) rms.coerceIn(0f, 1f) else 0f
    }
}

/**
 * Pure, deterministic voice-activity detector for acoustic-echo-cancelled barge-in.
 * Suppresses TTS onset transients and road/cabin noise while triggering reliably on sustained speech.
 */
internal class HandsFreeBargeInDetector(
    private val config: BargeInConfig = BargeInConfig.HARDWARE_AEC,
) {
    private var armedAtMs: Long = -1L
    private var activeGraceMs: Long = config.onsetGraceMs
    private var noiseFloorRms: Float = config.initialNoiseFloorRms
    private var prevFrameMs: Long = -1L
    private var accumulatedSpeechMs: Long = 0L
    private var lastSpeechFrameMs: Long = -1L
    private var triggered: Boolean = false

    fun reset(nowMs: Long = 0L, initialGraceMs: Long? = null) {
        armedAtMs = nowMs
        activeGraceMs = maxOf(config.onsetGraceMs, initialGraceMs ?: 0L)
        noiseFloorRms = config.initialNoiseFloorRms
        prevFrameMs = -1L
        accumulatedSpeechMs = 0L
        lastSpeechFrameMs = -1L
        triggered = false
    }

    fun rearmOnsetGrace(nowMs: Long, graceMs: Long = config.onsetGraceMs) {
        val requestedDeadline = nowMs + graceMs.coerceAtLeast(0L)
        val existingDeadline = if (armedAtMs >= 0L) armedAtMs + activeGraceMs else nowMs
        val effectiveDeadline = maxOf(existingDeadline, requestedDeadline)
        armedAtMs = nowMs
        activeGraceMs = (effectiveDeadline - nowMs).coerceAtLeast(0L)
        accumulatedSpeechMs = 0L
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

        val frameStepMs = advanceFrameClock(nowMs)
        if (nowMs - armedAtMs < activeGraceMs) {
            updateNoiseFloor(clamped)
            return false
        }

        val threshold = maxOf(config.minAbsoluteRms, noiseFloorRms * config.snrMultiplier)
        if (clamped >= threshold) {
            return recordSpeechFrame(nowMs, frameStepMs)
        }

        updateNoiseFloor(clamped)
        if (lastSpeechFrameMs >= 0L && nowMs - lastSpeechFrameMs > config.maxDipToleranceMs) {
            accumulatedSpeechMs = 0L
            lastSpeechFrameMs = -1L
        }
        return false
    }

    private fun advanceFrameClock(nowMs: Long): Long {
        val step = when {
            prevFrameMs < 0L -> BARGE_IN_FRAME_MS.toLong()
            nowMs <= prevFrameMs -> 0L
            else -> (nowMs - prevFrameMs).coerceAtMost(BARGE_IN_MAX_FRAME_STEP_MS)
        }
        if (nowMs >= prevFrameMs) prevFrameMs = nowMs
        return step
    }

    private fun recordSpeechFrame(nowMs: Long, frameStepMs: Long): Boolean {
        if (lastSpeechFrameMs >= 0L && nowMs - lastSpeechFrameMs > config.maxDipToleranceMs) {
            accumulatedSpeechMs = 0L
        }
        val contributionMs = if (lastSpeechFrameMs < 0L || accumulatedSpeechMs == 0L) {
            BARGE_IN_FRAME_MS.toLong()
        } else {
            frameStepMs
        }
        accumulatedSpeechMs += contributionMs
        lastSpeechFrameMs = nowMs
        if (accumulatedSpeechMs >= config.sustainedSpeechMs) {
            triggered = true
            return true
        }
        return false
    }

    private fun updateNoiseFloor(rms: Float) {
        val alpha = if (rms >= noiseFloorRms) config.noiseFloorRiseAlpha else config.noiseFloorDecayAlpha
        val updated = noiseFloorRms + alpha * (rms - noiseFloorRms)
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

internal interface HandsFreeBargeInController {
    val isMonitoring: Boolean
    fun start(onBargeInDetected: () -> Unit)
    fun startWithOnsetGrace(initialGraceMs: Long?, onBargeInDetected: () -> Unit) = start(onBargeInDetected)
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
internal class HandsFreeBargeInMonitor(
    private val context: Context,
) : HandsFreeBargeInController {
    private val lock = Any()
    private val mainHandler = Handler(Looper.getMainLooper())
    private val active = AtomicBoolean(false)
    private val released = AtomicBoolean(false)
    private val sessionGen = AtomicLong(0L)
    private val pendingRearmDefault = AtomicBoolean(false)
    private val pendingRearmGraceMs = AtomicLong(REARM_NONE)
    private var workerThread: Thread? = null
    private var activeRecord: AudioRecord? = null

    override val isMonitoring: Boolean
        get() = active.get()

    override fun start(onBargeInDetected: () -> Unit) = startWithOnsetGrace(null, onBargeInDetected)

    override fun startWithOnsetGrace(initialGraceMs: Long?, onBargeInDetected: () -> Unit) {
        if (released.get() || active.get()) return
        if (!hasRecordAudioPermission()) return
        val priorThread = synchronized(lock) { workerThread }
        if (priorThread != null && priorThread.isAlive && priorThread !== Thread.currentThread()) {
            runCatching { priorThread.join(BARGE_IN_STOP_JOIN_MS) }
        }
        synchronized(lock) {
            if (released.get() || active.get()) return
            if (workerThread?.isAlive == true) return
            pendingRearmDefault.set(false)
            pendingRearmGraceMs.set(REARM_NONE)
            val gen = sessionGen.incrementAndGet()
            active.set(true)
            val safeInitialGrace = initialGraceMs?.coerceAtLeast(1L)
            val thread = Thread(
                { runCaptureLoop(gen, safeInitialGrace, onBargeInDetected) },
                "redstart-hands-free-bargein-$gen",
            ).apply {
                isDaemon = true
            }
            workerThread = thread
            thread.start()
        }
    }

    override fun rearmOnsetGrace(graceMs: Long?) {
        if (!active.get()) return
        if (graceMs == null) {
            pendingRearmDefault.set(true)
        } else {
            val safeGrace = graceMs.coerceAtLeast(1L)
            pendingRearmGraceMs.accumulateAndGet(safeGrace) { current, incoming ->
                if (current == REARM_NONE) incoming else maxOf(current, incoming)
            }
        }
    }

    override fun stop() {
        val threadToJoin: Thread?
        val recordToStop: AudioRecord?
        synchronized(lock) {
            sessionGen.incrementAndGet()
            active.set(false)
            pendingRearmDefault.set(false)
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
        detector: HandsFreeBargeInDetector,
        gen: Long,
        initialGraceMs: Long?,
    ): Boolean {
        if (!isSessionActive(gen)) return false
        record.startRecording()
        detector.reset(SystemClock.uptimeMillis(), initialGraceMs)
        val speechFilter = SpeechBandHighPassFilter()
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
            val useDefault = pendingRearmDefault.getAndSet(false)
            val explicitGrace = pendingRearmGraceMs.getAndSet(REARM_NONE)
            if (useDefault || explicitGrace != REARM_NONE) {
                val grace = when {
                    useDefault && explicitGrace != REARM_NONE -> maxOf(detector.defaultOnsetGraceMs(), explicitGrace)
                    explicitGrace != REARM_NONE -> explicitGrace
                    else -> detector.defaultOnsetGraceMs()
                }
                detector.rearmOnsetGrace(now, grace)
            }
            val rms = speechFilter.computeNormalizedRms(frame, read)
            if (detector.onRmsFrame(rms, now)) return true
        }
        return false
    }

    private fun runCaptureLoop(gen: Long, initialGraceMs: Long?, onBargeInDetected: () -> Unit) {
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
                    val detector = HandsFreeBargeInDetector(
                        if (aec != null) BargeInConfig.HARDWARE_AEC else BargeInConfig.SOFTWARE_FALLBACK,
                    )
                    triggered = streamFramesUntilBargeIn(record, detector, gen, initialGraceMs)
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
