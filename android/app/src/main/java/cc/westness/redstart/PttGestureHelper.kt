package cc.westness.redstart

import android.content.Intent
import android.os.SystemClock
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import java.util.Locale
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.AwaitPointerEventScope
import androidx.compose.ui.input.pointer.PointerEvent
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerId
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.changedToUp
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlin.math.abs

internal const val PTT_HOLD_THRESHOLD_MS = 320L
internal const val PTT_SWIPE_DISAMBIGUATION_MS = 140L
internal const val PTT_SWIPE_STALL_TIMEOUT_MS = 350L
internal const val PTT_SWIPE_UP_SLOP_DP = 14f
internal const val PTT_SWIPE_UP_THRESHOLD_DP = 56f
internal const val MAX_CONSECUTIVE_EMPTY_RESTARTS = 12
internal const val ALWAYS_LISTEN_HEALTHY_DURATION_MS = 1_500L
internal const val MAX_CONSECUTIVE_RAPID_FAILURES = 5
internal const val HANDS_FREE_SPEECH_MINIMUM_LENGTH_MS = 20_000L
internal const val HANDS_FREE_SPEECH_POSSIBLY_COMPLETE_SILENCE_MS = 2_500L
internal const val HANDS_FREE_SPEECH_COMPLETE_SILENCE_MS = 3_200L
internal const val HANDS_FREE_UTTERANCE_PAUSE_GRACE_MS = 2_800L
internal const val HANDS_FREE_UTTERANCE_MIN_POST_SEGMENT_GRACE_MS = 800L
internal const val HANDS_FREE_UTTERANCE_DEFAULT_POST_SEGMENT_GRACE_MS = 2_000L
internal const val HANDS_FREE_UTTERANCE_SPEECH_BEGIN_EXTEND_MS = 1_400L
internal const val HANDS_FREE_MID_UTTERANCE_RESTART_DELAY_MS = 80L

internal fun buildSpeechRecognitionIntent(
    keepListeningOnSilence: Boolean,
    hasUtterancePauseGrace: Boolean,
): Intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
    putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
    putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
    putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)
    putExtra(RecognizerIntent.EXTRA_LANGUAGE, Locale.getDefault().toLanguageTag())
    if (keepListeningOnSilence) {
        val minLengthMs = if (hasUtterancePauseGrace) HANDS_FREE_SPEECH_MINIMUM_LENGTH_MS else 15_000L
        val completeSilenceMs = if (hasUtterancePauseGrace) HANDS_FREE_SPEECH_COMPLETE_SILENCE_MS else 2_200L
        putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_MINIMUM_LENGTH_MILLIS, minLengthMs)
        putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_COMPLETE_SILENCE_LENGTH_MILLIS, completeSilenceMs)
        if (hasUtterancePauseGrace) {
            putExtra(
                RecognizerIntent.EXTRA_SPEECH_INPUT_POSSIBLY_COMPLETE_SILENCE_LENGTH_MILLIS,
                HANDS_FREE_SPEECH_POSSIBLY_COMPLETE_SILENCE_MS,
            )
        }
    }
}

internal enum class PttReleaseAction {
    STOP_AND_SEND,
    LATCH_LISTENING,
    CANCEL,
}

private const val HANDS_FREE_SWIPE_CONE_RATIO = 1.15f

internal fun isInHandsFreeSwipeUpCone(
    upwardPx: Float,
    horizontalDeltaPx: Float,
): Boolean = upwardPx > 0f && upwardPx > abs(horizontalDeltaPx) * HANDS_FREE_SWIPE_CONE_RATIO

internal fun isHandsFreeModeSwipeUp(
    upwardPx: Float,
    horizontalDeltaPx: Float,
    thresholdPx: Float,
): Boolean = thresholdPx > 0f &&
    upwardPx >= thresholdPx &&
    isInHandsFreeSwipeUpCone(upwardPx, horizontalDeltaPx)

internal fun handsFreeModeSwipeProgress(
    upwardPx: Float,
    horizontalDeltaPx: Float,
    slopPx: Float,
    thresholdPx: Float,
): Float {
    if (thresholdPx <= slopPx || upwardPx <= slopPx) return 0f
    if (!isInHandsFreeSwipeUpCone(upwardPx, horizontalDeltaPx)) return 0f
    return ((upwardPx - slopPx) / (thresholdPx - slopPx)).coerceIn(0f, 1f)
}

