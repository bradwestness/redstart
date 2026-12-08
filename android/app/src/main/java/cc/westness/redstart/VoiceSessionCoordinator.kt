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
import uniffi.redstart_core.PermissionOption
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

private const val AUTO_RELISTEN_DELAY_MS = 350L

internal data class VoiceSessionCallbacks(
    val currentEpoch: () -> Long,
    val currentSelectGen: () -> Long,
    val currentTurnGen: () -> Long = { 0L },
    val onSendPrompt: (String, RecordedAudioClip?) -> Unit,
    val onUpdateDraft: (String) -> Unit,
    val onCancelActiveTurn: () -> Unit,
    val onResolvePermission: (ULong, PermissionOption?, Map<String, String>) -> Unit = { _, _, _ -> },
    val onResolveElicitation: (String, String, String?) -> Unit = { _, _, _ -> },
    val onDrivingModeExited: () -> Unit = {},
)

private data class SpeechSuppression(val turnGen: Long, val finalized: Boolean = false)

/**
 * Coordinates Push-to-Talk speech recognition, raw audio clip capture, TTS playback, Driving Mode v2
 * earcons/barge-in/spoken elicitations, and Bluetooth media-button routing.
 */
internal class VoiceSessionCoordinator(
    private val application: Application,
    private val scope: CoroutineScope,
    private val state: MutableStateFlow<RedstartUiState>,
    private val voice: VoiceController,
    private val audioRecorder: AudioClipRecorder,
    private val callbacks: VoiceSessionCallbacks,
    earcons: DrivingEarconSink = DrivingEarconPlayer(application),
    bargeInMonitor: DrivingBargeInController = DrivingBargeInMonitor(application),
) {
    private var pttAudioContext: PttSessionContext? = null
    @Volatile private var activeAudioToken: Long? = null
    @Volatile private var speechSuppression: SpeechSuppression? = null
    @Volatile private var appPaused: Boolean = false
    private val relistenLock = Any()
    private var autoRelistenJob: Job? = null
    private val listeningGen = AtomicLong(0L)
    private val speechCancelPending = AtomicInteger(0)
    private val audioClipStopPending = AtomicInteger(0)
    private val drivingMode = DrivingModeCoordinator(
        state = state,
        callbacks = DrivingModeCallbacks(
            onStartListening = ::startDrivingListening,
            onStopListening = ::stopPushToTalk,
            onCancelListening = ::cancelPushToTalk,
            onStopSpeaking = { stopSpeaking() },
            onCancelTurn = callbacks.onCancelActiveTurn,
            onInterruptSpeakingAndListen = { drivingV2.runListeningHandoff { stopSpeaking(); startDrivingListening() } },
        ),
    )
    private val drivingV2 = DrivingModeV2Engine(
        state = state,
        earcons = earcons,
        bargeIn = bargeInMonitor,
        callbacks = DrivingModeV2Callbacks(
            isAppInForeground = ::isAppResumedInForeground,
            hasRecordAudioPermission = ::hasRecordAudioPermission,
            hasActiveSpeech = voice::hasActiveSpeech,
            isSpeechCancelPending = { speechCancelPending.get() > 0 || audioClipStopPending.get() > 0 },
            onStartListening = ::startDrivingListening,
            onCancelListening = ::cancelPushToTalk,
            onStopSpeaking = { stopSpeaking() },
            onStopElicitationSpeech = { stopSpeaking(muteGeneratingTurn = false) },
            onSpeakElicitation = { prompt -> voice.speakFullText(prompt) },
            onCancelTurn = callbacks.onCancelActiveTurn,
            onResolvePermission = callbacks.onResolvePermission,
            onResolveElicitation = callbacks.onResolveElicitation,
            onScheduleRelistenForElicitation = { scheduleAutoRelistenIfEligible(allowForVoiceElicitation = true) },
        ),
    )

    init { voice.onSpeechPlaybackStarted = drivingV2::onSpeechPlaybackStarted }

    fun enterDrivingMode(): Boolean {
        if (!hasRecordAudioPermission()) {
            handleMissingRecordAudioPermission()
            return false
        }
        val entered = drivingMode.enter()
        if (entered) {
            clearTurnSpeechSuppression()
            drivingV2.onEnterDrivingMode()
        }
        return entered
    }

    fun exitDrivingMode() { drivingMode.exit(); drivingV2.onExitDrivingMode(); callbacks.onDrivingModeExited() }

    fun toggleDrivingModePause() {
        drivingMode.togglePause()
        val paused = state.value.drivingModePaused
        if (paused) cancelAutoRelisten()
        drivingV2.onPauseChanged(paused)
    }

    fun onDrivingModeTap(allowCancelTurn: Boolean) {
        if (shouldDeferDrivingModeMic(state.value)) return
        drivingMode.handleTap(allowCancelTurn)
    }

    fun syncDrivingModeState(
        checkInteractiveItems: Boolean = false,
        clearSpeechSuppression: Boolean = false,
        resetInteractiveAnnouncement: Boolean = false,
    ) {
        if (clearSpeechSuppression) clearTurnSpeechSuppression()
        if (resetInteractiveAnnouncement) drivingV2.clearAnnouncedInteractiveItem()
        if (checkInteractiveItems) drivingV2.onInteractiveItemsChanged(state.value.items, state.value.sessionId)
        else drivingV2.syncBargeInState()
    }

    fun onAppLifecycleChanged(paused: Boolean, backgrounded: Boolean = false) {
        appPaused = paused
        drivingV2.onAppLifecycleChanged(paused)
        if (!paused) return
        val s = state.value
        val shouldCancelMic = if (backgrounded) {
            s.isDrivingMode || s.isListening || s.isRecordingAudioClip
        } else {
            s.isDrivingMode || (s.isListening && !s.isPttLatched)
        }
        if (shouldCancelMic) cancelPushToTalk() else cancelAutoRelisten()
    }

    fun onSyncedActiveTurnState(wasGenerating: Boolean, isGenerating: Boolean) {
        if ((!wasGenerating && isGenerating) || (!isGenerating && hasUnresolvedInteractiveItem(state.value.items))) {
            onIncomingTurnActivity(wasGenerating = false)
        } else if (wasGenerating && !isGenerating) {
            resumeDrivingModeListeningIfEligible()
        }
        drivingV2.onInteractiveItemsChanged(state.value.items, state.value.sessionId)
    }

    fun resumeDrivingModeListeningIfEligible() {
        if (state.value.isDrivingMode) {
            val allowElicitation = drivingV2.shouldAutoRelistenForVoiceElicitation(state.value.items)
            scheduleAutoRelistenIfEligible(allowForVoiceElicitation = allowElicitation)
        }
    }

    private fun cancelAutoRelisten() {
        synchronized(relistenLock) {
            autoRelistenJob?.cancel()
            autoRelistenJob = null
        }
    }

    fun onTurnStarted() {
        clearTurnSpeechSuppression()
        if (state.value.isListening || state.value.isRecordingAudioClip) cancelPushToTalk() else cancelAutoRelisten()
        voice.stopSpeaking()
        clearSpeakingUiState()
        drivingV2.onTurnStarted()
    }

    fun clearTurnSpeechSuppression() { speechSuppression = null }

    fun onIncomingTurnActivity(wasGenerating: Boolean) {
        if (wasGenerating) return
        val existing = speechSuppression
        if (existing != null && existing.finalized && existing.turnGen == callbacks.currentTurnGen()) speechSuppression = null
        cancelAutoRelisten()
        val s = state.value
        if (s.isDrivingMode && s.isListening && s.partialTranscript.isBlank()) cancelPushToTalk()
        drivingV2.syncBargeInState()
    }

    fun appendResponseChunk(chunk: String) {
        val s = state.value
        if (!s.isGenerating || !s.voiceRepliesEnabled || s.isListening || s.isRecordingAudioClip || isTurnSpeechSuppressed()) return
        voice.appendResponseChunk(chunk)
    }

    fun onSpeechDrained() {
        val stillSpeaking = voice.state.value.isSpeaking
        state.update { it.copy(speakingItemId = null, isSpeaking = stillSpeaking) }
        val elicitationRelisten = !stillSpeaking && drivingV2.onSpeechDrained()
        if (!stillSpeaking && (elicitationRelisten || !isTurnSpeechSuppressed())) {
            scheduleAutoRelistenIfEligible(allowForVoiceElicitation = elicitationRelisten)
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
            clearSpeakingUiState()
            drivingV2.syncBargeInState()
            return
        }
        if (s.voiceRepliesEnabled) voice.flushResponseSpeech()
        if (allowAutoRelisten && !voice.hasActiveSpeech()) {
            if (!voice.state.value.isSpeaking && state.value.isSpeaking) clearSpeakingUiState()
            scheduleAutoRelistenIfEligible()
        }
        drivingV2.syncBargeInState()
    }

    private fun scheduleAutoRelistenIfEligible(allowForVoiceElicitation: Boolean = false) {
        if (!canAutoRelistenAfterSpeech(state.value, isAppResumedInForeground(), allowForVoiceElicitation)) {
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
            if (voice.hasActiveSpeech() || !canAutoRelistenAfterSpeech(state.value, isAppResumedInForeground(), allowForVoiceElicitation)) {
                return
            }
            var launched: Job? = null
            launched = scope.launch {
                delay(AUTO_RELISTEN_DELAY_MS)
                val stillCurrent = synchronized(relistenLock) {
                    (autoRelistenJob === launched).also { if (it) autoRelistenJob = null }
                }
                val allowNow = allowForVoiceElicitation && drivingV2.shouldAutoRelistenForVoiceElicitation(state.value.items)
                if (stillCurrent &&
                    !voice.hasActiveSpeech() &&
                    canAutoRelistenAfterSpeech(state.value, isAppResumedInForeground(), allowNow)
                ) {
                    startPushToTalk(allowRawAudio = false, continuousUntilStopped = false, keepListeningOnSilence = state.value.isDrivingMode, utterancePauseGraceMs = drivingUtterancePauseGraceMs(state.value))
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
            MediaButtonAction.START_LISTENING -> startMediaButtonListening(s, mediaButton)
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
        if (s.speakingItemId != null) state.update { it.copy(speakingItemId = null) }
        voice.speakFullText(text)
        if (!voice.hasActiveSpeech()) resumeDrivingModeListeningIfEligible()
    }

    fun stopSpeaking(muteGeneratingTurn: Boolean = true) {
        if (muteGeneratingTurn && state.value.isGenerating) muteCurrentTurn()
        cancelAutoRelisten()
        voice.stopSpeaking()
        clearSpeakingUiState()
        drivingV2.syncBargeInState()
    }

    fun stopActiveVoice() {
        clearTurnSpeechSuppression()
        cancelAutoRelisten()
        voice.stopSpeaking()
        clearSpeakingUiState()
        cancelPushToTalk()
        drivingV2.onSessionContextReset()
    }

    fun startPushToTalk(
        draftPrefix: String = "",
        allowRawAudio: Boolean = true,
        continuousUntilStopped: Boolean = true,
        onSent: () -> Unit = {},
        keepListeningOnSilence: Boolean = false,
        utterancePauseGraceMs: Long = 0L,
    ) {
        cancelAutoRelisten()
        val s = state.value
        if (!canStartVoiceSession(s) || shouldDeferDrivingModeMic(s)) return
        if (!hasRecordAudioPermission()) {
            handleMissingRecordAudioPermission()
            return
        }
        if (s.isGenerating) muteCurrentTurn()
        val effectiveAllowRawAudio = allowRawAudio && !s.isDrivingMode
        val pttCtx = PttSessionContext(s.sessionId, callbacks.currentEpoch(), callbacks.currentSelectGen(), draftPrefix, onSent)
        drivingV2.runListeningHandoff {
            voice.stopSpeaking()
            drivingV2.prepareForListening()
            if (tryStartRawAudioCapture(s, pttCtx, effectiveAllowRawAudio)) return@runListeningHandoff
            val myListenGen = listeningGen.incrementAndGet()
            state.update { it.copy(isListening = true, isPttLatched = false, isSpeaking = false, speakingItemId = null) }
            voice.startListening(
                onFinalResult = { spoken -> handleSpeechFinalResult(myListenGen, pttCtx, spoken) },
                onError = { errMsg -> handleSpeechError(myListenGen, pttCtx, errMsg) },
                continuousUntilStopped = continuousUntilStopped,
                keepListeningOnSilence = keepListeningOnSilence,
                canRestart = ::isAppResumedInForeground,
                onAborted = { reconcileListeningStopped(expectedListenGen = myListenGen) },
                utterancePauseGraceMs = utterancePauseGraceMs,
            )
        }
    }

    private fun startMediaButtonListening(s: RedstartUiState, mediaButton: MediaButtonController) {
        if (shouldDeferDrivingModeMic(s)) return
        if (hasRecordAudioPermission() && canStartVoiceSession(s)) {
            if (s.isDrivingMode) startDrivingListening() else startPushToTalk()
            mediaButton.updateState(isActive = true)
        }
    }

    private fun tryStartRawAudioCapture(s: RedstartUiState, pttCtx: PttSessionContext, allowRawAudio: Boolean): Boolean {
        if (!allowRawAudio || !s.rawAudioPromptsEnabled || s.agentCapabilities?.audioPrompt != true) return false
        val recToken = audioRecorder.start() ?: return false
        activeAudioToken = recToken
        pttAudioContext = pttCtx
        state.update { it.copy(isRecordingAudioClip = true, isPttLatched = false, isSpeaking = false, speakingItemId = null) }
        return true
    }

    private fun handleSpeechFinalResult(myListenGen: Long, pttCtx: PttSessionContext, spoken: String) {
        if (myListenGen != listeningGen.get() || !isPttContextActive(pttCtx)) return
        state.update { it.copy(isListening = false, isPttLatched = false, partialTranscript = "", voiceRmsDb = 0f) }
        if (drivingV2.tryConsumeSpokenAnswer(spoken, state.value.items)) return
        val combined = pttCtx.combineTranscript(spoken)
        if (state.value.pttAutoSendEnabled) {
            drivingV2.onPromptDispatched()
            pttCtx.onSent?.invoke()
            callbacks.onSendPrompt(combined, null)
        } else {
            callbacks.onUpdateDraft(combined)
            drivingV2.syncBargeInState()
        }
    }

    private fun handleSpeechError(myListenGen: Long, pttCtx: PttSessionContext, errMsg: String) {
        if (myListenGen != listeningGen.get() || !isPttContextActive(pttCtx)) return
        if (errMsg == "Microphone permission required" && state.value.isDrivingMode) exitDrivingMode()
        state.update { it.copy(bannerMessage = errMsg, isListening = false, isPttLatched = false) }
        drivingV2.syncBargeInState()
    }

    fun latchPushToTalk() {
        state.update { if (it.isListening || it.isRecordingAudioClip) it.copy(isPttLatched = true) else it }
    }

    fun stopPushToTalk() {
        if (state.value.isRecordingAudioClip) {
            val ctx = pttAudioContext.also { pttAudioContext = null }
            val recToken = activeAudioToken.also { activeAudioToken = null }
            audioClipStopPending.incrementAndGet()
            state.update { it.copy(isRecordingAudioClip = false, isPttLatched = false) }
            scope.launch(Dispatchers.IO) {
                val clip = try { audioRecorder.stop(recToken) } finally {
                    audioClipStopPending.decrementAndGet()
                    drivingV2.syncBargeInState()
                } ?: return@launch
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
        listeningGen.incrementAndGet()
        cancelAutoRelisten()
        if (state.value.isRecordingAudioClip) {
            val recToken = activeAudioToken.also { activeAudioToken = null }
            audioRecorder.cancel(recToken)
            pttAudioContext = null
            state.update { it.copy(isRecordingAudioClip = false, isPttLatched = false) }
            drivingV2.syncBargeInState()
            return
        }
        state.update { it.copy(isListening = false, isPttLatched = false, partialTranscript = "", voiceRmsDb = 0f) }
        speechCancelPending.incrementAndGet()
        voice.cancelListening {
            speechCancelPending.decrementAndGet()
            reconcileListeningStopped()
        }
    }

    fun release() {
        cancelAutoRelisten()
        drivingV2.release()
        drivingMode.release()
        activeAudioToken = null
        pttAudioContext = null
        audioRecorder.cancel()
    }

    private fun muteCurrentTurn() { speechSuppression = SpeechSuppression(turnGen = callbacks.currentTurnGen()) }

    private fun markSuppressedTurnFinalized() {
        val existing = speechSuppression
        if (existing != null && existing.turnGen == callbacks.currentTurnGen() && !existing.finalized) {
            speechSuppression = existing.copy(finalized = true)
        }
    }

    private fun isTurnSpeechSuppressed(): Boolean = speechSuppression?.turnGen == callbacks.currentTurnGen()
    private fun isAppResumedInForeground(): Boolean = TurnActionBridge.isAppInForeground && !appPaused

    private fun shouldDeferDrivingModeMic(s: RedstartUiState): Boolean = s.isDrivingMode &&
        (!isAppResumedInForeground() || drivingV2.blockIfScreenOnly(s.items, s.sessionId) || drivingV2.announceUnannouncedInteractiveIfNeeded())

    private fun reconcileListeningStopped(expectedListenGen: Long? = null) {
        if (expectedListenGen != null && expectedListenGen != listeningGen.get()) return
        if (!voice.state.value.isListening && state.value.isListening) {
            state.update { it.copy(isListening = false, isPttLatched = false, partialTranscript = "", voiceRmsDb = 0f) }
        }
        drivingV2.syncBargeInState()
    }

    private fun clearSpeakingUiState() {
        if (state.value.isSpeaking || state.value.speakingItemId != null) state.update { it.copy(isSpeaking = false, speakingItemId = null) }
    }

    private fun hasRecordAudioPermission(): Boolean =
        ContextCompat.checkSelfPermission(application, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    private fun startDrivingListening() = startPushToTalk(allowRawAudio = false, continuousUntilStopped = false, keepListeningOnSilence = true, utterancePauseGraceMs = drivingUtterancePauseGraceMs(state.value))

    private fun handleMissingRecordAudioPermission() {
        if (state.value.isDrivingMode) exitDrivingMode()
        state.update { it.copy(bannerMessage = "Microphone permission required", isListening = false, isPttLatched = false) }
    }

    private fun isPttContextActive(ctx: PttSessionContext): Boolean =
        state.value.isConnected && ctx.matches(state.value.sessionId, callbacks.currentEpoch(), callbacks.currentSelectGen())
}
