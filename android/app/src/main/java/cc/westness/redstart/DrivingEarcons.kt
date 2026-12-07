package cc.westness.redstart

import android.content.Context
import android.media.AudioAttributes
import android.media.SoundPool
import android.os.SystemClock
import androidx.annotation.RawRes
import java.util.EnumMap
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

private const val EARCON_MIN_REPEAT_MS = 140L
internal const val SENT_TO_THINKING_GAP_MS = 220L
internal const val SENT_TO_THINKING_WINDOW_MS = 300L
private const val OPTIMISTIC_THINKING_HOLD_MS = 350L
internal const val THINKING_PULSE_INTERVAL_MS = 6_000L

internal enum class DrivingEarcon {
    LISTENING,
    SENT,
    THINKING,
    THINKING_PULSE,
    PAUSED,
    OFFLINE,
    INTERRUPTED,
    NEEDS_INPUT,
    CONFIRMED,
    SCREEN_ONLY,
}

internal data class DrivingEarconSpec(
    @RawRes val rawResId: Int,
    val volume: Float,
    val bargeInGraceMs: Long,
)

/**
 * Maps Driving Mode cues to bundled Google Material Design Sound Resources (CC-BY 4.0, © Google)
 * with per-cue playback gain and acoustic barge-in onset-grace durations covering Bluetooth tails.
 */
internal object DrivingEarconCatalog {
    fun specFor(earcon: DrivingEarcon): DrivingEarconSpec = when (earcon) {
        DrivingEarcon.LISTENING -> DrivingEarconSpec(R.raw.driving_listening, volume = 0.88f, bargeInGraceMs = 850L)
        DrivingEarcon.SENT -> DrivingEarconSpec(R.raw.driving_sent, volume = 0.75f, bargeInGraceMs = 550L)
        DrivingEarcon.THINKING -> DrivingEarconSpec(R.raw.driving_thinking, volume = 0.85f, bargeInGraceMs = 1_050L)
        DrivingEarcon.THINKING_PULSE -> DrivingEarconSpec(R.raw.driving_thinking_pulse, volume = 0.42f, bargeInGraceMs = 700L)
        DrivingEarcon.PAUSED -> DrivingEarconSpec(R.raw.driving_paused, volume = 0.85f, bargeInGraceMs = 950L)
        DrivingEarcon.OFFLINE -> DrivingEarconSpec(R.raw.driving_offline, volume = 0.88f, bargeInGraceMs = 1_150L)
        DrivingEarcon.INTERRUPTED -> DrivingEarconSpec(R.raw.driving_interrupted, volume = 0.85f, bargeInGraceMs = 650L)
        DrivingEarcon.NEEDS_INPUT -> DrivingEarconSpec(R.raw.driving_needs_input, volume = 0.90f, bargeInGraceMs = 1_050L)
        DrivingEarcon.CONFIRMED -> DrivingEarconSpec(R.raw.driving_confirmed, volume = 0.85f, bargeInGraceMs = 1_350L)
        DrivingEarcon.SCREEN_ONLY -> DrivingEarconSpec(R.raw.driving_screen_only, volume = 0.85f, bargeInGraceMs = 850L)
    }

    fun bargeInGraceMsFor(earcon: DrivingEarcon): Long = specFor(earcon).bargeInGraceMs
}

internal fun drivingPhaseTransitionEarcon(
    previous: DrivingPhase?,
    current: DrivingPhase,
): DrivingEarcon? {
    if (previous == current) return null
    return when (current) {
        DrivingPhase.THINKING -> DrivingEarcon.THINKING
        DrivingPhase.PAUSED -> DrivingEarcon.PAUSED
        DrivingPhase.DISCONNECTED -> if (previous != null) DrivingEarcon.OFFLINE else null
        else -> null
    }
}

/**
 * Pure transition tracker for Driving Mode status earcons.
 * Debounces the brief optimistic gap between `onTurnStarted()` and `isGenerating = true`
 * so `THINKING` plays cleanly once per turn without double-triggering.
 */
internal class DrivingPhaseEarconTracker {
    private var lastPhase: DrivingPhase? = null
    private var optimisticThinkingAtMs: Long = -1L

    fun reset() {
        lastPhase = null
        optimisticThinkingAtMs = -1L
    }

