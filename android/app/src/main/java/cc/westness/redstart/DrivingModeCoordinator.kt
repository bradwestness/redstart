package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import uniffi.redstart_core.PermissionOption

internal data class PromptExecutionOutcome(
    val error: Throwable?,
    val acceptedAsync: Boolean,
    val stopReason: String?,
)

internal fun resolvePromptExecutionOutcome(res: Result<String>, isStale: Boolean): PromptExecutionOutcome {
    res.exceptionOrNull()?.let { if (it is CancellationException) throw it }
    if (res.isSuccess) {
        if (isStale) return PromptExecutionOutcome(null, false, null)
        val stopReason = parsePromptStopReason(res.getOrNull().orEmpty())
        val acceptedAsync = stopReason == "steered" || stopReason == "queued"
        return PromptExecutionOutcome(null, acceptedAsync, stopReason)
    }
    return PromptExecutionOutcome(res.exceptionOrNull(), false, null)
}

internal fun parsePromptStopReason(rawJson: String): String? {
    if (rawJson.isBlank()) return null
    val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
    return root.optJSONObject("result")?.optString("stopReason").orEmpty().ifBlank { null }
        ?: root.optString("stopReason").takeIf { it.isNotBlank() }
}

internal fun isNonRelistenStopReason(stopReason: String?): Boolean =
    stopReason?.trim()?.lowercase() in setOf("cancelled", "canceled", "error")

internal enum class DrivingPhase {
    DISCONNECTED,
    LISTENING,
    SPEAKING,
    NEEDS_INPUT,
    THINKING,
    PAUSED,
    READY,
}

internal enum class DrivingTapAction {
    NO_OP,
    START_LISTENING,
    STOP_AND_SEND_LISTENING,
    INTERRUPT_SPEAKING_AND_LISTEN,
    CANCEL_TURN,
}

internal data class DrivingModePriorVoicePrefs(
    val voiceRepliesEnabled: Boolean,
    val handsFreeEnabled: Boolean,
    val pttAutoSendEnabled: Boolean,
)

internal fun hasUnresolvedInteractiveItem(items: List<TimelineItem>): Boolean =
    items.any { item ->
        when (item) {
            is TimelineItem.Permission -> item.resolvedLabel == null
            is TimelineItem.Elicitation -> item.resolvedLabel == null
            else -> false
        }
    }

internal fun resolveDrivingPhase(
    isConnected: Boolean,
    hasSession: Boolean,
    isListening: Boolean,
    isSpeaking: Boolean,
    isGenerating: Boolean,
    hasPendingInput: Boolean,
    isPaused: Boolean,
): DrivingPhase = when {
    !isConnected || !hasSession -> DrivingPhase.DISCONNECTED
    isListening -> DrivingPhase.LISTENING
    isSpeaking -> DrivingPhase.SPEAKING
    hasPendingInput -> DrivingPhase.NEEDS_INPUT
    isGenerating -> DrivingPhase.THINKING
    isPaused -> DrivingPhase.PAUSED
    else -> DrivingPhase.READY
}

internal fun resolveDrivingPhase(state: RedstartUiState): DrivingPhase = resolveDrivingPhase(
    isConnected = state.isConnected,
    hasSession = state.sessionId != null,
    isListening = state.isListening || state.isRecordingAudioClip,
    isSpeaking = state.isSpeaking,
    isGenerating = state.isGenerating,
    hasPendingInput = hasUnresolvedInteractiveItem(state.items),
    isPaused = state.drivingModePaused,
)

internal fun resolveDrivingTapAction(
    phase: DrivingPhase,
    allowCancelTurn: Boolean,
): DrivingTapAction = when (phase) {
    DrivingPhase.DISCONNECTED -> DrivingTapAction.NO_OP
    DrivingPhase.LISTENING -> DrivingTapAction.STOP_AND_SEND_LISTENING
    DrivingPhase.SPEAKING -> DrivingTapAction.INTERRUPT_SPEAKING_AND_LISTEN
    DrivingPhase.THINKING -> if (allowCancelTurn) DrivingTapAction.CANCEL_TURN else DrivingTapAction.NO_OP
    DrivingPhase.NEEDS_INPUT,
    DrivingPhase.PAUSED,
    DrivingPhase.READY,
    -> DrivingTapAction.START_LISTENING
}