internal fun resolvePttRelease(
    wasAlreadyListening: Boolean,
    completed: Boolean,
    heldDurationMs: Long,
): PttReleaseAction = when {
    wasAlreadyListening -> PttReleaseAction.STOP_AND_SEND
    !completed -> PttReleaseAction.CANCEL
    heldDurationMs >= PTT_HOLD_THRESHOLD_MS -> PttReleaseAction.STOP_AND_SEND
    else -> PttReleaseAction.LATCH_LISTENING
}

internal fun voiceBannerLabel(isRecordingAudioClip: Boolean, isPttLatched: Boolean): String = when {
    isRecordingAudioClip && isPttLatched -> "Recording audio… tap to send"
    isRecordingAudioClip -> "Recording audio… release to send"
    isPttLatched -> "Listening… tap to send"
    else -> "Listening… release to send"
}

/**
 * Pure transcript accumulator supporting continuous multi-pause speech capture while PTT is held
 * or tap-latched, while preserving single-utterance auto-stop for hands-free mode.
 */
internal class ContinuousSpeechAccumulator {
    var continuousUntilStopped: Boolean = false
        private set
    var keepListeningOnSilence: Boolean = false
        private set
    var stopRequested: Boolean = false
        private set
    private var utterancePauseGraceMs: Long = 0L
    private var accumulated: String = ""
    private var lastPartial: String = ""
    private var consecutiveEmptyRestarts: Int = 0
    private var consecutiveRapidFailures: Int = 0
    private var lastSpeechActivityAtMs: Long = -1L
    private var commitPending: Boolean = false
    private var speechBeginDeferredForCommit: Boolean = false

    fun reset(
        continuous: Boolean,
        keepListeningOnSilence: Boolean = false,
        utterancePauseGraceMs: Long = 0L,
    ) {
        continuousUntilStopped = continuous
        this.keepListeningOnSilence = keepListeningOnSilence
        this.utterancePauseGraceMs = if (keepListeningOnSilence && !continuous) {
            utterancePauseGraceMs.coerceAtLeast(0L)
        } else {
            0L
        }
        stopRequested = false
        accumulated = ""
        lastPartial = ""
        consecutiveEmptyRestarts = 0
        consecutiveRapidFailures = 0
        lastSpeechActivityAtMs = -1L
        commitPending = false
        speechBeginDeferredForCommit = false
    }

    fun requestStop() {
        stopRequested = true
    }

    fun hasUtterancePauseGrace(): Boolean = utterancePauseGraceMs > 0L

    fun isAwaitingPauseGraceCommit(): Boolean = commitPending && accumulated.isNotEmpty() && lastPartial.isEmpty()

    fun silenceRestartDelayMs(): Long {
        if (!keepListeningOnSilence || continuousUntilStopped) return 120L
        if (accumulated.isNotEmpty() && consecutiveRapidFailures == 0) return HANDS_FREE_MID_UTTERANCE_RESTART_DELAY_MS
        return when (consecutiveRapidFailures) {
            0 -> 350L
            1 -> 700L
            2 -> 1_500L
            else -> 3_000L
        }
    }

    fun updatePartial(partial: String, nowMs: Long = -1L): String {
        val clean = partial.trim()
        if (clean.isNotEmpty()) {
            val changed = clean != lastPartial
            lastPartial = clean
            consecutiveEmptyRestarts = 0
            consecutiveRapidFailures = 0
            commitPending = false
            speechBeginDeferredForCommit = false
            if (changed && nowMs >= 0L) lastSpeechActivityAtMs = nowMs
        }
        return combinedText()
    }

    fun shouldExtendCommitOnSpeechBegin(): Boolean {
        if (!commitPending || speechBeginDeferredForCommit || stopRequested) return false
        speechBeginDeferredForCommit = true
        return true
    }

    fun computeCommitDelayMs(nowMs: Long): Long {
        if (utterancePauseGraceMs <= 0L) return 0L
        if (lastSpeechActivityAtMs < 0L || nowMs < lastSpeechActivityAtMs) {
            return minOf(utterancePauseGraceMs, HANDS_FREE_UTTERANCE_DEFAULT_POST_SEGMENT_GRACE_MS)
        }
        val alreadySilentMs = (nowMs - lastSpeechActivityAtMs).coerceAtLeast(0L)
        val remainingMs = utterancePauseGraceMs - alreadySilentMs
        val minGrace = minOf(utterancePauseGraceMs, HANDS_FREE_UTTERANCE_MIN_POST_SEGMENT_GRACE_MS)
        return remainingMs.coerceIn(minGrace, utterancePauseGraceMs)
    }

