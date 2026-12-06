package cc.westness.redstart

import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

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
    private var canRestartCallback: (() -> Boolean)? = null
    private val speechAcc = ContinuousSpeechAccumulator()
    private var restartPending = false
    private var restartRunnable: Runnable? = null
    private var dispatchedResult = false
    private var busyRetried = false
    private var segmentReadyForSpeech = false
    private var segmentStartedAtMs = 0L
    private var speechSessionGen = 0L
    private val speechControlGen = AtomicLong(0L)

    private var tts: TextToSpeech? = null
    private var ttsReady = false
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

    @Volatile
    private var released = false

    private fun runOnMain(block: () -> Unit) {
        if (Looper.myLooper() == Looper.getMainLooper()) block() else mainHandler.post(block)
    }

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

    private fun buildSpeechIntent(): Intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
        putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
        putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
        putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)
        putExtra(RecognizerIntent.EXTRA_LANGUAGE, Locale.getDefault().toLanguageTag())
        if (speechAcc.keepListeningOnSilence) {
            putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_MINIMUM_LENGTH_MILLIS, 15_000L)
            putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_COMPLETE_SILENCE_LENGTH_MILLIS, 2_200L)
        }
    }

    private fun scheduleContinuousRestart(delayMs: Long = 120L) {
        if (released || dispatchedResult || speechAcc.stopRequested) return
        if (canRestartCallback?.invoke() == false) {
            finishListening(speechAcc.combinedText(), errorMessage = null)
            return
        }
        val gen = speechSessionGen
        restartRunnable?.let(mainHandler::removeCallbacks)
        restartPending = true
        val runnable = Runnable {
            restartPending = false
            if (released || dispatchedResult || speechAcc.stopRequested || gen != speechSessionGen) return@Runnable
            if (canRestartCallback?.invoke() == false) {
                finishListening(speechAcc.combinedText(), errorMessage = null)
                return@Runnable
            }
            segmentStartedAtMs = SystemClock.uptimeMillis()
            segmentReadyForSpeech = false
            runCatching { ensureRecognizer().startListening(buildSpeechIntent()) }
                .onFailure { finishListening(speechAcc.combinedText(), errorMessage = null) }
        }
        restartRunnable = runnable
        mainHandler.postDelayed(runnable, delayMs)
    }

    private fun isRapidEmptyFailure(): Boolean =
        !segmentReadyForSpeech || (SystemClock.uptimeMillis() - segmentStartedAtMs) < ALWAYS_LISTEN_HEALTHY_DURATION_MS

    private fun clearSpeechSession() {
        speechSessionGen += 1
        restartRunnable?.let(mainHandler::removeCallbacks)
        restartRunnable = null
        restartPending = false
        dispatchedResult = true
        busyRetried = false
        segmentReadyForSpeech = false
        segmentStartedAtMs = 0L
        onFinalCallback = null
        onErrorCallback = null
        canRestartCallback = null
        speechAcc.clear()
    }

    fun startListening(
        onFinalResult: (String) -> Unit,
        onError: (String) -> Unit,
        continuousUntilStopped: Boolean = false,
        keepListeningOnSilence: Boolean = false,
        canRestart: () -> Boolean = { true },
        onAborted: (() -> Unit)? = null,
    ) {
        if (released) { onAborted?.invoke(); return }
        val myControlGen = speechControlGen.incrementAndGet()
        stopSpeaking()
        runOnMain {
            if (released || speechControlGen.get() != myControlGen) { onAborted?.invoke(); return@runOnMain }
            if (!SpeechRecognizer.isRecognitionAvailable(context)) {
                _state.update { it.copy(isListening = false, rmsDb = 0f) }
                onError("On-device speech recognition is not available on this device.")
                return@runOnMain
            }
            speechSessionGen += 1
            restartRunnable?.let(mainHandler::removeCallbacks)
            restartRunnable = null; restartPending = false; busyRetried = false
            onFinalCallback = onFinalResult; onErrorCallback = onError; canRestartCallback = canRestart
            speechAcc.reset(continuousUntilStopped, keepListeningOnSilence)
            dispatchedResult = false
            segmentStartedAtMs = SystemClock.uptimeMillis()
            segmentReadyForSpeech = false
            val recognizer = ensureRecognizer()
            _state.update { it.copy(isListening = true, partialTranscript = "", rmsDb = 0f) }
            runCatching { recognizer.startListening(buildSpeechIntent()) }.onFailure { err ->
                clearSpeechSession()
                _state.update { it.copy(isListening = false, partialTranscript = "", rmsDb = 0f) }
                onError("Could not start microphone: ${err.message}")
            }
        }
    }

    fun stopListening() {
        runOnMain {
            speechAcc.requestStop()
            restartRunnable?.let(mainHandler::removeCallbacks)
            if (restartPending) {
                restartPending = false
                finishListening(speechAcc.combinedText(), errorMessage = null)
                return@runOnMain
            }
            runCatching { speechRecognizer?.stopListening() }
        }
    }

    fun cancelListening(onCancelled: (() -> Unit)? = null) {
        val myControlGen = speechControlGen.incrementAndGet()
        runOnMain {
            if (speechControlGen.get() == myControlGen) {
                clearSpeechSession()
                runCatching { speechRecognizer?.cancel() }
                runCatching { speechRecognizer?.destroy() }
                speechRecognizer = null
                _state.update { it.copy(isListening = false, partialTranscript = "", rmsDb = 0f) }
            }
            onCancelled?.invoke()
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

    fun hasActiveSpeech(): Boolean = synchronized(ttsLock) { !activeUtterances.isEmpty() || pendingUtterances.isNotEmpty() }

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
            activeUtterances.clear()
            playbackStartedInBurst.set(false)
            tts
        }
        runCatching { engine?.stop() }
        _state.update { it.copy(isSpeaking = false) }
    }

    fun release() {
        speechControlGen.incrementAndGet()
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
        _state.update { it.copy(isSpeaking = false, isListening = false, partialTranscript = "", rmsDb = 0f) }
        runOnMain {
            clearSpeechSession()
            runCatching { speechRecognizer?.destroy() }
            speechRecognizer = null
        }
        runCatching { engine?.stop() }
        runCatching { engine?.shutdown() }
    }

    private fun isActiveRecognizer(recognizer: SpeechRecognizer): Boolean =
        !released && !dispatchedResult && speechRecognizer === recognizer

    private fun ensureRecognizer(): SpeechRecognizer {
        speechRecognizer?.let { return it }
        val recognizer = SpeechRecognizer.createSpeechRecognizer(context.applicationContext)
        recognizer.setRecognitionListener(object : RecognitionListener {
            override fun onReadyForSpeech(params: Bundle?) {
                if (!isActiveRecognizer(recognizer)) return
                busyRetried = false
                segmentReadyForSpeech = true
            }

            override fun onBeginningOfSpeech() {}
            override fun onRmsChanged(rmsdB: Float) {
                if (!isActiveRecognizer(recognizer)) return
                _state.update { it.copy(rmsDb = rmsdB.coerceIn(0f, 12f)) }
            }

            override fun onBufferReceived(buffer: ByteArray?) {}
            override fun onEndOfSpeech() {}

            override fun onPartialResults(partialResults: Bundle?) {
                if (!isActiveRecognizer(recognizer)) return
                val partial = partialResults?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull()?.trim().orEmpty()
                if (partial.isNotEmpty()) _state.update { it.copy(partialTranscript = speechAcc.updatePartial(partial)) }
            }

            override fun onResults(results: Bundle?) {
                if (!isActiveRecognizer(recognizer)) return
                val segment = results?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull()?.trim().orEmpty()
                val rapidEmpty = segment.isEmpty() && isRapidEmptyFailure()
                val finalToEmit = speechAcc.onSegmentResult(segment, rapidFailure = rapidEmpty)
                if (finalToEmit == null) {
                    _state.update { it.copy(partialTranscript = speechAcc.combinedText()) }
                    scheduleContinuousRestart(speechAcc.silenceRestartDelayMs())
                } else {
                    finishListening(finalToEmit, errorMessage = null)
                }
            }

            override fun onError(error: Int) {
                if (!isActiveRecognizer(recognizer)) return
                val isSilence = error == SpeechRecognizer.ERROR_NO_MATCH || error == SpeechRecognizer.ERROR_SPEECH_TIMEOUT
                if (isSilence && speechAcc.recordSilenceAndShouldRestart(rapidFailure = isRapidEmptyFailure())) {
                    scheduleContinuousRestart(speechAcc.silenceRestartDelayMs())
                    return
                }
                if (error == SpeechRecognizer.ERROR_RECOGNIZER_BUSY && !speechAcc.stopRequested && !busyRetried) {
                    busyRetried = true
                    scheduleContinuousRestart(250L)
                    return
                }
                val fallback = speechAcc.combinedText()
                if (fallback.isNotEmpty()) {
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
        canRestartCallback = null
        segmentReadyForSpeech = false
        segmentStartedAtMs = 0L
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
