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
    private var lastPartial: String = ""
    private var dispatchedResult = false

    private var tts: TextToSpeech? = null
    private var ttsReady = false
    private var selectedVoiceName: String? = null
    private var speechRate: Float = 1.05f
    private var speechPitch: Float = 1.0f
    private val pendingUtterances = ArrayDeque<String>()
    private val utteranceCounter = AtomicInteger(1)
    private val activeUtterances = AtomicInteger(0)

    // Streaming markdown-to-speech state (synchronized on ttsLock)
    private val ttsLock = Any()
    private val speechBuffer = StringBuilder()
    private var inCodeFence = false
    private var mentionedCodeBlock = false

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
            if (!ttsReady) return
            val id = "redstart-tts-preview-${utteranceCounter.getAndIncrement()}"
            tts?.speak(sample, TextToSpeech.QUEUE_FLUSH, null, id)
        }
    }

    private fun initTts() {
        tts = TextToSpeech(context.applicationContext) { status ->
            if (status == TextToSpeech.SUCCESS) {
                tts?.language = Locale.getDefault()
                tts?.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
                    override fun onStart(utteranceId: String?) {
                        activeUtterances.incrementAndGet()
                        _state.update { it.copy(isSpeaking = true) }
                    }

                    override fun onDone(utteranceId: String?) {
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
                val voices = loadVoiceOptions()
                _state.update { it.copy(availableVoices = voices) }
                synchronized(ttsLock) {
                    ttsReady = true
                    applyTtsSettingsLocked()
                    while (pendingUtterances.isNotEmpty()) {
                        speakCleanedLocked(pendingUtterances.removeFirst())
                    }
                }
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

    private fun loadVoiceOptions(): List<TtsVoiceOption> {
        val engine = tts ?: return emptyList()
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

    fun startListening(
        onFinalResult: (String) -> Unit,
        onError: (String) -> Unit,
    ) {
        stopSpeaking()
        mainHandler.post {
            if (!SpeechRecognizer.isRecognitionAvailable(context)) {
                onError("On-device speech recognition is not available on this device.")
                return@post
            }
            onFinalCallback = onFinalResult
            onErrorCallback = onError
            lastPartial = ""
            dispatchedResult = false

            val recognizer = ensureRecognizer()
            val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
                putExtra(
                    RecognizerIntent.EXTRA_LANGUAGE_MODEL,
                    RecognizerIntent.LANGUAGE_MODEL_FREE_FORM,
                )
                putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
                putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)
                putExtra(RecognizerIntent.EXTRA_LANGUAGE, Locale.getDefault())
            }

            _state.update {
                it.copy(
                    isListening = true,
                    partialTranscript = "",
                    rmsDb = 0f,
                )
            }
            runCatching {
                recognizer.startListening(intent)
            }.onFailure { err ->
                _state.update { it.copy(isListening = false, rmsDb = 0f) }
                onError("Could not start microphone: ${err.message}")
            }
        }
    }

    fun stopListening() {
        mainHandler.post {
            runCatching { speechRecognizer?.stopListening() }
        }
    }

    fun cancelListening() {
        mainHandler.post {
            dispatchedResult = true
            onFinalCallback = null
            runCatching { speechRecognizer?.cancel() }
            _state.update {
                it.copy(
                    isListening = false,
                    partialTranscript = "",
                    rmsDb = 0f,
                )
            }
        }
    }

    fun appendResponseChunk(chunk: String) {
        if (chunk.isEmpty()) return
        synchronized(ttsLock) {
            speechBuffer.append(chunk)
            drainCompleteSentencesLocked(flushAll = false)
        }
    }

    fun flushResponseSpeech() {
        synchronized(ttsLock) {
            drainCompleteSentencesLocked(flushAll = true)
            inCodeFence = false
            mentionedCodeBlock = false
        }
    }

    fun stopSpeaking() {
        synchronized(ttsLock) {
            speechBuffer.clear()
            pendingUtterances.clear()
            inCodeFence = false
            mentionedCodeBlock = false
        }
        activeUtterances.set(0)
        runCatching { tts?.stop() }
        _state.update { it.copy(isSpeaking = false) }
    }

    fun release() {
        stopSpeaking()
        mainHandler.post {
            runCatching { speechRecognizer?.destroy() }
            speechRecognizer = null
        }
        runCatching { tts?.shutdown() }
        tts = null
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
                val partial = partialResults
                    ?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                    ?.firstOrNull()
                    ?.trim()
                    .orEmpty()
                if (partial.isNotEmpty()) {
                    lastPartial = partial
                    _state.update { it.copy(partialTranscript = partial) }
                }
            }

            override fun onResults(results: Bundle?) {
                val finalText = results
                    ?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                    ?.firstOrNull()
                    ?.trim()
                    ?.takeIf { it.isNotEmpty() }
                    ?: lastPartial.trim()

                finishListening(finalText, errorMessage = null)
            }

            override fun onError(error: Int) {
                // If the user released push-to-talk with a partial transcript already captured,
                // send it instead of dropping their utterance on NO_MATCH / SPEECH_TIMEOUT.
                val fallback = lastPartial.trim()
                if (fallback.isNotEmpty() &&
                    (error == SpeechRecognizer.ERROR_NO_MATCH || error == SpeechRecognizer.ERROR_SPEECH_TIMEOUT)
                ) {
                    finishListening(fallback, errorMessage = null)
                    return
                }
                val msg = when (error) {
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
                finishListening("", errorMessage = msg)
            }

            override fun onEvent(eventType: Int, params: Bundle?) {}
        })
        speechRecognizer = recognizer
        return recognizer
    }

    private fun finishListening(finalText: String, errorMessage: String?) {
        _state.update {
            it.copy(
                isListening = false,
                partialTranscript = "",
                rmsDb = 0f,
            )
        }
        if (dispatchedResult) return
        dispatchedResult = true
        val cb = onFinalCallback
        val errCb = onErrorCallback
        onFinalCallback = null
        onErrorCallback = null
        lastPartial = ""

        if (finalText.isNotBlank()) {
            cb?.invoke(finalText)
        } else if (errorMessage != null) {
            errCb?.invoke(errorMessage)
        }
    }

    private fun drainCompleteSentencesLocked(flushAll: Boolean) {
        // Process fenced code blocks line-by-line or boundary-by-boundary so we don't read code aloud.
        while (true) {
            val fenceIdx = speechBuffer.indexOf("```")
            if (fenceIdx >= 0) {
                val before = speechBuffer.substring(0, fenceIdx)
                speechBuffer.delete(0, fenceIdx + 3)
                if (!inCodeFence) {
                    speakTextSegmentLocked(before)
                    inCodeFence = true
                    mentionedCodeBlock = false
                } else {
                    inCodeFence = false
                    if (!mentionedCodeBlock) {
                        mentionedCodeBlock = true
                    }
                }
                continue
            }

            if (inCodeFence) {
                // Keep only the last 2 chars in case a closing ``` is split across chunks.
                if (speechBuffer.length > 2) {
                    speechBuffer.delete(0, speechBuffer.length - 2)
                }
                return
            }

            val splitAt = findSentenceBoundary(speechBuffer)
            if (splitAt >= 0) {
                val segment = speechBuffer.substring(0, splitAt)
                speechBuffer.delete(0, splitAt)
                speakTextSegmentLocked(segment)
                continue
            }

            if (flushAll && speechBuffer.isNotEmpty()) {
                val remaining = speechBuffer.toString()
                speechBuffer.clear()
                speakTextSegmentLocked(remaining)
            }
            return
        }
    }

    private fun findSentenceBoundary(buf: StringBuilder): Int {
        for (i in 0 until buf.length - 1) {
            val c = buf[i]
            val next = buf[i + 1]
            if ((c == '.' || c == '!' || c == '?') && (next == ' ' || next == '\n')) {
                return i + 2
            }
            if (c == '\n' && next == '\n') {
                return i + 2
            }
        }
        return -1
    }

    private fun speakTextSegmentLocked(raw: String) {
        val cleaned = cleanMarkdownForSpeech(raw)
        if (cleaned.isBlank()) return
        if (!ttsReady) {
            pendingUtterances.addLast(cleaned)
            return
        }
        speakCleanedLocked(cleaned)
    }

    private fun speakCleanedLocked(text: String) {
        val id = "redstart-tts-${utteranceCounter.getAndIncrement()}"
        tts?.speak(text, TextToSpeech.QUEUE_ADD, null, id)
    }

    private fun cleanMarkdownForSpeech(raw: String): String {
        return raw
            // Replace markdown links [label](url) with just label
            .replace(Regex("""\[([^\]]+)]\([^)]+\)"""), "$1")
            // Strip inline code backticks
            .replace("`", "")
            // Strip bold/italic/strikethrough markers
            .replace(Regex("""[*_~]{1,3}"""), "")
            // Strip markdown heading prefixes and bullet markers
            .replace(Regex("""(?m)^\s{0,3}(?:#{1,6}\s+|[-*+]\s+|\d+\.\s+|>\s+)"""), "")
            // Collapse whitespace
            .replace(Regex("""\s+"""), " ")
            .trim()
    }
}