    fun combinedText(): String = listOf(accumulated, lastPartial)
        .map(String::trim)
        .filter(String::isNotEmpty)
        .joinToString(" ")

    /**
     * Records a completed recognizer segment. Returns `null` when listening should silently
     * continue (accumulating across pauses in PTT mode, waiting for speech in always-listening
     * Hands-Free Mode, or holding a post-segment pause grace window to stitch natural pauses),
     * or the final combined transcript when listening should finish and submit.
     */
    fun onSegmentResult(segment: String, rapidFailure: Boolean = false): String? {
        val clean = segment.trim().ifEmpty { lastPartial.trim() }
        if (clean.isNotEmpty()) {
            accumulated = listOf(accumulated, clean).filter(String::isNotEmpty).joinToString(" ")
            consecutiveEmptyRestarts = 0
            consecutiveRapidFailures = 0
        } else {
            consecutiveEmptyRestarts += 1
        }
        lastPartial = ""
        val keepGoingContinuous = continuousUntilStopped && !stopRequested &&
            consecutiveEmptyRestarts <= MAX_CONSECUTIVE_EMPTY_RESTARTS
        val keepGoingAlwaysListenEmpty = keepListeningOnSilence && !continuousUntilStopped &&
            !stopRequested && accumulated.isEmpty() &&
            recordAlwaysListenOutcome(rapidFailure)
        val keepGoingPauseGrace = shouldKeepGoingForPauseGrace(segmentHadSpeech = clean.isNotEmpty(), rapidFailure = rapidFailure)
        return if (keepGoingContinuous || keepGoingAlwaysListenEmpty || keepGoingPauseGrace) null else accumulated
    }

    private fun shouldKeepGoingForPauseGrace(segmentHadSpeech: Boolean, rapidFailure: Boolean): Boolean {
        if (!keepListeningOnSilence || continuousUntilStopped || stopRequested || utterancePauseGraceMs <= 0L) {
            return false
        }
        if (accumulated.isEmpty()) return false
        if (segmentHadSpeech) {
            commitPending = true
            speechBeginDeferredForCommit = false
            return true
        }
        // Empty segment while awaiting commit: tolerate rapid recognizer glitches until the commit timer fires,
        // but finish cleanly after a full healthy silence timeout with no new speech.
        return commitPending && rapidFailure && recordAlwaysListenOutcome(rapidFailure = true)
    }

    /**
     * Records a silence/no-match timeout and returns `true` if listening should restart.
     * PTT continuous mode caps restarts at [MAX_CONSECUTIVE_EMPTY_RESTARTS]; Hands-Free Mode
     * always-listening stays active indefinitely across healthy silence timeouts while yielding
     * immediately on non-empty partial transcripts and tripping a circuit breaker after
     * [MAX_CONSECUTIVE_RAPID_FAILURES] consecutive rapid failures.
     */
    fun recordSilenceAndShouldRestart(rapidFailure: Boolean = false): Boolean {
        if (stopRequested) return false
        if (keepListeningOnSilence && !continuousUntilStopped) {
            if (lastPartial.isNotEmpty()) return false
            if (accumulated.isNotEmpty()) {
                return commitPending && rapidFailure && recordAlwaysListenOutcome(rapidFailure = true)
            }
            return recordAlwaysListenOutcome(rapidFailure)
        }
        if (!continuousUntilStopped) return false
        consecutiveEmptyRestarts += 1
        return consecutiveEmptyRestarts <= MAX_CONSECUTIVE_EMPTY_RESTARTS
    }

    private fun recordAlwaysListenOutcome(rapidFailure: Boolean): Boolean {
        if (rapidFailure) {
            consecutiveRapidFailures += 1
            return consecutiveRapidFailures < MAX_CONSECUTIVE_RAPID_FAILURES
        }
        consecutiveRapidFailures = 0
        return true
    }

    fun clear() {
        continuousUntilStopped = false
        keepListeningOnSilence = false
        utterancePauseGraceMs = 0L
        stopRequested = false
        accumulated = ""
        lastPartial = ""
        consecutiveEmptyRestarts = 0
        consecutiveRapidFailures = 0
        lastSpeechActivityAtMs = -1L
        commitPending = false
        speechBeginDeferredForCommit = false
    }
}

