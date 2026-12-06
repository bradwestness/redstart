package cc.westness.redstart

import android.Manifest
import android.app.Application
import android.content.pm.PackageManager
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

private const val AUTO_RELISTEN_DELAY_MS = 350L

internal data class PromptExecutionOutcome(
    val error: Throwable?,
    val acceptedAsync: Boolean,
    val stopReason: String?,
)

internal fun parsePromptStopReason(rawJson: String): String? {
    if (rawJson.isBlank()) return null
    val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
    val nested = root.optJSONObject("result")?.optString("stopReason").orEmpty()
    if (nested.isNotBlank()) return nested
    return root.optString("stopReason").takeIf { it.isNotBlank() }
}

internal fun isNonRelistenStopReason(stopReason: String?): Boolean {
    val low = stopReason?.trim()?.lowercase().orEmpty()
    return low == "cancelled" || low == "canceled" || low == "error"
}

internal data class VoiceSessionCallbacks(
    val currentEpoch: () -> Long,
    val currentSelectGen: () -> Long,
    val currentTurnGen: () -> Long = { 0L },
    val onSendPrompt: (String, RecordedAudioClip?) -> Unit,
    val onUpdateDraft: (String) -> Unit,
    val onCancelActiveTurn: () -> Unit,
)

private data class SpeechSuppression(
    val turnGen: Long,
    val finalized: Boolean = false,
)

/**
 * Coordinates Push-to-Talk speech recognition, raw audio clip capture, TTS playback, and Bluetooth
 * media-button routing against the active session epoch and generation.
 */
