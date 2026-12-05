package cc.westness.redstart

import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import android.speech.tts.Voice
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import java.util.Locale
import java.util.concurrent.atomic.AtomicInteger

data class TtsVoiceOption(
    val name: String,
    val displayName: String,
    val detail: String,
    val isOffline: Boolean,
    val quality: Int,
)

data class VoiceUiState(
    val isListening: Boolean = false,
    val partialTranscript: String = "",
    val rmsDb: Float = 0f,
    val isSpeaking: Boolean = false,
    val availableVoices: List<TtsVoiceOption> = emptyList(),
)

class VoiceController(
    private val context: Context,
) {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val _state = MutableStateFlow(VoiceUiState())
    val state: StateFlow<VoiceUiState> = _state.asStateFlow()

    private var speechRecognizer: SpeechRecognizer? = null
    private var onFinalCallback: ((String) -> Unit)? = null
    private var onErrorCallback: ((String) -> Unit)? = null
    private val speechAcc = ContinuousSpeechAccumulator()
    private var restartPending = false
    private var restartRunnable: Runnable? = null
    private var dispatchedResult = false

    private var tts: TextToSpeech? = null
    private var ttsReady = false
    private var selectedVoiceName: String? = null
    private var speechRate: Float = 1.05f
    private var speechPitch: Float = 1.0f
    private val pendingUtterances = ArrayDeque<String>()
    private val utteranceCounter = AtomicInteger(1)
    private val activeUtterances = AtomicInteger(0)
    var onSpeechDrained: (() -> Unit)? = null

    // Streaming markdown-to-speech state (synchronized on ttsLock)
    private val ttsLock = Any()
    private val speechChunker = SpeechChunker()

    init {
        initTts()
    }

    fun configureTts(voiceName: String?, rate: Float, pitch: Float) {
        synchronized(ttsLock) {
            selectedVoiceName = voiceName
            speechRate = rate.coerceIn(0.6f, 2.0f)
            speechPitch = pitch.coerceIn(0.6f, 1.5f)
            if (ttsReady) {
                applyTtsSettingsLocked()
            }
        }
    }

    fun setVoice(voiceName: String?, preview: Boolean = true) {
        synchronized(ttsLock) {
            selectedVoiceName = voiceName
            if (ttsReady) {
                applyTtsSettingsLocked()
            }
        }
        if (preview) {
            previewVoice()
        }
    }

    fun setSpeechRate(rate: Float) {
        synchronized(ttsLock) {
            speechRate = rate.coerceIn(0.6f, 2.0f)
            if (ttsReady) {
                tts?.setSpeechRate(speechRate)
            }
        }
    }

    fun setSpeechPitch(pitch: Float) {
        synchronized(ttsLock) {
            speechPitch = pitch.coerceIn(0.6f, 1.5f)
            if (ttsReady) {
                tts?.setPitch(speechPitch)
            }
        }
    }

    fun previewVoice(sample: String = "Redstart is ready on your tailnet.") {
        stopSpeaking()
        synchronized(ttsLock) {
            val engine = tts ?: return
            if (!ttsReady) return
            val id = "redstart-tts-preview-${utteranceCounter.getAndIncrement()}"
            activeUtterances.incrementAndGet()
            _state.update { it.copy(isSpeaking = true) }
            val rc = engine.speak(sample, TextToSpeech.QUEUE_FLUSH, null, id)
            if (rc != TextToSpeech.SUCCESS) {
                activeUtterances.set(0)
                _state.update { it.copy(isSpeaking = false) }
            }
        }
    }

    private var released = false

    private fun initTts() {
        var createdEngine: TextToSpeech? = null
        createdEngine = TextToSpeech(context.applicationContext) { status ->
            if (status == TextToSpeech.SUCCESS) {
                val engine = synchronized(ttsLock) {
                    if (released) {
                        runCatching { createdEngine?.shutdown() }
                        return@TextToSpeech
                    }
                    tts = createdEngine
                    createdEngine
                } ?: return@TextToSpeech

                engine.language = Locale.getDefault()
                engine.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
                    override fun onStart(utteranceId: String?) {
                        _state.update { it.copy(isSpeaking = true) }
                    }

                    override fun onDone(utteranceId: String?) {
                        if (activeUtterances.decrementAndGet() <= 0) {
                            activeUtterances.set(0)
                            _state.update { it.copy(isSpeaking = false) }
                            val isPreview = utteranceId?.startsWith("redstart-tts-preview-") == true
                            if (!isPreview) {
                                mainHandler.post { onSpeechDrained?.invoke() }
                            }
                        }
                    }

                    override fun onStop(utteranceId: String?, interrupted: Boolean) {
                        if (activeUtterances.decrementAndGet() <= 0) {
                            activeUtterances.set(0)
                            _state.update { it.copy(isSpeaking = false) }
                        }
                    }

                    @Deprecated("Deprecated in Java")
                    override fun onError(utteranceId: String?) {
                        if (activeUtterances.decrementAndGet() <= 0) {
                            activeUtterances.set(0)
                            _state.update { it.copy(isSpeaking = false) }
                        }
                    }

                    override fun onError(utteranceId: String?, errorCode: Int) {
                        if (activeUtterances.decrementAndGet() <= 0) {
                            activeUtterances.set(0)
                            _state.update { it.copy(isSpeaking = false) }
                        }
                    }
                })
                val voices = loadVoiceOptions(engine)
                _state.update { it.copy(availableVoices = voices) }
                synchronized(ttsLock) {
                    if (released) {
                        runCatching { engine.shutdown() }
                        tts = null
                        return@TextToSpeech
                    }
                    ttsReady = true
                    applyTtsSettingsLocked()
                    while (pendingUtterances.isNotEmpty()) {
                        speakCleanedLocked(pendingUtterances.removeFirst())
                    }
                }
            }
        }
        synchronized(ttsLock) {
            if (released) {
                runCatching { createdEngine.shutdown() }
            } else {
                tts = createdEngine
            }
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

    private fun loadVoiceOptions(engine: TextToSpeech): List<TtsVoiceOption> {
        val rawVoices = runCatching { engine.voices }.getOrNull().orEmpty()
        if (rawVoices.isEmpty()) return emptyList()

        val defaultLang = Locale.getDefault().language
        val sameLang = rawVoices.filter { it.locale?.language.equals(defaultLang, ignoreCase = true) }
        val pool = if (sameLang.isNotEmpty()) sameLang else rawVoices.toList()

        // Prefer offline / high-quality voices and sort predictably by locale + variant.
        return pool
            .sortedWith(
                compareByDescending<Voice> { !it.isNetworkConnectionRequired }
                    .thenByDescending { it.quality }
                    .thenBy { it.locale?.toLanguageTag().orEmpty() }
                    .thenBy { it.name },
            )
            .mapIndexed { idx, voice ->
                val locale = voice.locale
                val region = locale?.displayCountry?.takeIf { it.isNotBlank() }
                val langName = locale?.displayLanguage?.takeIf { it.isNotBlank() } ?: "Voice"
                val variantCode = extractVoiceVariant(voice.name)
                val qualityTag = when {
                    voice.quality >= Voice.QUALITY_VERY_HIGH -> "HD+"
                    voice.quality >= Voice.QUALITY_HIGH -> "HD"
                    else -> "Std"
                }
                val modeTag = if (voice.isNetworkConnectionRequired) "Network" else "On-device"
                val title = if (region != null) {
                    "$langName ($region) · $variantCode"
                } else {
                    "$langName · $variantCode"
                }
                TtsVoiceOption(
                    name = voice.name,
                    displayName = title,
                    detail = "$modeTag · $qualityTag",
                    isOffline = !voice.isNetworkConnectionRequired,
                    quality = voice.quality,
                )
            }
    }

    private fun extractVoiceVariant(rawName: String): String {
        // Typical Android Google TTS names look like: en-us-x-tpf-local or en-gb-x-gba-network
        val parts = rawName.split("-", "_").filter { it.isNotBlank() }
        val filtered = parts.filterNot {
            it.equals("local", ignoreCase = true) ||
                it.equals("network", ignoreCase = true) ||
                it.equals("x", ignoreCase = true) ||
                it.equals("language", ignoreCase = true)
        }
        return filtered.lastOrNull()?.uppercase(Locale.US) ?: rawName
    }

    private fun buildSpeechIntent(): Intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
        putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
        putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
        putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)
        putExtra(RecognizerIntent.EXTRA_LANGUAGE, Locale.getDefault())
    }

    private fun scheduleContinuousRestart() {
        if (dispatchedResult || speechAcc.stopRequested) return
        restartRunnable?.let(mainHandler::removeCallbacks)
        restartPending = true
        val runnable = Runnable {
            restartPending = false
            if (dispatchedResult || speechAcc.stopRequested) return@Runnable
            val rec = ensureRecognizer()
            runCatching { rec.startListening(buildSpeechIntent()) }
                .onFailure { finishListening(speechAcc.combinedText(), errorMessage = null) }
        }
        restartRunnable = runnable
        mainHandler.postDelayed(runnable, 120L)
    }

    fun startListening(
        onFinalResult: (String) -> Unit,
        onError: (String) -> Unit,
        continuousUntilStopped: Boolean = false,
    ) {
        stopSpeaking()
        mainHandler.post {
            if (!SpeechRecognizer.isRecognitionAvailable(context)) {
                onError("On-device speech recognition is not available on this device.")
                return@post
            }
            restartRunnable?.let(mainHandler::removeCallbacks)
            restartPending = false
            onFinalCallback = onFinalResult
            onErrorCallback = onError
            speechAcc.reset(continuousUntilStopped)
            dispatchedResult = false

            val recognizer = ensureRecognizer()
            _state.update { it.copy(isListening = true, partialTranscript = "", rmsDb = 0f) }
            runCatching { recognizer.startListening(buildSpeechIntent()) }.onFailure { err ->
                _state.update { it.copy(isListening = false, rmsDb = 0f) }
                onError("Could not start microphone: ${err.message}")
            }
        }
    }

    fun stopListening() {
        mainHandler.post {
            speechAcc.requestStop()
            restartRunnable?.let(mainHandler::removeCallbacks)
            if (restartPending) {
                restartPending = false
                finishListening(speechAcc.combinedText(), errorMessage = null)
                return@post
            }
            runCatching { speechRecognizer?.stopListening() }
        }
    }

    fun cancelListening() {
        mainHandler.post {
            restartRunnable?.let(mainHandler::removeCallbacks)
            restartPending = false
            dispatchedResult = true
            onFinalCallback = null
            speechAcc.clear()
            runCatching { speechRecognizer?.cancel() }
            _state.update { it.copy(isListening = false, partialTranscript = "", rmsDb = 0f) }
        }
    }

    fun appendResponseChunk(chunk: String) {
        if (chunk.isEmpty()) return
        synchronized(ttsLock) {
            speechChunker.append(chunk).forEach { enqueueSpeechLocked(it) }
        }
    }

    fun flushResponseSpeech() {
        synchronized(ttsLock) {
            speechChunker.flush().forEach { enqueueSpeechLocked(it) }
        }
    }

    fun speakFullText(markdown: String) {
        stopSpeaking()
        if (markdown.isBlank()) return
        synchronized(ttsLock) {
            speechChunker.reset()
            speechChunker.append(markdown).forEach { enqueueSpeechLocked(it) }
            speechChunker.flush().forEach { enqueueSpeechLocked(it) }
        }
    }

    fun stopSpeaking() {
        val engine = synchronized(ttsLock) {
            speechChunker.reset()
            pendingUtterances.clear()
            activeUtterances.set(0)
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
            activeUtterances.set(0)
            val prev = tts
            tts = null
            prev
        }
        _state.update { it.copy(isSpeaking = false) }
        mainHandler.post {
            runCatching { speechRecognizer?.destroy() }
            speechRecognizer = null
        }
        runCatching { engine?.stop() }
        runCatching { engine?.shutdown() }
    }

    private fun ensureRecognizer(): SpeechRecognizer {
        speechRecognizer?.let { return it }
        val recognizer = SpeechRecognizer.createSpeechRecognizer(context.applicationContext)
        recognizer.setRecognitionListener(object : RecognitionListener {
            override fun onReadyForSpeech(params: Bundle?) {}
            override fun onBeginningOfSpeech() {}
            override fun onRmsChanged(rmsdB: Float) {
                _state.update { it.copy(rmsDb = rmsdB.coerceIn(0f, 12f)) }
            }

            override fun onBufferReceived(buffer: ByteArray?) {}
            override fun onEndOfSpeech() {}

            override fun onPartialResults(partialResults: Bundle?) {
                val partial = partialResults?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull()?.trim().orEmpty()
                if (partial.isNotEmpty()) _state.update { it.copy(partialTranscript = speechAcc.updatePartial(partial)) }
            }

            override fun onResults(results: Bundle?) {
                val segment = results?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull()?.trim().orEmpty()
                val finalToEmit = speechAcc.onSegmentResult(segment)
                if (finalToEmit == null) {
                    _state.update { it.copy(partialTranscript = speechAcc.combinedText()) }
                    scheduleContinuousRestart()
                } else {
                    finishListening(finalToEmit, errorMessage = null)
                }
            }

            override fun onError(error: Int) {
                val isSilence = error == SpeechRecognizer.ERROR_NO_MATCH || error == SpeechRecognizer.ERROR_SPEECH_TIMEOUT
                if (isSilence && speechAcc.shouldRestartOnSilence()) {
                    scheduleContinuousRestart()
                    return
                }
                val fallback = speechAcc.combinedText()
                if (fallback.isNotEmpty() && isSilence) {
                    finishListening(fallback, errorMessage = null)
                    return
                }
                finishListening("", errorMessage = mapSpeechRecognitionError(error))
            }

            override fun onEvent(eventType: Int, params: Bundle?) {}
        })
        speechRecognizer = recognizer
        return recognizer
    }

    private fun finishListening(finalText: String, errorMessage: String?) {
        restartRunnable?.let(mainHandler::removeCallbacks)
        restartPending = false
        _state.update { it.copy(isListening = false, partialTranscript = "", rmsDb = 0f) }
        if (dispatchedResult) return
        dispatchedResult = true
        val cb = onFinalCallback
        val errCb = onErrorCallback
        onFinalCallback = null
        onErrorCallback = null
        speechAcc.clear()

        if (finalText.isNotBlank()) {
            cb?.invoke(finalText)
        } else if (errorMessage != null) {
            errCb?.invoke(errorMessage)
        }
    }

    private fun enqueueSpeechLocked(cleaned: String) {
        if (cleaned.isBlank()) return
        if (!ttsReady) {
            pendingUtterances.addLast(cleaned)
            return
        }
        speakCleanedLocked(cleaned)
    }

    private fun speakCleanedLocked(text: String) {
        val engine = tts ?: return
        val id = "redstart-tts-${utteranceCounter.getAndIncrement()}"
        // Increment BEFORE enqueueing so multi-sentence QUEUE_ADD streams never drop to 0
        // between sentence 1's onDone and sentence 2's onStart.
        activeUtterances.incrementAndGet()
        _state.update { it.copy(isSpeaking = true) }
        val rc = engine.speak(text, TextToSpeech.QUEUE_ADD, null, id)
        if (rc != TextToSpeech.SUCCESS) {
            if (activeUtterances.decrementAndGet() <= 0) {
                activeUtterances.set(0)
                _state.update { it.copy(isSpeaking = false) }
            }
        }
    }
}
