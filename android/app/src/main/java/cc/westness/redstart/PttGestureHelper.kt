package cc.westness.redstart

import android.speech.SpeechRecognizer

internal const val PTT_HOLD_THRESHOLD_MS = 320L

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

    fun reset(continuous: Boolean) {
        continuousUntilStopped = continuous
        stopRequested = false
        accumulated = ""
        lastPartial = ""
    }

    fun requestStop() {
        stopRequested = true
    }

    fun updatePartial(partial: String): String {
        val clean = partial.trim()
        if (clean.isNotEmpty()) lastPartial = clean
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
        }
        lastPartial = ""
        return if (continuousUntilStopped && !stopRequested) null else accumulated
    }

    /** Returns `true` if a silence/no-match error should restart listening instead of ending. */
    fun shouldRestartOnSilence(): Boolean = continuousUntilStopped && !stopRequested

    fun clear() {
        continuousUntilStopped = false
        stopRequested = false
        accumulated = ""
        lastPartial = ""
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