internal class VoiceSessionCoordinator(
    private val application: Application,
    private val scope: CoroutineScope,
    private val state: MutableStateFlow<RedstartUiState>,
    private val voice: VoiceController,
    private val audioRecorder: AudioClipRecorder,
    private val callbacks: VoiceSessionCallbacks,
) {
    private var pttAudioContext: PttSessionContext? = null
    @Volatile
    private var activeAudioToken: Long? = null
    @Volatile
    private var speechSuppression: SpeechSuppression? = null
    @Volatile
    private var appPaused: Boolean = false
    private val relistenLock = Any()
    private var autoRelistenJob: Job? = null
    private val drivingMode = DrivingModeCoordinator(
        state = state,
        callbacks = DrivingModeCallbacks(
            onStartListening = {
                startPushToTalk(
                    allowRawAudio = false,
                    continuousUntilStopped = false,
                    keepListeningOnSilence = true,
                )
            },
            onStopListening = ::stopPushToTalk,
            onCancelListening = ::cancelPushToTalk,
            onStopSpeaking = ::stopSpeaking,
            onCancelTurn = callbacks.onCancelActiveTurn,
        ),
    )

    fun enterDrivingMode(): Boolean {
        if (!hasRecordAudioPermission()) {
            handleMissingRecordAudioPermission()
            return false
        }
        val entered = drivingMode.enter()
        if (entered) clearTurnSpeechSuppression()
        return entered
    }
    fun exitDrivingMode() = drivingMode.exit()
    fun toggleDrivingModePause() {
        drivingMode.togglePause()
        if (state.value.drivingModePaused) {
            cancelAutoRelisten()
        }
    }

    fun onDrivingModeTap(allowCancelTurn: Boolean) = drivingMode.handleTap(allowCancelTurn)

    fun onAppLifecycleChanged(paused: Boolean, backgrounded: Boolean = false) {
        appPaused = paused
        if (!paused) return
        val s = state.value
        val shouldCancelMic = if (backgrounded) {
            s.isDrivingMode || s.isListening || s.isRecordingAudioClip
        } else {
            s.isDrivingMode || (s.isListening && !s.isPttLatched)
        }
        if (shouldCancelMic) {
            cancelPushToTalk()
        } else {
            cancelAutoRelisten()
        }
    }

    fun onSyncedActiveTurnState(wasGenerating: Boolean, isGenerating: Boolean) {
        if ((!wasGenerating && isGenerating) || (!isGenerating && hasUnresolvedInteractiveItem(state.value.items))) {
            onIncomingTurnActivity(wasGenerating = false)
        } else if (wasGenerating && !isGenerating) {
            resumeDrivingModeListeningIfEligible()
        }
    }

    fun resumeDrivingModeListeningIfEligible() {
        if (state.value.isDrivingMode) scheduleAutoRelistenIfEligible()
    }

    private fun cancelAutoRelisten() {
        synchronized(relistenLock) {
            autoRelistenJob?.cancel()
            autoRelistenJob = null
        }
    }

    fun onTurnStarted() {
        clearTurnSpeechSuppression()
        if (state.value.isListening || state.value.isRecordingAudioClip) {
            cancelPushToTalk()
        } else {
            cancelAutoRelisten()
        }
        voice.stopSpeaking()
        if (state.value.isSpeaking || state.value.speakingItemId != null) {
            state.update { it.copy(isSpeaking = false, speakingItemId = null) }
        }
    }

    fun clearTurnSpeechSuppression() {
        speechSuppression = null
    }

    fun onIncomingTurnActivity(wasGenerating: Boolean) {
        if (wasGenerating) return
        val existing = speechSuppression
        if (existing != null && existing.finalized && existing.turnGen == callbacks.currentTurnGen()) {
            speechSuppression = null
        }
        cancelAutoRelisten()
        val s = state.value
        if (s.isDrivingMode && s.isListening && s.partialTranscript.isBlank()) {
            cancelPushToTalk()
        }
    }

    fun appendResponseChunk(chunk: String) {
        val s = state.value
        if (!s.isGenerating ||
            !s.voiceRepliesEnabled ||
            s.isListening ||
            s.isRecordingAudioClip ||
            isTurnSpeechSuppressed()
        ) {
            return
        }
        voice.appendResponseChunk(chunk)
    }

    fun onSpeechDrained() {
        val stillSpeaking = voice.state.value.isSpeaking
        state.update { it.copy(speakingItemId = null, isSpeaking = stillSpeaking) }
        if (!stillSpeaking && !isTurnSpeechSuppressed()) {
            scheduleAutoRelistenIfEligible()
        }
    }

    fun flushResponseSpeechAndMaybeRelisten(
        allowAutoRelisten: Boolean = true,
        discardPendingSpeech: Boolean = !allowAutoRelisten,
    ) {
        val s = state.value
        val suppressed = isTurnSpeechSuppressed()
        val micActive = s.isListening || s.isRecordingAudioClip
        if (discardPendingSpeech || suppressed || micActive) {
            if (suppressed) markSuppressedTurnFinalized()
            if (discardPendingSpeech) cancelAutoRelisten()
            voice.stopSpeaking()
            if (s.isSpeaking || s.speakingItemId != null) {
                state.update { it.copy(isSpeaking = false, speakingItemId = null) }
            }
            return
        }
        if (s.voiceRepliesEnabled) {
            voice.flushResponseSpeech()
        }
        if (allowAutoRelisten && !voice.hasActiveSpeech()) {
            val stillSpeaking = voice.state.value.isSpeaking
            if (!stillSpeaking && state.value.isSpeaking) {
                state.update { it.copy(isSpeaking = false, speakingItemId = null) }
            }
            scheduleAutoRelistenIfEligible()
        }
    }

    private fun scheduleAutoRelistenIfEligible() {
        if (!canAutoRelistenAfterSpeech(state.value, isAppResumedInForeground())) {
            cancelAutoRelisten()
            return
        }
        if (!hasRecordAudioPermission()) {
            cancelAutoRelisten()
            if (state.value.isDrivingMode) handleMissingRecordAudioPermission()
            return
        }
        synchronized(relistenLock) {
            autoRelistenJob?.cancel()
            autoRelistenJob = null
            if (voice.hasActiveSpeech() || !canAutoRelistenAfterSpeech(state.value, isAppResumedInForeground())) {
                return
            }
            var launched: Job? = null
            launched = scope.launch {
                delay(AUTO_RELISTEN_DELAY_MS)
                val stillCurrent = synchronized(relistenLock) {
                    if (autoRelistenJob === launched) {
                        autoRelistenJob = null
                        true
                    } else {
                        false
                    }
                }
                if (stillCurrent &&
                    !voice.hasActiveSpeech() &&
                    canAutoRelistenAfterSpeech(state.value, isAppResumedInForeground())
                ) {
                    startPushToTalk(
                        allowRawAudio = false,
                        continuousUntilStopped = false,
                        keepListeningOnSilence = state.value.isDrivingMode,
                    )
                }
            }
            autoRelistenJob = launched
        }
    }

    private fun canStartVoiceSession(s: RedstartUiState): Boolean =
        s.isConnected && s.sessionId != null && !s.isHardIncompatibleHost()

    fun handleMediaButtonKey(keyCode: Int, mediaButton: MediaButtonController) {
        val s = state.value
        if (!s.mediaButtonEnabled) return
        when (resolveMediaButtonAction(keyCode, s.isSpeaking, s.isListening || s.isRecordingAudioClip)) {
            MediaButtonAction.INTERRUPT_SPEAKING -> {
                stopSpeaking()
                mediaButton.updateState(isActive = false)
            }
            MediaButtonAction.STOP_LISTENING -> {
                stopPushToTalk()
                mediaButton.updateState(isActive = false)
            }
            MediaButtonAction.START_LISTENING -> {
                if (hasRecordAudioPermission() && canStartVoiceSession(s)) {
                    startPushToTalk()
                    mediaButton.updateState(isActive = true)
                }
            }
            MediaButtonAction.CANCEL_OR_STOP -> {
                if (s.isSpeaking) stopSpeaking()
                if (s.isListening || s.isRecordingAudioClip) cancelPushToTalk()
                if (s.isGenerating) callbacks.onCancelActiveTurn()
                mediaButton.updateState(isActive = false)
            }
            MediaButtonAction.IGNORE -> Unit
        }
    }

    fun toggleSpeakTurn(itemId: String, body: String) {
        val current = state.value
        if (current.speakingItemId == itemId && current.isSpeaking) {
            stopSpeaking()
        } else {
            clearTurnSpeechSuppression()
            state.update { it.copy(speakingItemId = itemId) }
            voice.speakFullText(body)
        }
    }

    fun speakPhoneAnnouncement(text: String) {
        if (text.isBlank()) return
        val s = state.value
        if (s.isDrivingMode && s.isListening && s.partialTranscript.isBlank()) {
            cancelPushToTalk()
        } else if (s.isListening || s.isRecordingAudioClip) {
            return
        } else {
            cancelAutoRelisten()
        }
        if (!s.isGenerating) clearTurnSpeechSuppression()
        if (s.speakingItemId != null) {
            state.update { it.copy(speakingItemId = null) }
        }
        voice.speakFullText(text)
        if (!voice.hasActiveSpeech()) {
            resumeDrivingModeListeningIfEligible()
        }
    }

    fun stopSpeaking() {
        if (state.value.isGenerating) {
            muteCurrentTurn()
        }
        cancelAutoRelisten()
        voice.stopSpeaking()
        state.update { it.copy(isSpeaking = false, speakingItemId = null) }
    }

    fun stopActiveVoice() {
        clearTurnSpeechSuppression()
        cancelAutoRelisten()
        voice.stopSpeaking()
        state.update { it.copy(isSpeaking = false, speakingItemId = null) }
        cancelPushToTalk()
    }

    fun startPushToTalk(
        draftPrefix: String = "",
        allowRawAudio: Boolean = true,
        continuousUntilStopped: Boolean = true,
        onSent: () -> Unit = {},
        keepListeningOnSilence: Boolean = false,
    ) {
        cancelAutoRelisten()
        val s = state.value
        if (!canStartVoiceSession(s)) return
        if (!hasRecordAudioPermission()) {
            handleMissingRecordAudioPermission()
            return
        }
        if (s.isGenerating) {
            muteCurrentTurn()
        }
        voice.stopSpeaking()
        val pttCtx = PttSessionContext(s.sessionId, callbacks.currentEpoch(), callbacks.currentSelectGen(), draftPrefix, onSent)
        if (allowRawAudio && s.rawAudioPromptsEnabled && s.agentCapabilities?.audioPrompt == true) {
            val recToken = audioRecorder.start()
            if (recToken != null) {
                activeAudioToken = recToken
                pttAudioContext = pttCtx
                state.update { it.copy(isRecordingAudioClip = true, isPttLatched = false, isSpeaking = false, speakingItemId = null) }
                return
            }
        }
        state.update { it.copy(isListening = true, isPttLatched = false, isSpeaking = false, speakingItemId = null) }
        voice.startListening(
            onFinalResult = { spoken ->
                if (!isPttContextActive(pttCtx)) return@startListening
                val combined = pttCtx.combineTranscript(spoken)
                if (state.value.pttAutoSendEnabled) {
                    onSent()
                    callbacks.onSendPrompt(combined, null)
                } else {
                    callbacks.onUpdateDraft(combined)
                }
            },
            onError = { errMsg ->
                if (!isPttContextActive(pttCtx)) return@startListening
                if (errMsg == "Microphone permission required" && state.value.isDrivingMode) {
                    drivingMode.exit()
                }
                state.update { it.copy(bannerMessage = errMsg, isListening = false, isPttLatched = false) }
            },
            continuousUntilStopped = continuousUntilStopped,
            keepListeningOnSilence = keepListeningOnSilence,
            canRestart = ::isAppResumedInForeground,
        )
    }

    fun latchPushToTalk() {
        state.update { if (it.isListening || it.isRecordingAudioClip) it.copy(isPttLatched = true) else it }
    }

    fun stopPushToTalk() {
        if (state.value.isRecordingAudioClip) {
            val ctx = pttAudioContext.also { pttAudioContext = null }
            val recToken = activeAudioToken.also { activeAudioToken = null }
            state.update { it.copy(isRecordingAudioClip = false, isPttLatched = false) }
            scope.launch(Dispatchers.IO) {
                val clip = audioRecorder.stop(recToken) ?: return@launch
                withContext(Dispatchers.Main) {
                    if (ctx == null || !isPttContextActive(ctx)) return@withContext
                    ctx.onSent?.invoke()
                    callbacks.onSendPrompt(ctx.draftPrefix, clip)
                }
            }
            return
        }
        state.update { it.copy(isPttLatched = false) }
        voice.stopListening()
    }

    fun cancelPushToTalk() {
        cancelAutoRelisten()
        if (state.value.isRecordingAudioClip) {
            val recToken = activeAudioToken.also { activeAudioToken = null }
            audioRecorder.cancel(recToken)
            pttAudioContext = null
            state.update { it.copy(isRecordingAudioClip = false, isPttLatched = false) }
            return
        }
        state.update { it.copy(isListening = false, isPttLatched = false, partialTranscript = "", voiceRmsDb = 0f) }
        voice.cancelListening()
    }

    fun release() {
        cancelAutoRelisten()
        drivingMode.release()
        activeAudioToken = null
        pttAudioContext = null
        audioRecorder.cancel()
    }

    private fun muteCurrentTurn() {
        speechSuppression = SpeechSuppression(turnGen = callbacks.currentTurnGen(), finalized = false)
    }

    private fun markSuppressedTurnFinalized() {
        val curGen = callbacks.currentTurnGen()
        val existing = speechSuppression
        if (existing != null && existing.turnGen == curGen && !existing.finalized) {
            speechSuppression = existing.copy(finalized = true)
        }
    }

    private fun isTurnSpeechSuppressed(): Boolean = speechSuppression?.turnGen == callbacks.currentTurnGen()

    private fun isAppResumedInForeground(): Boolean = TurnActionBridge.isAppInForeground && !appPaused

    private fun hasRecordAudioPermission(): Boolean =
        ContextCompat.checkSelfPermission(
            application,
            Manifest.permission.RECORD_AUDIO,
        ) == PackageManager.PERMISSION_GRANTED

    private fun handleMissingRecordAudioPermission() {
        if (state.value.isDrivingMode) {
            drivingMode.exit()
        }
        state.update {
            it.copy(
                bannerMessage = "Microphone permission required",
                isListening = false,
                isPttLatched = false,
            )
        }
    }

    private fun isPttContextActive(ctx: PttSessionContext): Boolean =
        state.value.isConnected &&
            ctx.matches(state.value.sessionId, callbacks.currentEpoch(), callbacks.currentSelectGen())
}
