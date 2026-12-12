package cc.westness.redstart

import android.content.Context
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.speech.RecognitionListener
import android.speech.SpeechRecognizer
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import java.util.concurrent.atomic.AtomicLong

/**
 * Owns Android [SpeechRecognizer] capture, continuous PTT restarts, Hands-Free Mode always-listening
 * backoff, and post-segment utterance pause-grace commit timing.
 */
internal class SpeechInputController(
    private val context: Context,
    private val mainHandler: Handler,
    private val state: MutableStateFlow<VoiceUiState>,
) {
    private var speechRecognizer: SpeechRecognizer? = null
    internal var recognitionListenerForTest: RecognitionListener? = null
    private var onFinalCallback: ((String) -> Unit)? = null
    private var onErrorCallback: ((String) -> Unit)? = null
    private var canRestartCallback: (() -> Boolean)? = null
    private val speechAcc = ContinuousSpeechAccumulator()
    private var restartPending = false
    private var restartRunnable: Runnable? = null
    private var utteranceCommitRunnable: Runnable? = null
    private var utteranceCommitDeadlineMs: Long = 0L
    private var dispatchedResult = false
    private var busyRetried = false
    private var segmentReadyForSpeech = false
    private var segmentStartedAtMs = 0L
    private var speechSessionGen = 0L
    private val speechControlGen = AtomicLong(0L)

    @Volatile
    private var released = false

    private fun runOnMain(block: () -> Unit) {
        if (Looper.myLooper() == Looper.getMainLooper()) block() else mainHandler.post(block)
    }

    private fun buildSpeechIntent() =
        buildSpeechRecognitionIntent(speechAcc.keepListeningOnSilence, speechAcc.hasUtterancePauseGrace())

    private fun cancelUtteranceCommit() {
        utteranceCommitRunnable?.let(mainHandler::removeCallbacks)
        utteranceCommitRunnable = null
        utteranceCommitDeadlineMs = 0L
    }

    private fun scheduleUtteranceCommit(delayMs: Long) {
        if (released || dispatchedResult || speechAcc.stopRequested) return
        val gen = speechSessionGen
        cancelUtteranceCommit()
        val safeDelay = delayMs.coerceAtLeast(0L)
        utteranceCommitDeadlineMs = SystemClock.uptimeMillis() + safeDelay
        val runnable = Runnable { commitPendingUtterance(gen) }
        utteranceCommitRunnable = runnable
        mainHandler.postDelayed(runnable, safeDelay)
    }

    private fun commitPendingUtterance(gen: Long) {
        utteranceCommitRunnable = null
        utteranceCommitDeadlineMs = 0L
        if (released || dispatchedResult || gen != speechSessionGen) return
        val text = speechAcc.combinedText()
        speechSessionGen += 1
        restartRunnable?.let(mainHandler::removeCallbacks)
        restartRunnable = null
        restartPending = false
        detachAndDestroyRecognizer()
        finishListening(text, errorMessage = null)
    }

    private fun detachAndDestroyRecognizer() {
        val rec = speechRecognizer
        speechRecognizer = null
        recognitionListenerForTest = null
        runCatching { rec?.cancel() }
        runCatching { rec?.destroy() }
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
        cancelUtteranceCommit()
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
        utterancePauseGraceMs: Long = 0L,
    ) {
        if (released) {
            onAborted?.invoke()
            return
        }
        val myControlGen = speechControlGen.incrementAndGet()
        runOnMain {
            if (released || speechControlGen.get() != myControlGen) {
                onAborted?.invoke()
                return@runOnMain
            }
            if (!SpeechRecognizer.isRecognitionAvailable(context)) {
                state.update { it.copy(isListening = false, rmsDb = 0f) }
                onError("On-device speech recognition is not available on this device.")
                return@runOnMain
            }
            speechSessionGen += 1
            restartRunnable?.let(mainHandler::removeCallbacks)
            restartRunnable = null
            restartPending = false
            busyRetried = false
            cancelUtteranceCommit()
            onFinalCallback = onFinalResult
            onErrorCallback = onError
            canRestartCallback = canRestart
            speechAcc.reset(continuousUntilStopped, keepListeningOnSilence, utterancePauseGraceMs)
            dispatchedResult = false
            segmentStartedAtMs = SystemClock.uptimeMillis()
            segmentReadyForSpeech = false
            val recognizer = ensureRecognizer()
            state.update { it.copy(isListening = true, partialTranscript = "", rmsDb = 0f) }
            runCatching { recognizer.startListening(buildSpeechIntent()) }.onFailure { err ->
                clearSpeechSession()
                state.update { it.copy(isListening = false, partialTranscript = "", rmsDb = 0f) }
                onError("Could not start microphone: ${err.message}")
            }
        }
    }

    fun stopListening() {
        runOnMain {
            speechAcc.requestStop()
            val pendingCommit = utteranceCommitRunnable != null && speechAcc.isAwaitingPauseGraceCommit()
            cancelUtteranceCommit()
            restartRunnable?.let(mainHandler::removeCallbacks)
            if (restartPending || pendingCommit) {
                restartPending = false
                if (pendingCommit) detachAndDestroyRecognizer()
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
                detachAndDestroyRecognizer()
                state.update { it.copy(isListening = false, partialTranscript = "", rmsDb = 0f) }
            }
            onCancelled?.invoke()
        }
    }

    fun release() {
        released = true
        speechControlGen.incrementAndGet()
        state.update { it.copy(isListening = false, partialTranscript = "", rmsDb = 0f) }
        runOnMain {
            clearSpeechSession()
            detachAndDestroyRecognizer()
        }
    }

    private fun isActiveRecognizer(recognizer: SpeechRecognizer): Boolean =
        !released && !dispatchedResult && speechRecognizer === recognizer

    private fun ensureRecognizer(): SpeechRecognizer {
        speechRecognizer?.let { return it }
        val recognizer = SpeechRecognizer.createSpeechRecognizer(context.applicationContext)
        val listener = object : RecognitionListener {
            override fun onReadyForSpeech(params: Bundle?) {
                if (!isActiveRecognizer(recognizer)) return
                busyRetried = false
                segmentReadyForSpeech = true
            }

            override fun onBeginningOfSpeech() {
                if (!isActiveRecognizer(recognizer)) return
                if (utteranceCommitRunnable == null) return
                val now = SystemClock.uptimeMillis()
                val extendedDeadline = now + HANDS_FREE_UTTERANCE_SPEECH_BEGIN_EXTEND_MS
                if (extendedDeadline > utteranceCommitDeadlineMs && speechAcc.shouldExtendCommitOnSpeechBegin()) {
                    scheduleUtteranceCommit(extendedDeadline - now)
                }
            }

            override fun onRmsChanged(rmsdB: Float) {
                if (!isActiveRecognizer(recognizer)) return
                state.update { it.copy(rmsDb = rmsdB.coerceIn(0f, 12f)) }
            }

            override fun onBufferReceived(buffer: ByteArray?) {}
            override fun onEndOfSpeech() {}

            override fun onPartialResults(partialResults: Bundle?) {
                if (!isActiveRecognizer(recognizer)) return
                val partial = partialResults?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull()?.trim().orEmpty()
                if (partial.isNotEmpty()) {
                    cancelUtteranceCommit()
                    state.update { it.copy(partialTranscript = speechAcc.updatePartial(partial, SystemClock.uptimeMillis())) }
                }
            }

            override fun onResults(results: Bundle?) {
                if (!isActiveRecognizer(recognizer)) return
                val segment = results?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull()?.trim().orEmpty()
                val rapidEmpty = segment.isEmpty() && isRapidEmptyFailure()
                val finalToEmit = speechAcc.onSegmentResult(segment, rapidFailure = rapidEmpty)
                if (finalToEmit == null) {
                    state.update { it.copy(partialTranscript = speechAcc.combinedText()) }
                    if (speechAcc.isAwaitingPauseGraceCommit() && (segment.isNotEmpty() || utteranceCommitRunnable == null)) {
                        scheduleUtteranceCommit(speechAcc.computeCommitDelayMs(SystemClock.uptimeMillis()))
                    }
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
        }
        recognitionListenerForTest = listener
        recognizer.setRecognitionListener(listener)
        speechRecognizer = recognizer
        return recognizer
    }

    private fun finishListening(finalText: String, errorMessage: String?) {
        restartRunnable?.let(mainHandler::removeCallbacks)
        restartPending = false
        cancelUtteranceCommit()
        state.update { it.copy(isListening = false, partialTranscript = "", rmsDb = 0f) }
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
}