internal fun drivingUtterancePauseGraceMs(state: RedstartUiState): Long =
    if (state.isDrivingMode && !hasUnresolvedInteractiveItem(state.items)) DRIVING_UTTERANCE_PAUSE_GRACE_MS else 0L

internal fun isDrivingSessionReady(cur: RedstartUiState, isAppInForeground: Boolean): Boolean =
    cur.isDrivingMode &&
        !cur.drivingModePaused &&
        isAppInForeground &&
        cur.isConnected &&
        cur.sessionId != null &&
        !cur.isHardIncompatibleHost()

internal fun isMicFreeForBargeIn(cur: RedstartUiState, isSpeechCancelPending: Boolean): Boolean =
    !cur.isListening && !cur.isRecordingAudioClip && !isSpeechCancelPending

internal fun canAutoRelistenAfterSpeech(
    state: RedstartUiState,
    isAppInForeground: Boolean,
    allowForVoiceElicitation: Boolean = false,
): Boolean =
    isAppInForeground &&
        state.serverHandshake?.isHardIncompatible() != true &&
        state.handsFreeEnabled &&
        state.isConnected &&
        state.sessionId != null &&
        (!state.isGenerating || allowForVoiceElicitation) &&
        !state.isListening &&
        !state.isRecordingAudioClip &&
        !state.isSpeaking &&
        (allowForVoiceElicitation || !hasUnresolvedInteractiveItem(state.items)) &&
        !(state.isDrivingMode && state.drivingModePaused)

internal data class DrivingModeCallbacks(
    val onStartListening: () -> Unit,
    val onStopListening: () -> Unit,
    val onCancelListening: () -> Unit,
    val onStopSpeaking: () -> Unit,
    val onCancelTurn: () -> Unit,
    val onInterruptSpeakingAndListen: (() -> Unit)? = null,
)

internal data class DrivingModeV2Callbacks(
    val isAppInForeground: () -> Boolean,
    val hasRecordAudioPermission: () -> Boolean,
    val hasActiveSpeech: () -> Boolean,
    val isSpeechCancelPending: () -> Boolean = { false },
    val onStartListening: () -> Unit,
    val onCancelListening: () -> Unit,
    val onStopSpeaking: () -> Unit,
    val onStopElicitationSpeech: () -> Unit = onStopSpeaking,
    val onSpeakElicitation: (String) -> Unit,
    val onCancelTurn: () -> Unit,
    val onResolvePermission: (ULong, PermissionOption?, Map<String, String>) -> Unit,
    val onResolveElicitation: (String, String, String?) -> Unit,
    val onScheduleRelistenForElicitation: () -> Unit,
)

/**
 * Coordinates Android Eyes-Free Driving Mode lifecycle: snapshots and temporarily activates
 * hands-free spoken-reply mode on entry, restores the user's prior preferences on exit, and
 * maps eyes-free canvas/dock gestures to safe voice transitions.
 */