    fun onTurnStarted(nowMs: Long): DrivingEarcon? {
        val prev = lastPhase
        lastPhase = DrivingPhase.THINKING
        optimisticThinkingAtMs = nowMs
        return if (prev == DrivingPhase.THINKING) null else DrivingEarcon.THINKING
    }

    fun onStateSynced(
        state: RedstartUiState,
        isAppInForeground: Boolean,
        nowMs: Long,
    ): Pair<DrivingPhase?, DrivingEarcon?> {
        if (!state.isDrivingMode || !isAppInForeground) {
            reset()
            return null to null
        }
        val phase = resolveDrivingPhase(state)
        if (phase == DrivingPhase.READY &&
            lastPhase == DrivingPhase.THINKING &&
            optimisticThinkingAtMs >= 0L &&
            (nowMs - optimisticThinkingAtMs) < OPTIMISTIC_THINKING_HOLD_MS
        ) {
            return DrivingPhase.THINKING to null
        }
        if (phase != DrivingPhase.THINKING) {
            optimisticThinkingAtMs = -1L
        }
        val earcon = drivingPhaseTransitionEarcon(lastPhase, phase)
        lastPhase = phase
        return phase to earcon
    }
}

/**
 * Tracks the monotonic acoustic onset-grace deadline for recently played Driving Mode earcons,
 * including the `SENT -> THINKING` chaining gap so fresh `bargeIn.start()` calls inherit any
 * still-active earcon grace window.
 */
internal class DrivingEarconGraceTracker {
    private var graceUntilMs: Long = 0L
    private var lastSentAtMs: Long = -1L

    fun reset() {
        graceUntilMs = 0L
        lastSentAtMs = -1L
    }

    fun recordScheduled(earcon: DrivingEarcon, nowMs: Long): Long {
        val extraDelayMs = if (
            earcon == DrivingEarcon.THINKING &&
            lastSentAtMs >= 0L &&
            (nowMs - lastSentAtMs) < SENT_TO_THINKING_WINDOW_MS
        ) {
            SENT_TO_THINKING_GAP_MS
        } else {
            0L
        }
        if (earcon == DrivingEarcon.SENT) lastSentAtMs = nowMs
        val graceMs = DrivingEarconCatalog.bargeInGraceMsFor(earcon) + extraDelayMs
        graceUntilMs = maxOf(graceUntilMs, nowMs + graceMs)
        return graceMs
    }

    fun recordPlaybackStarting(earcon: DrivingEarcon, nowMs: Long): Long {
        val graceMs = DrivingEarconCatalog.bargeInGraceMsFor(earcon)
        graceUntilMs = maxOf(graceUntilMs, nowMs + graceMs)
        return graceMs
    }

    fun remainingGraceMs(nowMs: Long): Long? =
        (graceUntilMs - nowMs).takeIf { it > 0L }
}

internal interface DrivingEarconSink {
    fun play(earcon: DrivingEarcon)
    fun setThinkingPulseActive(active: Boolean, onBeforePulse: (() -> Unit)? = null) {}
    fun setOnBeforePlay(listener: ((DrivingEarcon) -> Unit)?) {}
    fun release()
}

private data class PendingEarconPlayback(
    val earcon: DrivingEarcon,
    val soundId: Int,
    val volume: Float,
    val gen: Long,
    val requiredPulseGen: Long? = null,
)

/**
 * Low-latency [SoundPool] player for bundled Material Design Driving Mode chimes.
 * Routes over [AudioAttributes.USAGE_MEDIA] so chimes match car Bluetooth/TTS volume,
 * preloads all raw Ogg cues on demand, and schedules a soft periodic Thinking pulse.
 */
