package cc.westness.redstart

import android.os.SystemClock
import android.speech.SpeechRecognizer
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

internal enum class PttReleaseAction {
    STOP_AND_SEND,
    LATCH_LISTENING,
    CANCEL,
}

private const val DRIVING_SWIPE_CONE_RATIO = 1.15f

internal fun isInDrivingSwipeUpCone(
    upwardPx: Float,
    horizontalDeltaPx: Float,
): Boolean = upwardPx > 0f && upwardPx > abs(horizontalDeltaPx) * DRIVING_SWIPE_CONE_RATIO

internal fun isDrivingModeSwipeUp(
    upwardPx: Float,
    horizontalDeltaPx: Float,
    thresholdPx: Float,
): Boolean = thresholdPx > 0f &&
    upwardPx >= thresholdPx &&
    isInDrivingSwipeUpCone(upwardPx, horizontalDeltaPx)

internal fun drivingModeSwipeProgress(
    upwardPx: Float,
    horizontalDeltaPx: Float,
    slopPx: Float,
    thresholdPx: Float,
): Float {
    if (thresholdPx <= slopPx || upwardPx <= slopPx) return 0f
    if (!isInDrivingSwipeUpCone(upwardPx, horizontalDeltaPx)) return 0f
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
    private var accumulated: String = ""
    private var lastPartial: String = ""
    private var consecutiveEmptyRestarts: Int = 0
    private var consecutiveRapidFailures: Int = 0

    fun reset(continuous: Boolean, keepListeningOnSilence: Boolean = false) {
        continuousUntilStopped = continuous
        this.keepListeningOnSilence = keepListeningOnSilence
        stopRequested = false
        accumulated = ""
        lastPartial = ""
        consecutiveEmptyRestarts = 0
        consecutiveRapidFailures = 0
    }

    fun requestStop() {
        stopRequested = true
    }

    fun silenceRestartDelayMs(): Long {
        if (!keepListeningOnSilence || continuousUntilStopped) return 120L
        return when (consecutiveRapidFailures) {
            0 -> 350L
            1 -> 700L
            2 -> 1_500L
            else -> 3_000L
        }
    }

    fun updatePartial(partial: String): String {
        val clean = partial.trim()
        if (clean.isNotEmpty()) {
            lastPartial = clean
            consecutiveEmptyRestarts = 0
            consecutiveRapidFailures = 0
        }
        return combinedText()
    }

    fun combinedText(): String = listOf(accumulated, lastPartial)
        .map(String::trim)
        .filter(String::isNotEmpty)
        .joinToString(" ")

    /**
     * Records a completed recognizer segment. Returns `null` when listening should silently
     * continue (accumulating across pauses in PTT mode, or waiting for speech in always-listening
     * Driving Mode), or the final combined transcript when listening should finish and submit.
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
        val keepGoingAlwaysListen = keepListeningOnSilence && !continuousUntilStopped &&
            !stopRequested && accumulated.isEmpty() &&
            recordAlwaysListenOutcome(rapidFailure)
        return if (keepGoingContinuous || keepGoingAlwaysListen) null else accumulated
    }

    /**
     * Records a silence/no-match timeout and returns `true` if listening should restart.
     * PTT continuous mode caps restarts at [MAX_CONSECUTIVE_EMPTY_RESTARTS]; Driving Mode
     * always-listening stays active indefinitely across healthy silence timeouts while yielding
     * immediately on non-empty partial transcripts and tripping a circuit breaker after
     * [MAX_CONSECUTIVE_RAPID_FAILURES] consecutive rapid failures.
     */
    fun recordSilenceAndShouldRestart(rapidFailure: Boolean = false): Boolean {
        if (stopRequested) return false
        if (keepListeningOnSilence && !continuousUntilStopped) {
            if (combinedText().isNotEmpty()) return false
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
        stopRequested = false
        accumulated = ""
        lastPartial = ""
        consecutiveEmptyRestarts = 0
        consecutiveRapidFailures = 0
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
    val onDrivingSwipeProgress: (Float) -> Unit,
    val onEnterDrivingMode: () -> Unit,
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
            callbacks.onDrivingSwipeProgress(0f)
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
        val outcome = awaitHoldReleaseOrSwipeUp(pointerId, downPos, slopPx, thresholdPx, callbacks.onDrivingSwipeProgress)
        if (outcome == GesturePhaseOutcome.SWIPED_UP) {
            callbacks.onRelease(false)
            callbacks.onEnterDrivingMode()
        } else if (outcome == GesturePhaseOutcome.RELEASED_EARLY) {
            callbacks.onRelease(true)
        }
        return
    }
    val downAt = SystemClock.uptimeMillis()
    val preOutcome = awaitInitialDisambiguation(pointerId, downPos, slopPx, thresholdPx, callbacks.onDrivingSwipeProgress)
    when (preOutcome) {
        GesturePhaseOutcome.SWIPED_UP -> {
            callbacks.onEnterDrivingMode()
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
        awaitHoldReleaseOrSwipeUp(pointerId, downPos, slopPx, thresholdPx, callbacks.onDrivingSwipeProgress)
    } catch (ce: CancellationException) {
        if (started) callbacks.onRelease(false)
        throw ce
    }
    if (!started) return
    if (holdOutcome == GesturePhaseOutcome.SWIPED_UP) {
        callbacks.onRelease(false)
        callbacks.onEnterDrivingMode()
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
    onDrivingSwipeProgress: (Float) -> Unit,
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
                onDrivingSwipeProgress(0f)
                return GesturePhaseOutcome.HELD_TO_START_PTT
            }
        val change = event.activeChangeOrNull(pointerId) ?: return GesturePhaseOutcome.CANCELLED
        val upwardPx = downPos.y - change.position.y
        val dx = change.position.x - downPos.x
        val progress = drivingModeSwipeProgress(upwardPx, dx, slopPx, thresholdPx)
        onDrivingSwipeProgress(progress)
        if (isDrivingModeSwipeUp(upwardPx, dx, thresholdPx)) {
            change.consume()
            return GesturePhaseOutcome.SWIPED_UP
        }
        draggingUp = progress > 0f
        if (change.changedToUp()) {
            change.consume()
            return if (draggingUp) GesturePhaseOutcome.CANCELLED else GesturePhaseOutcome.RELEASED_EARLY
        }
        if (!change.pressed) return GesturePhaseOutcome.CANCELLED
        if (draggingUp || isInDrivingSwipeUpCone(upwardPx, dx)) {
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
    onDrivingSwipeProgress: (Float) -> Unit,
): GesturePhaseOutcome {
    while (true) {
        val event = awaitPointerEvent(PointerEventPass.Main)
        val change = event.activeChangeOrNull(pointerId) ?: return GesturePhaseOutcome.CANCELLED
        val upwardPx = downPos.y - change.position.y
        val dx = change.position.x - downPos.x
        onDrivingSwipeProgress(drivingModeSwipeProgress(upwardPx, dx, slopPx, thresholdPx))
        if (isDrivingModeSwipeUp(upwardPx, dx, thresholdPx)) {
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
