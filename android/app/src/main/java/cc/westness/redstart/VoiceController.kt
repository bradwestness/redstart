package cc.westness.redstart

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

private const val MAX_PENDING_TTS_UTTERANCES = 64

data class VoiceUiState(
    val isListening: Boolean = false,
    val partialTranscript: String = "",
    val rmsDb: Float = 0f,
    val isSpeaking: Boolean = false,
    val availableVoices: List<TtsVoiceOption> = emptyList(),
)

class VoiceController(
    context: Context,
) {
    private val appContext = context.applicationContext
    private val mainHandler = Handler(Looper.getMainLooper())
    private val _state = MutableStateFlow(VoiceUiState())
    val state: StateFlow<VoiceUiState> = _state.asStateFlow()

    private val speechInput = SpeechInputController(context, mainHandler, _state)

    private var tts: TextToSpeech? = null
    private var ttsReady = false
    private var ttsFailed = false
    private var selectedVoiceName: String? = null
    private var speechRate: Float = 1.05f
    private var speechPitch: Float = 1.0f
    private val pendingUtterances = ArrayDeque<String>()
    private val utteranceCounter = AtomicInteger(1)
    private val activeUtterances = TtsUtteranceTracker()
    private val playbackStartedInBurst = AtomicBoolean(false)
    var onSpeechDrained: (() -> Unit)? = null
    var onSpeechPlaybackStarted: (() -> Unit)? = null

    // Streaming markdown-to-speech state (synchronized on ttsLock)
    private val ttsLock = Any()
    private val speechChunker = SpeechChunker()

    @Volatile
    private var released = false

    init {
        initTts()
    }

    fun configureTts(voiceName: String?, rate: Float, pitch: Float) {
        synchronized(ttsLock) {
            selectedVoiceName = voiceName
            speechRate = rate.coerceIn(0.6f, 2.0f)
            speechPitch = pitch.coerceIn(0.6f, 1.5f)
            if (ttsReady) applyTtsSettingsLocked()
        }
    }

    fun setVoice(voiceName: String?, preview: Boolean = true) {
        synchronized(ttsLock) {
            selectedVoiceName = voiceName
            if (ttsReady) applyTtsSettingsLocked()
        }
        if (preview) previewVoice()
    }

    fun setSpeechRate(rate: Float) {
        synchronized(ttsLock) {
            speechRate = rate.coerceIn(0.6f, 2.0f)
            if (ttsReady) tts?.setSpeechRate(speechRate)
        }
    }

    fun setSpeechPitch(pitch: Float) {
        synchronized(ttsLock) {
            speechPitch = pitch.coerceIn(0.6f, 1.5f)
            if (ttsReady) tts?.setPitch(speechPitch)
        }
    }

    fun previewVoice(sample: String = "Redstart is ready on your tailnet.") {
        stopSpeaking()
        synchronized(ttsLock) {
            val engine = tts ?: return
            if (!ttsReady) return
            val id = "redstart-tts-preview-${utteranceCounter.getAndIncrement()}"
            activeUtterances.register(id)
            _state.update { it.copy(isSpeaking = true) }
            val rc = engine.speak(sample, TextToSpeech.QUEUE_FLUSH, null, id)
            if (rc != TextToSpeech.SUCCESS && (activeUtterances.complete(id) || activeUtterances.isEmpty())) {
                playbackStartedInBurst.set(false)
                _state.update { it.copy(isSpeaking = false) }
            }
        }
    }

    private fun initTts() {
        var createdEngine: TextToSpeech? = null
        createdEngine = TextToSpeech(appContext) { status ->
            if (status != TextToSpeech.SUCCESS) {
                handleTtsInitFailure(createdEngine)
                return@TextToSpeech
            }
            handleTtsInitSuccess(createdEngine)
        }
        val shouldShutdown = synchronized(ttsLock) {
            if (released || ttsFailed) {
                if (tts === createdEngine) tts = null
                true
            } else {
                tts = createdEngine
                false
            }
        }
        if (shouldShutdown) {
            runCatching { createdEngine.shutdown() }
        }
    }

    private fun handleTtsInitFailure(createdEngine: TextToSpeech?) {
        var notifyDrained = false
        val engineToShutdown = synchronized(ttsLock) {
            ttsFailed = true
            ttsReady = false
            notifyDrained = !released && (pendingUtterances.isNotEmpty() || !activeUtterances.isEmpty())
            speechChunker.reset()
            pendingUtterances.clear()
            activeUtterances.clear()
            playbackStartedInBurst.set(false)
            val prev = createdEngine ?: tts
            if (tts === prev) tts = null
            prev
        }
        _state.update { it.copy(isSpeaking = false) }
        runCatching { engineToShutdown?.shutdown() }
        if (notifyDrained) {
            mainHandler.post { onSpeechDrained?.invoke() }
        }
    }

    private fun handleTtsInitSuccess(createdEngine: TextToSpeech?) {
        var engineToShutdown: TextToSpeech? = null
        val engine = synchronized(ttsLock) {
            if (released) {
                engineToShutdown = createdEngine
                null
            } else {
                tts = createdEngine
                createdEngine
            }
        }
        if (engine == null) {
            runCatching { engineToShutdown?.shutdown() }
            return
        }

        engine.language = Locale.getDefault()
        engine.setAudioAttributes(buildAssistantSpeechAudioAttributes())
        engine.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
            override fun onStart(utteranceId: String?) {
                if (activeUtterances.contains(utteranceId)) {
                    _state.update { it.copy(isSpeaking = true) }
                    if (playbackStartedInBurst.compareAndSet(false, true)) {
                        onSpeechPlaybackStarted?.invoke()
                    }
                }
            }

            private fun finishUtterance(utteranceId: String?, notifyDrained: Boolean = false) {
                if (activeUtterances.complete(utteranceId)) {
                    playbackStartedInBurst.set(false)
                    _state.update { it.copy(isSpeaking = false) }
                    val isPreview = utteranceId?.startsWith("redstart-tts-preview-") == true
                    if (notifyDrained && !isPreview) {
                        mainHandler.post { onSpeechDrained?.invoke() }
                    }
                }
            }

            override fun onDone(utteranceId: String?) = finishUtterance(utteranceId, notifyDrained = true)
            override fun onStop(utteranceId: String?, interrupted: Boolean) = finishUtterance(utteranceId)

            @Deprecated("Deprecated in Java")
            override fun onError(utteranceId: String?) = finishUtterance(utteranceId)
            override fun onError(utteranceId: String?, errorCode: Int) = finishUtterance(utteranceId)
        })
        val voices = loadTtsVoiceOptions(engine)
        _state.update { it.copy(availableVoices = voices) }
        val releasedDuringInit = synchronized(ttsLock) {
            if (released) {
                if (tts === engine) tts = null
                true
            } else {
                ttsReady = true
                applyTtsSettingsLocked()
                while (pendingUtterances.isNotEmpty()) {
                    speakCleanedLocked(pendingUtterances.removeFirst())
                }
                false
            }
        }
        if (releasedDuringInit) {
            runCatching { engine.shutdown() }
        }
    }

    private fun applyTtsSettingsLocked() {
        val engine = tts ?: return
        engine.setSpeechRate(speechRate)
        engine.setPitch(speechPitch)
        val wanted = selectedVoiceName
        if (wanted.isNullOrBlank()) {
            engine.language = Locale.getDefault()
            return
        }
        val match = runCatching { engine.voices?.firstOrNull { it.name == wanted } }.getOrNull()
        if (match != null) {
            engine.voice = match
        }
    }

    fun startListening(
        onFinalResult: (String) -> Unit,
        onError: (String) -> Unit,
        continuousUntilStopped: Boolean = false,
        keepListeningOnSilence: Boolean = false,
        canRestart: () -> Boolean = { true },
        onAborted: (() -> Unit)? = null,
        utterancePauseGraceMs: Long = 0L,
    ) {
        if (released) {
            onAborted?.invoke()
            return
        }
        stopSpeaking()
        speechInput.startListening(
            onFinalResult = onFinalResult,
            onError = onError,
            continuousUntilStopped = continuousUntilStopped,
            keepListeningOnSilence = keepListeningOnSilence,
            canRestart = canRestart,
            onAborted = onAborted,
            utterancePauseGraceMs = utterancePauseGraceMs,
        )
    }

    fun stopListening() = speechInput.stopListening()

    fun cancelListening(onCancelled: (() -> Unit)? = null) = speechInput.cancelListening(onCancelled)

    fun appendResponseChunk(chunk: String) {
        if (chunk.isEmpty()) return
        synchronized(ttsLock) {
            if (released || ttsFailed) return
            speechChunker.append(chunk).forEach { enqueueSpeechLocked(it) }
        }
    }

    fun flushResponseSpeech() {
        synchronized(ttsLock) {
            if (released || ttsFailed) return
            speechChunker.flush().forEach { enqueueSpeechLocked(it) }
        }
    }

    fun hasActiveSpeech(): Boolean = synchronized(ttsLock) {
        !released && !ttsFailed && (!activeUtterances.isEmpty() || pendingUtterances.isNotEmpty())
    }

    internal fun pendingUtteranceCountForTest(): Int = synchronized(ttsLock) { pendingUtterances.size }

    fun speakFullText(markdown: String) {
        stopSpeaking()
        if (markdown.isBlank()) return
        synchronized(ttsLock) {
            if (released || ttsFailed) return
            speechChunker.reset()
            speechChunker.append(markdown).forEach { enqueueSpeechLocked(it) }
            speechChunker.flush().forEach { enqueueSpeechLocked(it) }
        }
    }

    fun stopSpeaking() {
        val engine = synchronized(ttsLock) {
            speechChunker.reset()
            pendingUtterances.clear()
            activeUtterances.clear()
            playbackStartedInBurst.set(false)
            tts
        }
        runCatching { engine?.stop() }
        _state.update { it.copy(isSpeaking = false) }
    }

    fun release() {
        val engine = synchronized(ttsLock) {
            released = true
            ttsReady = false
            speechChunker.reset()
            pendingUtterances.clear()
            activeUtterances.clear()
            playbackStartedInBurst.set(false)
            val prev = tts
            tts = null
            prev
        }
        _state.update { it.copy(isSpeaking = false) }
        speechInput.release()
        runCatching { engine?.stop() }
        runCatching { engine?.shutdown() }
    }

    private fun enqueueSpeechLocked(cleaned: String) {
        if (cleaned.isBlank() || released || ttsFailed) return
        if (!ttsReady) {
            while (pendingUtterances.size >= MAX_PENDING_TTS_UTTERANCES) {
                pendingUtterances.removeFirst()
            }
            pendingUtterances.addLast(cleaned)
            return
        }
        speakCleanedLocked(cleaned)
    }

    private fun speakCleanedLocked(text: String) {
        val engine = tts ?: return
        val id = "redstart-tts-${utteranceCounter.getAndIncrement()}"
        // Register BEFORE enqueueing so multi-sentence QUEUE_ADD streams never empty
        // between sentence 1's onDone and sentence 2's onStart.
        activeUtterances.register(id)
        _state.update { it.copy(isSpeaking = true) }
        val rc = engine.speak(text, TextToSpeech.QUEUE_ADD, null, id)
        if (rc != TextToSpeech.SUCCESS && (activeUtterances.complete(id) || activeUtterances.isEmpty())) {
            playbackStartedInBurst.set(false)
            _state.update { it.copy(isSpeaking = false) }
        }
    }
}