internal class DrivingModeCoordinator(
    private val state: MutableStateFlow<RedstartUiState>,
    private val callbacks: DrivingModeCallbacks,
) {
    private val lock = Any()
    private var priorVoicePrefs: DrivingModePriorVoicePrefs? = null

    fun enter(): Boolean {
        var shouldCancelPriorCapture = false
        var shouldStartListening = false
        val entered = synchronized(lock) {
            val cur = state.value
            if (cur.serverHandshake?.isHardIncompatible() == true) {
                return@synchronized false
            }
            if (!cur.isConnected || cur.sessionId == null) {
                state.update { it.copy(bannerMessage = "Connect to a host first to enter Driving Mode.") }
                return@synchronized false
            }
            if (cur.isDrivingMode) {
                return@synchronized true
            }
            priorVoicePrefs = DrivingModePriorVoicePrefs(
                voiceRepliesEnabled = cur.voiceRepliesEnabled,
                handsFreeEnabled = cur.handsFreeEnabled,
                pttAutoSendEnabled = cur.pttAutoSendEnabled,
            )
            shouldCancelPriorCapture = cur.isListening || cur.isRecordingAudioClip
            shouldStartListening = !cur.isGenerating && !cur.isSpeaking && !hasUnresolvedInteractiveItem(cur.items)
            state.update {
                it.copy(
                    isDrivingMode = true,
                    drivingModePaused = false,
                    voiceRepliesEnabled = true,
                    handsFreeEnabled = true,
                    pttAutoSendEnabled = true,
                    bannerMessage = null,
                    bannerSessionId = null,
                )
            }
            true
        }
        if (entered) {
            if (shouldCancelPriorCapture) {
                callbacks.onCancelListening()
            }
            if (shouldStartListening) {
                callbacks.onStartListening()
            }
        }
        return entered
    }

    fun exit() {
        val shouldCleanup = synchronized(lock) {
            val cur = state.value
            val saved = priorVoicePrefs
            priorVoicePrefs = null
            if (!cur.isDrivingMode && saved == null) {
                return@synchronized false
            }
            state.update { latest ->
                if (saved != null) {
                    latest.copy(
                        isDrivingMode = false,
                        drivingModePaused = false,
                        voiceRepliesEnabled = saved.voiceRepliesEnabled,
                        handsFreeEnabled = saved.handsFreeEnabled,
                        pttAutoSendEnabled = saved.pttAutoSendEnabled,
                    )
                } else {
                    latest.copy(
                        isDrivingMode = false,
                        drivingModePaused = false,
                    )
                }
            }
            true
        }
        if (!shouldCleanup) return
        callbacks.onCancelListening()
        callbacks.onStopSpeaking()
    }

    fun togglePause() {
        var shouldCancelListening = false
        var shouldStartListening = false
        synchronized(lock) {
            val cur = state.value
            if (!cur.isDrivingMode) return
            val nextPaused = !cur.drivingModePaused
            if (nextPaused) {
                shouldCancelListening = cur.isListening || cur.isRecordingAudioClip
            } else {
                shouldStartListening = cur.isConnected &&
                    cur.sessionId != null &&
                    cur.serverHandshake?.isHardIncompatible() != true &&
                    !cur.isGenerating &&
                    !cur.isSpeaking &&
                    !cur.isListening &&
                    !cur.isRecordingAudioClip &&
                    !hasUnresolvedInteractiveItem(cur.items)
            }
            state.update { it.copy(drivingModePaused = nextPaused) }
        }
        if (shouldCancelListening) {
            callbacks.onCancelListening()
        } else if (shouldStartListening) {
            callbacks.onStartListening()
        }
    }

    fun handleTap(allowCancelTurn: Boolean) {
        val cur = state.value
        if (!cur.isDrivingMode || cur.serverHandshake?.isHardIncompatible() == true) return
        val phase = resolveDrivingPhase(
            isConnected = cur.isConnected,
            hasSession = cur.sessionId != null,
            isListening = cur.isListening || cur.isRecordingAudioClip,
            isSpeaking = cur.isSpeaking,
            isGenerating = cur.isGenerating,
            hasPendingInput = hasUnresolvedInteractiveItem(cur.items),
            isPaused = cur.drivingModePaused,
        )
        when (resolveDrivingTapAction(phase, allowCancelTurn)) {
            DrivingTapAction.NO_OP -> Unit
            DrivingTapAction.STOP_AND_SEND_LISTENING -> callbacks.onStopListening()
            DrivingTapAction.INTERRUPT_SPEAKING_AND_LISTEN -> {
                state.update { if (it.isDrivingMode && it.drivingModePaused) it.copy(drivingModePaused = false) else it }
                callbacks.onInterruptSpeakingAndListen?.invoke() ?: run {
                    callbacks.onStopSpeaking()
                    callbacks.onStartListening()
                }
            }
            DrivingTapAction.START_LISTENING -> unpauseAndListen()
            DrivingTapAction.CANCEL_TURN -> callbacks.onCancelTurn()
        }
    }

    fun release() {
        synchronized(lock) {
            priorVoicePrefs = null
        }
    }

    private fun unpauseAndListen() {
        state.update { if (it.isDrivingMode && it.drivingModePaused) it.copy(drivingModePaused = false) else it }
        callbacks.onStartListening()
    }
}
