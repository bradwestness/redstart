package cc.westness.redstart

import android.Manifest
import android.app.Application
import android.content.pm.PackageManager
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

internal data class VoiceSessionCallbacks(
    val currentEpoch: () -> Long,
    val currentSelectGen: () -> Long,
    val onSendPrompt: (String, RecordedAudioClip?) -> Unit,
    val onUpdateDraft: (String) -> Unit,
    val onCancelActiveTurn: () -> Unit,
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
                val hasMic = ContextCompat.checkSelfPermission(
                    application,
                    Manifest.permission.RECORD_AUDIO,
                ) == PackageManager.PERMISSION_GRANTED
                if (hasMic && s.isConnected && s.sessionId != null) {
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
            state.update { it.copy(speakingItemId = itemId) }
            voice.speakFullText(body)
        }
    }

    fun stopSpeaking() {
        voice.stopSpeaking()
        state.update { it.copy(speakingItemId = null) }
    }

    fun stopActiveVoice() {
        stopSpeaking()
        cancelPushToTalk()
    }

    fun startPushToTalk(
        draftPrefix: String = "",
        allowRawAudio: Boolean = true,
        continuousUntilStopped: Boolean = true,
        onSent: () -> Unit = {},
    ) {
        val s = state.value
        if (s.sessionId == null || !s.isConnected) return
        val pttCtx = PttSessionContext(s.sessionId, callbacks.currentEpoch(), callbacks.currentSelectGen(), draftPrefix, onSent)
        if (allowRawAudio && s.rawAudioPromptsEnabled && s.agentCapabilities?.audioPrompt == true) {
            voice.stopSpeaking()
            val recToken = audioRecorder.start()
            if (recToken != null) {
                activeAudioToken = recToken
                pttAudioContext = pttCtx
                state.update { it.copy(isRecordingAudioClip = true, isPttLatched = false, speakingItemId = null) }
                return
            }
        }
        state.update { it.copy(isListening = true, isPttLatched = false) }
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
                state.update { it.copy(bannerMessage = errMsg, isListening = false, isPttLatched = false) }
            },
            continuousUntilStopped = continuousUntilStopped,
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
        if (state.value.isRecordingAudioClip) {
            val recToken = activeAudioToken.also { activeAudioToken = null }
            audioRecorder.cancel(recToken)
            pttAudioContext = null
            state.update { it.copy(isRecordingAudioClip = false, isPttLatched = false) }
            return
        }
        state.update { it.copy(isPttLatched = false) }
        voice.cancelListening()
    }

    fun release() {
        activeAudioToken = null
        pttAudioContext = null
        audioRecorder.cancel()
    }

    private fun isPttContextActive(ctx: PttSessionContext): Boolean =
        ctx.matches(state.value.sessionId, callbacks.currentEpoch(), callbacks.currentSelectGen())
}
