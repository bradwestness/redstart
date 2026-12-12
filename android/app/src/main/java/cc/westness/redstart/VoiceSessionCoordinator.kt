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
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

private const val AUTO_RELISTEN_DELAY_MS = 350L

private data class SpeechSuppression(val turnGen: Long, val finalized: Boolean = false)

/**
 * Coordinates Push-to-Talk speech recognition, raw audio clip capture, TTS playback, Hands-Free
 * Mode v2 earcons/barge-in/spoken elicitations, audio focus, and Bluetooth media-button routing.
 */
internal class VoiceSessionCoordinator(
    private val application: Application,
    private val scope: CoroutineScope,
    private val state: MutableStateFlow<RedstartUiState>,
    private val voice: VoiceController,
    private val audioRecorder: AudioClipRecorder,
    private val callbacks: VoiceSessionCallbacks,
    earcons: HandsFreeEarconSink = HandsFreeEarconPlayer(application),
    bargeInMonitor: HandsFreeBargeInController = HandsFreeBargeInMonitor(application),
    private val audioFocus: VoiceAudioFocusManager = VoiceAudioFocusManager(application),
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
    private val handsFreeMode = HandsFreeModeCoordinator(
        state = state,
        callbacks = HandsFreeModeCallbacks(
            onStartListening = ::startHandsFreeListening,
            onStopListening = ::stopPushToTalk,
            onCancelListening = ::cancelPushToTalk,
            onStopSpeaking = { stopSpeaking() },
            onCancelTurn = callbacks.onCancelActiveTurn,
            onInterruptSpeakingAndListen = { handsFreeV2.runListeningHandoff { stopSpeaking(); startHandsFreeListening() } },
        ),
    )
    private val handsFreeV2 = HandsFreeModeV2Engine(
        state = state,
        earcons = earcons,
        bargeIn = bargeInMonitor,
        callbacks = HandsFreeModeV2Callbacks(
            isAppInForeground = ::isAppResumedInForeground,
            hasRecordAudioPermission = ::hasRecordAudioPermission,
            hasActiveSpeech = voice::hasActiveSpeech,
            isSpeechCancelPending = { speechCancelPending.get() > 0 || audioClipStopPending.get() > 0 },
            onStartListening = ::startHandsFreeListening,
            onCancelListening = ::cancelPushToTalk,
            onStopSpeaking = { stopSpeaking() },
            onStopElicitationSpeech = { stopSpeaking(muteGeneratingTurn = false) },
            onSpeakElicitation = { prompt -> voice.speakFullText(prompt); if (voice.hasActiveSpeech()) audioFocus.acquireTransientDuckFocus(TransientVoiceSource.TTS) },
            onCancelTurn = callbacks.onCancelActiveTurn,
            onResolvePermission = callbacks.onResolvePermission,
            onResolveElicitation = callbacks.onResolveElicitation,
            onScheduleRelistenForElicitation = { scheduleAutoRelistenIfEligible(allowForVoiceElicitation = true) },
        ),
    )

    init {
        voice.onSpeechPlaybackStarted = handsFreeV2::onSpeechPlaybackStarted
        audioFocus.onFocusLost = ::handleAudioFocusLost
        audioFocus.shouldIgnoreTransientLoss = { state.value.isListening || state.value.isRecordingAudioClip || speechCancelPending.get() > 0 }
    }

    fun enterHandsFreeMode(): Boolean {
        if (!hasRecordAudioPermission()) { handleMissingRecordAudioPermission(); return false }
        val entered = handsFreeMode.enter()
        if (entered) {
            audioFocus.acquireSessionFocus()
            clearTurnSpeechSuppression()
            handsFreeV2.onEnterHandsFreeMode()
        }
        return entered
    }

    fun exitHandsFreeMode() { handsFreeMode.exit(); handsFreeV2.onExitHandsFreeMode(); audioFocus.abandonSessionFocus(); callbacks.onHandsFreeModeExited() }

    fun toggleHandsFreeModePause() {
        handsFreeMode.togglePause()
        val s = state.value
        if (s.handsFreeModePaused) { cancelAutoRelisten(); audioFocus.abandonSessionFocus() }
        else if (s.isHandsFreeMode) audioFocus.acquireSessionFocus()
        handsFreeV2.onPauseChanged(s.handsFreeModePaused)
    }

    fun onHandsFreeModeTap(allowCancelTurn: Boolean) {
        if (shouldDeferHandsFreeModeMic(state.value)) return
        handsFreeMode.handleTap(allowCancelTurn)
    }

    fun syncHandsFreeModeState(
        checkInteractiveItems: Boolean = false,
        clearSpeechSuppression: Boolean = false,
        resetInteractiveAnnouncement: Boolean = false,
    ) {
        if (clearSpeechSuppression) clearTurnSpeechSuppression()
        if (resetInteractiveAnnouncement) handsFreeV2.clearAnnouncedInteractiveItem()
        if (checkInteractiveItems) handsFreeV2.onInteractiveItemsChanged(state.value.items, state.value.sessionId)
        else handsFreeV2.syncBargeInState()
        syncTransientAudioFocus()
    }

    fun onAppLifecycleChanged(paused: Boolean, backgrounded: Boolean = false) {
        appPaused = paused
        handsFreeV2.onAppLifecycleChanged(paused)
        val s = state.value
        if (!paused) {
            if (s.isHandsFreeMode && !s.handsFreeModePaused) audioFocus.acquireSessionFocus()
            return
        }
        val shouldCancelMic = if (backgrounded) s.isHandsFreeMode || s.isListening || s.isRecordingAudioClip
        else s.isHandsFreeMode || (s.isListening && !s.isPttLatched)
        if (shouldCancelMic) cancelPushToTalk() else cancelAutoRelisten()
        if (backgrounded) audioFocus.abandonSessionFocus()
        syncTransientAudioFocus()
    }

    fun onSyncedActiveTurnState(wasGenerating: Boolean, isGenerating: Boolean) {
        if ((!wasGenerating && isGenerating) || (!isGenerating && hasUnresolvedInteractiveItem(state.value.items))) {
            onIncomingTurnActivity(wasGenerating = false)
        } else if (wasGenerating && !isGenerating) {
            resumeHandsFreeModeListeningIfEligible()
        }
        handsFreeV2.onInteractiveItemsChanged(state.value.items, state.value.sessionId)
    }

    fun resumeHandsFreeModeListeningIfEligible() {
        if (state.value.isHandsFreeMode) {
            val allowElicitation = handsFreeV2.shouldAutoRelistenForVoiceElicitation(state.value.items)
            scheduleAutoRelistenIfEligible(allowForVoiceElicitation = allowElicitation)
        }
    }
    private fun cancelAutoRelisten() = synchronized(relistenLock) { autoRelistenJob?.cancel(); autoRelistenJob = null }

    fun onTurnStarted() {
        clearTurnSpeechSuppression()
        if (state.value.isListening || state.value.isRecordingAudioClip) cancelPushToTalk() else cancelAutoRelisten()
        voice.stopSpeaking()
        clearSpeakingUiState()
        handsFreeV2.onTurnStarted()
        syncTransientAudioFocus()
    }

    fun clearTurnSpeechSuppression() { speechSuppression = null }

    fun onIncomingTurnActivity(wasGenerating: Boolean) {
        if (wasGenerating) return
        val existing = speechSuppression
        if (existing != null && existing.finalized && existing.turnGen == callbacks.currentTurnGen()) speechSuppression = null
        cancelAutoRelisten()
        val s = state.value
        if (s.isHandsFreeMode && s.isListening && s.partialTranscript.isBlank()) cancelPushToTalk()
        handsFreeV2.syncBargeInState()
    }

    fun appendResponseChunk(chunk: String) {
        val s = state.value
        if (!s.isGenerating || !s.voiceRepliesEnabled || s.isListening || s.isRecordingAudioClip || isTurnSpeechSuppressed()) return
        voice.appendResponseChunk(chunk)
        if (voice.hasActiveSpeech()) audioFocus.acquireTransientDuckFocus(TransientVoiceSource.TTS)
    }

    fun onSpeechDrained() {
        val stillSpeaking = voice.state.value.isSpeaking
        state.update { it.copy(speakingItemId = null, isSpeaking = stillSpeaking) }
        if (!stillSpeaking) syncTransientAudioFocus()
        val elicitationRelisten = !stillSpeaking && handsFreeV2.onSpeechDrained()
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
            handsFreeV2.syncBargeInState()
            syncTransientAudioFocus()
            return
        }
        if (s.voiceRepliesEnabled) {
            voice.flushResponseSpeech()
            if (voice.hasActiveSpeech()) audioFocus.acquireTransientDuckFocus(TransientVoiceSource.TTS)
        }
        if (allowAutoRelisten && !voice.hasActiveSpeech()) {
            if (!voice.state.value.isSpeaking && state.value.isSpeaking) clearSpeakingUiState()
            scheduleAutoRelistenIfEligible()
        }
        handsFreeV2.syncBargeInState()
        syncTransientAudioFocus()
    }

    private fun scheduleAutoRelistenIfEligible(allowForVoiceElicitation: Boolean = false) {
        if (!canAutoRelistenAfterSpeech(state.value, isAppResumedInForeground(), allowForVoiceElicitation)) {
            cancelAutoRelisten(); return
        }
        if (!hasRecordAudioPermission()) {
            cancelAutoRelisten()
            if (state.value.isHandsFreeMode) handleMissingRecordAudioPermission()
            return
        }
        synchronized(relistenLock) {
            autoRelistenJob?.cancel(); autoRelistenJob = null
            if (voice.hasActiveSpeech() || !canAutoRelistenAfterSpeech(state.value, isAppResumedInForeground(), allowForVoiceElicitation)) return
            var launched: Job? = null
            launched = scope.launch {
                delay(AUTO_RELISTEN_DELAY_MS)
                val stillCurrent = synchronized(relistenLock) { (autoRelistenJob === launched).also { if (it) autoRelistenJob = null } }
                val allowNow = allowForVoiceElicitation && handsFreeV2.shouldAutoRelistenForVoiceElicitation(state.value.items)
                if (stillCurrent && !voice.hasActiveSpeech() && canAutoRelistenAfterSpeech(state.value, isAppResumedInForeground(), allowNow)) {
                    startPushToTalk(allowRawAudio = false, continuousUntilStopped = false, keepListeningOnSilence = state.value.isHandsFreeMode, utterancePauseGraceMs = handsFreeUtterancePauseGraceMs(state.value))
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
            MediaButtonAction.INTERRUPT_SPEAKING -> { stopSpeaking(); mediaButton.updateState(isActive = false) }
            MediaButtonAction.STOP_LISTENING -> { stopPushToTalk(); mediaButton.updateState(isActive = false) }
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
            if (voice.hasActiveSpeech()) audioFocus.acquireTransientDuckFocus(TransientVoiceSource.TTS)
        }
    }

    fun speakPhoneAnnouncement(text: String) {
        if (text.isBlank()) return
        val s = state.value
        if (s.isHandsFreeMode && s.isListening && s.partialTranscript.isBlank()) cancelPushToTalk()
        else if (s.isListening || s.isRecordingAudioClip) return
        else cancelAutoRelisten()
        if (!s.isGenerating) clearTurnSpeechSuppression()
        if (s.speakingItemId != null) state.update { it.copy(speakingItemId = null) }
        voice.speakFullText(text)
        if (voice.hasActiveSpeech()) audioFocus.acquireTransientDuckFocus(TransientVoiceSource.TTS)
        else resumeHandsFreeModeListeningIfEligible()
    }

    fun stopSpeaking(muteGeneratingTurn: Boolean = true) {
        if (muteGeneratingTurn && state.value.isGenerating) muteCurrentTurn()
        cancelAutoRelisten()
        voice.stopSpeaking()
        clearSpeakingUiState()
        handsFreeV2.syncBargeInState()
        syncTransientAudioFocus()
    }

    fun stopActiveVoice() {
        clearTurnSpeechSuppression()
        cancelAutoRelisten()
        voice.stopSpeaking()
        clearSpeakingUiState()
        cancelPushToTalk()
        handsFreeV2.onSessionContextReset()
        syncTransientAudioFocus()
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
        if (!canStartVoiceSession(s) || shouldDeferHandsFreeModeMic(s)) return
        if (!hasRecordAudioPermission()) { handleMissingRecordAudioPermission(); return }
        if (s.isGenerating) muteCurrentTurn()
        val effectiveAllowRawAudio = allowRawAudio && !s.isHandsFreeMode
        val pttCtx = PttSessionContext(s.sessionId, callbacks.currentEpoch(), callbacks.currentSelectGen(), draftPrefix, onSent)
        handsFreeV2.runListeningHandoff {
            if (s.isHandsFreeMode && !s.handsFreeModePaused) audioFocus.acquireSessionFocus()
            else audioFocus.acquireTransientDuckFocus(TransientVoiceSource.PTT)
            voice.stopSpeaking()
            audioFocus.abandonTransientDuckFocus(TransientVoiceSource.TTS)
            handsFreeV2.prepareForListening()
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
        if (shouldDeferHandsFreeModeMic(s)) return
        if (hasRecordAudioPermission() && canStartVoiceSession(s)) {
            if (s.isHandsFreeMode) startHandsFreeListening() else startPushToTalk()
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
        syncTransientAudioFocus()
        if (handsFreeV2.tryConsumeSpokenAnswer(spoken, state.value.items)) return
        val combined = pttCtx.combineTranscript(spoken)
        if (state.value.pttAutoSendEnabled) {
            handsFreeV2.onPromptDispatched()
            pttCtx.onSent?.invoke()
            callbacks.onSendPrompt(combined, null)
        } else {
            callbacks.onUpdateDraft(combined)
            handsFreeV2.syncBargeInState()
        }
    }

    private fun handleSpeechError(myListenGen: Long, pttCtx: PttSessionContext, errMsg: String) {
        if (myListenGen != listeningGen.get() || !isPttContextActive(pttCtx)) return
        if (errMsg == "Microphone permission required" && state.value.isHandsFreeMode) exitHandsFreeMode()
        state.update { it.withBanner(errMsg).copy(isListening = false, isPttLatched = false) }
        handsFreeV2.syncBargeInState()
        syncTransientAudioFocus()
    }

    fun latchPushToTalk() = state.update { if (it.isListening || it.isRecordingAudioClip) it.copy(isPttLatched = true) else it }

    fun stopPushToTalk() {
        if (state.value.isRecordingAudioClip) {
            val ctx = pttAudioContext.also { pttAudioContext = null }
            val recToken = activeAudioToken.also { activeAudioToken = null }
            audioClipStopPending.incrementAndGet()
            state.update { it.copy(isRecordingAudioClip = false, isPttLatched = false) }
            scope.launch(Dispatchers.IO) {
                val clip = try { audioRecorder.stop(recToken) } finally {
                    audioClipStopPending.decrementAndGet()
                    handsFreeV2.syncBargeInState()
                    syncTransientAudioFocus()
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
            handsFreeV2.syncBargeInState()
            syncTransientAudioFocus()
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
        cancelAutoRelisten(); handsFreeV2.release(); handsFreeMode.release(); audioFocus.release()
        activeAudioToken = null; pttAudioContext = null; audioRecorder.cancel()
    }

    private fun muteCurrentTurn() { speechSuppression = SpeechSuppression(turnGen = callbacks.currentTurnGen()) }
    private fun markSuppressedTurnFinalized() {
        val existing = speechSuppression
        if (existing != null && existing.turnGen == callbacks.currentTurnGen() && !existing.finalized) speechSuppression = existing.copy(finalized = true)
    }

    private fun isTurnSpeechSuppressed(): Boolean = speechSuppression?.turnGen == callbacks.currentTurnGen()
    private fun isAppResumedInForeground(): Boolean = TurnActionBridge.isAppInForeground && !appPaused

    private fun shouldDeferHandsFreeModeMic(s: RedstartUiState): Boolean = s.isHandsFreeMode &&
        (!isAppResumedInForeground() || handsFreeV2.blockIfScreenOnly(s.items, s.sessionId) || handsFreeV2.announceUnannouncedInteractiveIfNeeded())

    private fun reconcileListeningStopped(expectedListenGen: Long? = null) {
        if (expectedListenGen != null && expectedListenGen != listeningGen.get()) return
        if (!voice.state.value.isListening && state.value.isListening) {
            state.update { it.copy(isListening = false, isPttLatched = false, partialTranscript = "", voiceRmsDb = 0f) }
        }
        handsFreeV2.syncBargeInState()
        syncTransientAudioFocus()
    }

    private fun handleAudioFocusLost() {
        if (state.value.isHandsFreeMode && !state.value.handsFreeModePaused) toggleHandsFreeModePause()
        if (state.value.isSpeaking || voice.hasActiveSpeech()) stopSpeaking()
        if (state.value.isListening || state.value.isRecordingAudioClip) cancelPushToTalk()
    }

    private fun syncTransientAudioFocus() {
        val s = state.value
        if (!voice.hasActiveSpeech() && !s.isSpeaking) audioFocus.abandonTransientDuckFocus(TransientVoiceSource.TTS)
        if (!s.isListening && !s.isRecordingAudioClip) audioFocus.abandonTransientDuckFocus(TransientVoiceSource.PTT)
    }

    private fun clearSpeakingUiState() {
        if (state.value.isSpeaking || state.value.speakingItemId != null) state.update { it.copy(isSpeaking = false, speakingItemId = null) }
    }

    private fun hasRecordAudioPermission(): Boolean =
        ContextCompat.checkSelfPermission(application, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    private fun startHandsFreeListening() = startPushToTalk(allowRawAudio = false, continuousUntilStopped = false, keepListeningOnSilence = true, utterancePauseGraceMs = handsFreeUtterancePauseGraceMs(state.value))

    private fun handleMissingRecordAudioPermission() {
        if (state.value.isHandsFreeMode) exitHandsFreeMode()
        state.update { it.withBanner("Microphone permission required").copy(isListening = false, isPttLatched = false) }
    }

    private fun isPttContextActive(ctx: PttSessionContext): Boolean =
        state.value.isConnected && ctx.matches(state.value.sessionId, callbacks.currentEpoch(), callbacks.currentSelectGen())
    internal val debugVoice = DebugVoiceBridge(
        setVisualFn = { listening, speaking, rmsDb ->
            cancelAutoRelisten(); voice.cancelListening(); voice.stopSpeaking()
            state.update { it.clearBanner().copy(isListening = listening, isSpeaking = speaking, voiceRmsDb = rmsDb, handsFreeModePaused = false) }
        },
        injectTranscriptFn = { spoken ->
            state.update { it.clearBanner().copy(isListening = false, isPttLatched = false, partialTranscript = "", voiceRmsDb = 0f, handsFreeModePaused = false) }
            handsFreeV2.onInteractiveItemsChanged(state.value.items, state.value.sessionId)
            handsFreeV2.prepareForListening()
            if (!handsFreeV2.tryConsumeSpokenAnswer(spoken, state.value.items)) { handsFreeV2.onPromptDispatched(); callbacks.onSendPrompt(spoken, null) }
        },
    )
}