internal fun mapSpeechRecognitionError(error: Int): String? = when (error) {
    SpeechRecognizer.ERROR_NO_MATCH,
    SpeechRecognizer.ERROR_SPEECH_TIMEOUT,
    SpeechRecognizer.ERROR_CLIENT,
    -> null
    SpeechRecognizer.ERROR_AUDIO -> "Audio recording error"
    SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS -> "Microphone permission required"
    SpeechRecognizer.ERROR_NETWORK,
    SpeechRecognizer.ERROR_NETWORK_TIMEOUT,
    -> "Speech recognition network error"
    SpeechRecognizer.ERROR_RECOGNIZER_BUSY -> "Speech recognizer busy"
    else -> "Voice input error ($error)"
}

/**
 * Captures the originating session, connection epoch, and session-selection generation when
 * Push-to-Talk starts so asynchronous speech or audio callbacks drop stale cross-session results.
 */
internal data class PttSessionContext(
    val sessionId: String?,
    val connectionEpoch: Long,
    val sessionGeneration: Long,
    val draftPrefix: String = "",
    val onSent: (() -> Unit)? = null,
) {
    fun matches(currentSessionId: String?, currentEpoch: Long, currentGeneration: Long): Boolean =
        sessionId != null &&
            currentSessionId == sessionId &&
            currentEpoch == connectionEpoch &&
            currentGeneration == sessionGeneration

    fun combineTranscript(spoken: String): String =
        if (draftPrefix.isBlank()) spoken else "${draftPrefix.trim()} $spoken"
}

internal data class PttGestureCallbacks(
    val isListening: () -> Boolean,
    val onPress: () -> Boolean,
    val onRelease: (Boolean) -> Unit,
    val onLatch: () -> Unit,
    val onHandsFreeSwipeProgress: (Float) -> Unit,
    val onEnterHandsFreeMode: () -> Unit,
)

private enum class GesturePhaseOutcome {
    RELEASED_EARLY,
    SWIPED_UP,
    HELD_TO_START_PTT,
    CANCELLED,
}

internal fun Modifier.pttGestureInput(
    canSend: Boolean,
    sessionKey: String?,
    callbacks: PttGestureCallbacks,
): Modifier = pointerInput(canSend, sessionKey) {
    val slopPx = PTT_SWIPE_UP_SLOP_DP.dp.toPx()
    val thresholdPx = PTT_SWIPE_UP_THRESHOLD_DP.dp.toPx()
    awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = true)
        if (!canSend) return@awaitEachGesture
        try {
            handlePttGesture(down.id, down.position, slopPx, thresholdPx, callbacks)
        } finally {
            callbacks.onHandsFreeSwipeProgress(0f)
        }
    }
}

private suspend fun AwaitPointerEventScope.handlePttGesture(
    pointerId: PointerId,
    downPos: Offset,
    slopPx: Float,
    thresholdPx: Float,
    callbacks: PttGestureCallbacks,
) {
    if (callbacks.isListening()) {
        val outcome = awaitHoldReleaseOrSwipeUp(pointerId, downPos, slopPx, thresholdPx, callbacks.onHandsFreeSwipeProgress)
        if (outcome == GesturePhaseOutcome.SWIPED_UP) {
            callbacks.onRelease(false)
            callbacks.onEnterHandsFreeMode()
        } else if (outcome == GesturePhaseOutcome.RELEASED_EARLY) {
            callbacks.onRelease(true)
        }
        return
    }
    val downAt = SystemClock.uptimeMillis()
    val preOutcome = awaitInitialDisambiguation(pointerId, downPos, slopPx, thresholdPx, callbacks.onHandsFreeSwipeProgress)
    when (preOutcome) {
        GesturePhaseOutcome.SWIPED_UP -> {
            callbacks.onEnterHandsFreeMode()
            return
        }
        GesturePhaseOutcome.RELEASED_EARLY -> {
            if (callbacks.onPress()) callbacks.onLatch()
            return
        }
        GesturePhaseOutcome.CANCELLED -> return
        GesturePhaseOutcome.HELD_TO_START_PTT -> Unit
    }
    val started = callbacks.onPress()
    val holdOutcome = try {
        awaitHoldReleaseOrSwipeUp(pointerId, downPos, slopPx, thresholdPx, callbacks.onHandsFreeSwipeProgress)
    } catch (ce: CancellationException) {
        if (started) callbacks.onRelease(false)
        throw ce
    }
    if (!started) return
    if (holdOutcome == GesturePhaseOutcome.SWIPED_UP) {
        callbacks.onRelease(false)
        callbacks.onEnterHandsFreeMode()
        return
    }
    val heldMs = SystemClock.uptimeMillis() - downAt
    when (resolvePttRelease(false, holdOutcome == GesturePhaseOutcome.RELEASED_EARLY, heldMs)) {
        PttReleaseAction.STOP_AND_SEND -> callbacks.onRelease(true)
        PttReleaseAction.LATCH_LISTENING -> callbacks.onLatch()
        PttReleaseAction.CANCEL -> callbacks.onRelease(false)
    }
}

