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

internal enum class HandsFreePhase {
    DISCONNECTED,
    LISTENING,
    SPEAKING,
    NEEDS_INPUT,
    THINKING,
    PAUSED,
    READY,
}

internal enum class HandsFreeTapAction {
    NO_OP,
    START_LISTENING,
    STOP_AND_SEND_LISTENING,
    INTERRUPT_SPEAKING_AND_LISTEN,
    CANCEL_TURN,
}

internal data class HandsFreeModePriorVoicePrefs(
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

internal fun resolveHandsFreePhase(
    isConnected: Boolean,
    hasSession: Boolean,
    isListening: Boolean,
    isSpeaking: Boolean,
    isGenerating: Boolean,
    hasPendingInput: Boolean,
    isPaused: Boolean,
): HandsFreePhase = when {
    !isConnected || !hasSession -> HandsFreePhase.DISCONNECTED
    isListening -> HandsFreePhase.LISTENING
    isSpeaking -> HandsFreePhase.SPEAKING
    hasPendingInput -> HandsFreePhase.NEEDS_INPUT
    isGenerating -> HandsFreePhase.THINKING
    isPaused -> HandsFreePhase.PAUSED
    else -> HandsFreePhase.READY
}

internal fun resolveHandsFreePhase(state: RedstartUiState): HandsFreePhase = resolveHandsFreePhase(
    isConnected = state.isConnected,
    hasSession = state.sessionId != null,
    isListening = state.isListening || state.isRecordingAudioClip,
    isSpeaking = state.isSpeaking,
    isGenerating = state.isGenerating,
    hasPendingInput = hasUnresolvedInteractiveItem(state.items),
    isPaused = state.handsFreeModePaused,
)

internal fun resolveHandsFreeTapAction(
    phase: HandsFreePhase,
    allowCancelTurn: Boolean,
): HandsFreeTapAction = when (phase) {
    HandsFreePhase.DISCONNECTED -> HandsFreeTapAction.NO_OP
    HandsFreePhase.LISTENING -> HandsFreeTapAction.STOP_AND_SEND_LISTENING
    HandsFreePhase.SPEAKING -> HandsFreeTapAction.INTERRUPT_SPEAKING_AND_LISTEN
    HandsFreePhase.THINKING -> if (allowCancelTurn) HandsFreeTapAction.CANCEL_TURN else HandsFreeTapAction.NO_OP
    HandsFreePhase.NEEDS_INPUT,
    HandsFreePhase.PAUSED,
    HandsFreePhase.READY,
    -> HandsFreeTapAction.START_LISTENING
}

internal fun handsFreeUtterancePauseGraceMs(state: RedstartUiState): Long =
    if (state.isHandsFreeMode && !hasUnresolvedInteractiveItem(state.items)) HANDS_FREE_UTTERANCE_PAUSE_GRACE_MS else 0L

internal fun isHandsFreeSessionReady(cur: RedstartUiState, isAppInForeground: Boolean): Boolean =
    cur.isHandsFreeMode &&
        !cur.handsFreeModePaused &&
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
        !(state.isHandsFreeMode && state.handsFreeModePaused)

internal data class HandsFreeModeCallbacks(
    val onStartListening: () -> Unit,
    val onStopListening: () -> Unit,
    val onCancelListening: () -> Unit,
    val onStopSpeaking: () -> Unit,
    val onCancelTurn: () -> Unit,
    val onInterruptSpeakingAndListen: (() -> Unit)? = null,
)

internal data class HandsFreeModeV2Callbacks(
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

internal data class VoiceSessionCallbacks(
    val currentEpoch: () -> Long,
    val currentSelectGen: () -> Long,
    val currentTurnGen: () -> Long = { 0L },
    val onSendPrompt: (String, RecordedAudioClip?) -> Unit,
    val onUpdateDraft: (String) -> Unit,
    val onCancelActiveTurn: () -> Unit,
    val onResolvePermission: (ULong, PermissionOption?, Map<String, String>) -> Unit = { _, _, _ -> },
    val onResolveElicitation: (String, String, String?) -> Unit = { _, _, _ -> },
    val onHandsFreeModeExited: () -> Unit = {},
)

/**
 * Coordinates Android Eyes-Free Hands-Free Mode lifecycle: snapshots and temporarily activates
 * hands-free spoken-reply mode on entry, restores the user's prior preferences on exit, and
 * maps eyes-free canvas/dock gestures to safe voice transitions.
 */
internal class HandsFreeModeCoordinator(
    private val state: MutableStateFlow<RedstartUiState>,
    private val callbacks: HandsFreeModeCallbacks,
) {
    private val lock = Any()
    private var priorVoicePrefs: HandsFreeModePriorVoicePrefs? = null

    fun enter(): Boolean {
        var shouldCancelPriorCapture = false
        var shouldStartListening = false
        val entered = synchronized(lock) {
            val cur = state.value
            if (cur.serverHandshake?.isHardIncompatible() == true) {
                return@synchronized false
            }
            if (!cur.isConnected || cur.sessionId == null) {
                state.update { it.withBanner("Connect to a host first to enter Hands-Free Mode.") }
                return@synchronized false
            }
            if (cur.isHandsFreeMode) {
                return@synchronized true
            }
            priorVoicePrefs = HandsFreeModePriorVoicePrefs(
                voiceRepliesEnabled = cur.voiceRepliesEnabled,
                handsFreeEnabled = cur.handsFreeEnabled,
                pttAutoSendEnabled = cur.pttAutoSendEnabled,
            )
            shouldCancelPriorCapture = cur.isListening || cur.isRecordingAudioClip
            shouldStartListening = !cur.isGenerating && !cur.isSpeaking && !hasUnresolvedInteractiveItem(cur.items)
            state.update {
                it.clearBanner().copy(
                    isHandsFreeMode = true,
                    handsFreeModePaused = false,
                    voiceRepliesEnabled = true,
                    handsFreeEnabled = true,
                    pttAutoSendEnabled = true,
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
            if (!cur.isHandsFreeMode && saved == null) {
                return@synchronized false
            }
            state.update { latest ->
                if (saved != null) {
                    latest.copy(
                        isHandsFreeMode = false,
                        handsFreeModePaused = false,
                        voiceRepliesEnabled = saved.voiceRepliesEnabled,
                        handsFreeEnabled = saved.handsFreeEnabled,
                        pttAutoSendEnabled = saved.pttAutoSendEnabled,
                    )
                } else {
                    latest.copy(
                        isHandsFreeMode = false,
                        handsFreeModePaused = false,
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
            if (!cur.isHandsFreeMode) return
            val nextPaused = !cur.handsFreeModePaused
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
            state.update { it.copy(handsFreeModePaused = nextPaused) }
        }
        if (shouldCancelListening) {
            callbacks.onCancelListening()
        } else if (shouldStartListening) {
            callbacks.onStartListening()
        }
    }

    fun handleTap(allowCancelTurn: Boolean) {
        val cur = state.value
        if (!cur.isHandsFreeMode || cur.serverHandshake?.isHardIncompatible() == true) return
        val phase = resolveHandsFreePhase(
            isConnected = cur.isConnected,
            hasSession = cur.sessionId != null,
            isListening = cur.isListening || cur.isRecordingAudioClip,
            isSpeaking = cur.isSpeaking,
            isGenerating = cur.isGenerating,
            hasPendingInput = hasUnresolvedInteractiveItem(cur.items),
            isPaused = cur.handsFreeModePaused,
        )
        when (resolveHandsFreeTapAction(phase, allowCancelTurn)) {
            HandsFreeTapAction.NO_OP -> Unit
            HandsFreeTapAction.STOP_AND_SEND_LISTENING -> callbacks.onStopListening()
            HandsFreeTapAction.INTERRUPT_SPEAKING_AND_LISTEN -> {
                state.update { if (it.isHandsFreeMode && it.handsFreeModePaused) it.copy(handsFreeModePaused = false) else it }
                callbacks.onInterruptSpeakingAndListen?.invoke() ?: run {
                    callbacks.onStopSpeaking()
                    callbacks.onStartListening()
                }
            }
            HandsFreeTapAction.START_LISTENING -> unpauseAndListen()
            HandsFreeTapAction.CANCEL_TURN -> callbacks.onCancelTurn()
        }
    }

    fun release() {
        synchronized(lock) {
            priorVoicePrefs = null
        }
    }

    private fun unpauseAndListen() {
        state.update { if (it.isHandsFreeMode && it.handsFreeModePaused) it.copy(handsFreeModePaused = false) else it }
        callbacks.onStartListening()
    }
}
