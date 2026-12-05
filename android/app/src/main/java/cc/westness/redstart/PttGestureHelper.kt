package cc.westness.redstart

import android.speech.SpeechRecognizer

internal const val PTT_HOLD_THRESHOLD_MS = 320L
internal const val MAX_CONSECUTIVE_EMPTY_RESTARTS = 12

internal enum class PttReleaseAction {
    STOP_AND_SEND,
    LATCH_LISTENING,
    CANCEL,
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
    var stopRequested: Boolean = false
        private set
    private var accumulated: String = ""
    private var lastPartial: String = ""
    private var consecutiveEmptyRestarts: Int = 0

    fun reset(continuous: Boolean) {
        continuousUntilStopped = continuous
        stopRequested = false
        accumulated = ""
        lastPartial = ""
        consecutiveEmptyRestarts = 0
    }

    fun requestStop() {
        stopRequested = true
    }

    fun updatePartial(partial: String): String {
        val clean = partial.trim()
        if (clean.isNotEmpty()) {
            lastPartial = clean
            consecutiveEmptyRestarts = 0
        }
        return combinedText()
    }

    fun combinedText(): String = listOf(accumulated, lastPartial)
        .map(String::trim)
        .filter(String::isNotEmpty)
        .joinToString(" ")

    /**
     * Records a completed recognizer segment. Returns `null` when listening should silently
     * continue (accumulating across pauses), or the final combined transcript when listening
     * should finish and submit.
     */
    fun onSegmentResult(segment: String): String? {
        val clean = segment.trim().ifEmpty { lastPartial.trim() }
        if (clean.isNotEmpty()) {
            accumulated = listOf(accumulated, clean).filter(String::isNotEmpty).joinToString(" ")
            consecutiveEmptyRestarts = 0
        } else {
            consecutiveEmptyRestarts += 1
        }
        lastPartial = ""
        val keepGoing = continuousUntilStopped && !stopRequested && consecutiveEmptyRestarts <= MAX_CONSECUTIVE_EMPTY_RESTARTS
        return if (keepGoing) null else accumulated
    }

    /**
     * Records a silence/no-match timeout and returns `true` if listening should restart,
     * capped at [MAX_CONSECUTIVE_EMPTY_RESTARTS] (matching Web UI `voice.js`).
     */
    fun recordSilenceAndShouldRestart(): Boolean {
        if (!continuousUntilStopped || stopRequested) return false
        consecutiveEmptyRestarts += 1
        return consecutiveEmptyRestarts <= MAX_CONSECUTIVE_EMPTY_RESTARTS
    }

    /** Returns `true` if continuous mode is still active and within the empty-restart budget. */
    fun shouldRestartOnSilence(): Boolean =
        continuousUntilStopped && !stopRequested && consecutiveEmptyRestarts < MAX_CONSECUTIVE_EMPTY_RESTARTS

    fun clear() {
        continuousUntilStopped = false
        stopRequested = false
        accumulated = ""
        lastPartial = ""
        consecutiveEmptyRestarts = 0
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