private fun PointerEvent.activeChangeOrNull(pointerId: PointerId): PointerInputChange? =
    changes.firstOrNull { it.id == pointerId }?.takeUnless { it.isConsumed }

private suspend fun AwaitPointerEventScope.wasConsumedInFinalPass(pointerId: PointerId): Boolean {
    val finalEvent = awaitPointerEvent(PointerEventPass.Final)
    return finalEvent.changes.any { it.id == pointerId && it.isConsumed }
}

private suspend fun AwaitPointerEventScope.awaitInitialDisambiguation(
    pointerId: PointerId,
    downPos: Offset,
    slopPx: Float,
    thresholdPx: Float,
    onHandsFreeSwipeProgress: (Float) -> Unit,
): GesturePhaseOutcome {
    var draggingUp = false
    val deadline = SystemClock.uptimeMillis() + PTT_SWIPE_DISAMBIGUATION_MS
    while (true) {
        val waitMs = if (draggingUp) {
            PTT_SWIPE_STALL_TIMEOUT_MS
        } else {
            val remaining = deadline - SystemClock.uptimeMillis()
            if (remaining <= 0L) return GesturePhaseOutcome.HELD_TO_START_PTT
            remaining
        }
        val event = withTimeoutOrNull(waitMs) { awaitPointerEvent(PointerEventPass.Main) }
            ?: run {
                onHandsFreeSwipeProgress(0f)
                return GesturePhaseOutcome.HELD_TO_START_PTT
            }
        val change = event.activeChangeOrNull(pointerId) ?: return GesturePhaseOutcome.CANCELLED
        val upwardPx = downPos.y - change.position.y
        val dx = change.position.x - downPos.x
        val progress = handsFreeModeSwipeProgress(upwardPx, dx, slopPx, thresholdPx)
        onHandsFreeSwipeProgress(progress)
        if (isHandsFreeModeSwipeUp(upwardPx, dx, thresholdPx)) {
            change.consume()
            return GesturePhaseOutcome.SWIPED_UP
        }
        draggingUp = progress > 0f
        if (change.changedToUp()) {
            change.consume()
            return if (draggingUp) GesturePhaseOutcome.CANCELLED else GesturePhaseOutcome.RELEASED_EARLY
        }
        if (!change.pressed) return GesturePhaseOutcome.CANCELLED
        if (draggingUp || isInHandsFreeSwipeUpCone(upwardPx, dx)) {
            change.consume()
        } else if (wasConsumedInFinalPass(pointerId)) {
            return GesturePhaseOutcome.CANCELLED
        }
    }
}

private suspend fun AwaitPointerEventScope.awaitHoldReleaseOrSwipeUp(
    pointerId: PointerId,
    downPos: Offset,
    slopPx: Float,
    thresholdPx: Float,
    onHandsFreeSwipeProgress: (Float) -> Unit,
): GesturePhaseOutcome {
    while (true) {
        val event = awaitPointerEvent(PointerEventPass.Main)
        val change = event.activeChangeOrNull(pointerId) ?: return GesturePhaseOutcome.CANCELLED
        val upwardPx = downPos.y - change.position.y
        val dx = change.position.x - downPos.x
        onHandsFreeSwipeProgress(handsFreeModeSwipeProgress(upwardPx, dx, slopPx, thresholdPx))
        if (isHandsFreeModeSwipeUp(upwardPx, dx, thresholdPx)) {
            change.consume()
            return GesturePhaseOutcome.SWIPED_UP
        }
        if (change.changedToUp()) {
            change.consume()
            return GesturePhaseOutcome.RELEASED_EARLY
        }
        if (!change.pressed) return GesturePhaseOutcome.CANCELLED
        change.consume()
    }
}