internal class DrivingEarconPlayer(
    context: Context,
    private val thinkingPulseIntervalMs: Long = THINKING_PULSE_INTERVAL_MS,
) : DrivingEarconSink {
    private val appContext = context.applicationContext
    private val released = AtomicBoolean(false)
    private val playGen = AtomicLong(0L)
    private val lock = Any()
    private var soundPool: SoundPool? = null
    private val soundIds = EnumMap<DrivingEarcon, Int>(DrivingEarcon::class.java)
    private val loadedIds = HashSet<Int>()
    private var pendingOnLoad: PendingEarconPlayback? = null
    private var delayedPlayFuture: ScheduledFuture<*>? = null
    private var activeStreamId: Int = 0
    private var lastEarcon: DrivingEarcon? = null
    private var lastPlayAtMs: Long = 0L
    private var thinkingPulseFuture: ScheduledFuture<*>? = null
    private var thinkingPulseActive: Boolean = false
    private var thinkingPulseGen: Long = 0L
    @Volatile private var onBeforePlayListener: ((DrivingEarcon) -> Unit)? = null

    private val executor: ScheduledExecutorService = Executors.newSingleThreadScheduledExecutor { runnable ->
        Thread(runnable, "redstart-driving-earcon").apply { isDaemon = true }
    }

    override fun setOnBeforePlay(listener: ((DrivingEarcon) -> Unit)?) {
        onBeforePlayListener = listener
    }

    override fun play(earcon: DrivingEarcon) {
        if (released.get()) return
        val now = SystemClock.uptimeMillis()
        val delayMs: Long
        val gen: Long
        synchronized(lock) {
            if (released.get()) return
            if (lastEarcon == earcon && now - lastPlayAtMs < EARCON_MIN_REPEAT_MS) return
            val followSent = lastEarcon == DrivingEarcon.SENT &&
                earcon == DrivingEarcon.THINKING &&
                (now - lastPlayAtMs) < SENT_TO_THINKING_WINDOW_MS
            lastEarcon = earcon
            lastPlayAtMs = now
            delayedPlayFuture?.cancel(false)
            delayedPlayFuture = null
            pendingOnLoad = null
            if (followSent) {
                delayMs = SENT_TO_THINKING_GAP_MS
                gen = playGen.get()
            } else {
                delayMs = 0L
                gen = playGen.incrementAndGet()
                stopActiveStreamLocked()
            }
        }
        runCatching {
            if (delayMs > 0L) {
                val future = executor.schedule({ playNow(earcon, gen) }, delayMs, TimeUnit.MILLISECONDS)
                synchronized(lock) {
                    if (released.get() || playGen.get() != gen) future.cancel(false) else delayedPlayFuture = future
                }
            } else {
                executor.execute { playNow(earcon, gen) }
            }
        }
    }

    override fun setThinkingPulseActive(active: Boolean, onBeforePulse: (() -> Unit)?) {
        synchronized(lock) {
            if (released.get() || thinkingPulseActive == active) return
            thinkingPulseActive = active
            val myPulseGen = ++thinkingPulseGen
            thinkingPulseFuture?.cancel(false)
            thinkingPulseFuture = null
            if (!active) return
            thinkingPulseFuture = runCatching {
                executor.scheduleWithFixedDelay(
                    { runThinkingPulseTick(myPulseGen, onBeforePulse) },
                    thinkingPulseIntervalMs,
                    thinkingPulseIntervalMs,
                    TimeUnit.MILLISECONDS,
                )
            }.getOrNull()
            if (thinkingPulseFuture == null) thinkingPulseActive = false
        }
    }

    private fun runThinkingPulseTick(myPulseGen: Long, onBeforePulse: (() -> Unit)?) {
        val expectedPlayGen = synchronized(lock) {
            if (released.get() || !thinkingPulseActive || thinkingPulseGen != myPulseGen) return
            playGen.get()
        }
        runCatching { onBeforePulse?.invoke() }
        playNow(
            earcon = DrivingEarcon.THINKING_PULSE,
            gen = expectedPlayGen,
            stopPrevious = false,
            requiredPulseGen = myPulseGen,
        )
    }

    override fun release() {
        if (!released.compareAndSet(false, true)) return
        playGen.incrementAndGet()
        onBeforePlayListener = null
        val poolToRelease: SoundPool?
        synchronized(lock) {
            thinkingPulseActive = false
            thinkingPulseGen += 1
            thinkingPulseFuture?.cancel(false)
            thinkingPulseFuture = null
            delayedPlayFuture?.cancel(false)
            delayedPlayFuture = null
            pendingOnLoad = null
            stopActiveStreamLocked()
            soundIds.clear()
            loadedIds.clear()
            poolToRelease = soundPool
            soundPool = null
        }
        runCatching { poolToRelease?.release() }
        runCatching { executor.shutdownNow() }
    }

    internal fun pendingEarconForTest(): DrivingEarcon? = synchronized(lock) { pendingOnLoad?.earcon }

    internal fun isThinkingPulseActiveForTest(): Boolean = synchronized(lock) { thinkingPulseActive }

    private fun isPlaybackCurrentLocked(gen: Long, requiredPulseGen: Long?): Boolean =
        !released.get() &&
            playGen.get() == gen &&
            (requiredPulseGen == null || (thinkingPulseActive && thinkingPulseGen == requiredPulseGen))

    private fun isPlaybackStillCurrent(gen: Long, requiredPulseGen: Long?): Boolean =
        synchronized(lock) { isPlaybackCurrentLocked(gen, requiredPulseGen) }

    private fun ensurePoolLocked(): SoundPool? {
        soundPool?.let { return it }
        if (released.get()) return null
        val pool = runCatching {
            SoundPool.Builder()
                .setMaxStreams(2)
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                        .build(),
                )
                .build()
        }.getOrNull() ?: return null
        pool.setOnLoadCompleteListener { completedPool, sampleId, status ->
            handleSoundLoaded(completedPool, sampleId, status)
        }
        soundPool = pool
        for (earcon in DrivingEarcon.entries) {
            val id = runCatching { pool.load(appContext, DrivingEarconCatalog.specFor(earcon).rawResId, 1) }
                .getOrDefault(0)
            if (id > 0) soundIds[earcon] = id
        }
        return pool
    }

    private fun handleSoundLoaded(completedPool: SoundPool, sampleId: Int, status: Int) {
        if (status != 0 || released.get()) return
        val pending = synchronized(lock) {
            if (released.get() || soundPool !== completedPool) return
            loadedIds.add(sampleId)
            val candidate = pendingOnLoad
            if (candidate != null &&
                candidate.soundId == sampleId &&
                isPlaybackCurrentLocked(candidate.gen, candidate.requiredPulseGen)
            ) {
                pendingOnLoad = null
                candidate
            } else {
                null
            }
        } ?: return
        playLoadedStream(
            pool = completedPool,
            earcon = pending.earcon,
            soundId = pending.soundId,
            volume = pending.volume,
            gen = pending.gen,
            requiredPulseGen = pending.requiredPulseGen,
        )
    }

    private fun playNow(
        earcon: DrivingEarcon,
        gen: Long,
        stopPrevious: Boolean = true,
        requiredPulseGen: Long? = null,
    ) {
        if (released.get() || playGen.get() != gen) return
        val spec = DrivingEarconCatalog.specFor(earcon)
        val pool: SoundPool
        val soundId: Int
        synchronized(lock) {
            if (!isPlaybackCurrentLocked(gen, requiredPulseGen)) return
            pool = ensurePoolLocked() ?: return
            soundId = soundIds[earcon] ?: return
            if (stopPrevious) stopActiveStreamLocked()
            if (soundId !in loadedIds) {
                pendingOnLoad = PendingEarconPlayback(earcon, soundId, spec.volume, gen, requiredPulseGen)
                return
            }
        }
        playLoadedStream(pool, earcon, soundId, spec.volume, gen, requiredPulseGen)
    }

    private fun playLoadedStream(
        pool: SoundPool,
        earcon: DrivingEarcon,
        soundId: Int,
        volume: Float,
        gen: Long,
        requiredPulseGen: Long?,
    ) {
        if (!isPlaybackStillCurrent(gen, requiredPulseGen)) return
        if (requiredPulseGen == null) {
            runCatching { onBeforePlayListener?.invoke(earcon) }
            if (!isPlaybackStillCurrent(gen, requiredPulseGen)) return
        }
        val streamId = runCatching { pool.play(soundId, volume, volume, 1, 0, 1.0f) }.getOrDefault(0)
        if (streamId == 0) return
        synchronized(lock) {
            if (!isPlaybackCurrentLocked(gen, requiredPulseGen)) {
                runCatching { pool.stop(streamId) }
            } else {
                activeStreamId = streamId
            }
        }
    }

    private fun stopActiveStreamLocked() {
        val stream = activeStreamId
        activeStreamId = 0
        if (stream != 0) {
            runCatching { soundPool?.stop(stream) }
        }
    }
}
