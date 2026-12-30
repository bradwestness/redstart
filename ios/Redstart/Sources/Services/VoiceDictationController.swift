import AVFoundation
import Foundation
import Observation
import Speech

/// `@MainActor` controller managing native on-device/online Push-to-Talk dictation,
/// continuous Hands-Free auto-endpointed listening (`AVAudioEngine` + `SFSpeechRecognizer`),
/// and streaming sentence-by-sentence TTS playback (`AVSpeechSynthesizer`).
@MainActor
@Observable
final class VoiceDictationController {
    var state: VoiceDictationState = .idle
    var audioLevel: Double = 0.0
    var isSpeaking: Bool = false
    @ObservationIgnored var preferredVoiceIdentifier: String = ""
    @ObservationIgnored var speechRateMultiplier: Double = 1.0

    @ObservationIgnored var onSpeechQueueDrained: (() -> Void)?

    @ObservationIgnored private let audioEngine = AVAudioEngine()
    @ObservationIgnored private var recognitionRequest: SFSpeechAudioBufferRecognitionRequest?
    @ObservationIgnored private var recognitionTask: SFSpeechRecognitionTask?
    @ObservationIgnored private let speechSynthesizer = AVSpeechSynthesizer()
    @ObservationIgnored private let speechDelegateProxy = SpeechSynthesizerDelegateProxy()
    @ObservationIgnored private var sessionGen: UInt64 = 0
    @ObservationIgnored private var speechGen: UInt64 = 0
    @ObservationIgnored private var nextUtteranceId: UInt64 = 0
    @ObservationIgnored private var activeUtteranceIds: Set<UInt64> = []
    @ObservationIgnored private var draftBeforeStart: String = ""
    @ObservationIgnored private var latestTranscript: String = ""
    @ObservationIgnored private var onTranscriptUpdate: ((String) -> Void)?
    @ObservationIgnored private var onFinalUtterance: ((String) -> Void)?
    @ObservationIgnored private var onRecognitionError: ((String) -> Void)?
    @ObservationIgnored private var silenceTimeoutSeconds: TimeInterval?
    @ObservationIgnored private var silenceTimerTask: Task<Void, Never>?
    @ObservationIgnored private var hasInputTap = false
    @ObservationIgnored private var audioSessionActive = false
    @ObservationIgnored private(set) var playbackAudioSessionActive = false

    init() {
        speechSynthesizer.delegate = speechDelegateProxy
        speechDelegateProxy.onUtteranceFinished = { [weak self] gen, utteranceId in
            Task { @MainActor [weak self] in
                self?.handleUtteranceEnded(generation: gen, utteranceId: utteranceId)
            }
        }
    }

    nonisolated static func isValidInputFormat(sampleRate: Double, channelCount: AVAudioChannelCount) -> Bool {
        sampleRate.isFinite && sampleRate > 0 && channelCount > 0
    }

    enum RecognitionTerminalOutcome: Equatable, Sendable {
        case deliverFinal(String)
        case reportError(String)
        case idle
    }

    nonisolated static func canSpeak(in state: VoiceDictationState) -> Bool {
        switch state {
        case .idle, .error:
            true
        case .requestingPermission, .listening:
            false
        }
    }

    nonisolated static func shouldDeactivatePlaybackSession(
        playbackAudioSessionActive: Bool,
        recordAudioSessionActive: Bool,
        isSpeaking: Bool,
        state: VoiceDictationState
    ) -> Bool {
        playbackAudioSessionActive
            && !recordAudioSessionActive
            && !isSpeaking
            && !state.isListening
            && state != .requestingPermission
    }

    nonisolated static func resolveRecognitionTerminalOutcome(
        finalText: String,
        errorMessage: String?,
        hasFinalCallback: Bool
    ) -> RecognitionTerminalOutcome {
        let trimmed = finalText.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty, hasFinalCallback {
            return .deliverFinal(trimmed)
        }
        if let errorMessage, trimmed.isEmpty {
            return .reportError(errorMessage)
        }
        if hasFinalCallback {
            return .deliverFinal("")
        }
        return .idle
    }

    func startDictation(
        currentDraft: String,
        lockedHandsFree: Bool,
        onTranscriptUpdate: @escaping (String) -> Void
    ) {
        if state.isListening {
            if lockedHandsFree && !state.isLockedHandsFree {
                lockHandsFree()
            }
            return
        }

        stopSpeaking()
        cancelSilenceTimer()
        sessionGen &+= 1
        let myGen = sessionGen
        draftBeforeStart = currentDraft
        latestTranscript = ""
        self.onTranscriptUpdate = onTranscriptUpdate
        self.onFinalUtterance = nil
        self.onRecognitionError = nil
        self.silenceTimeoutSeconds = nil
        state = .requestingPermission

        Task { [weak self] in
            guard let self else { return }
            let authorized = await self.requestSpeechAndMicPermissions()
            guard self.sessionGen == myGen else { return }
            guard authorized else {
                self.clearCallbacks()
                self.state = .error("Enable Microphone & Speech Recognition in iOS Settings to use voice dictation.")
                return
            }
            self.beginRecognition(generation: myGen, lockedHandsFree: lockedHandsFree, playAndRecord: false)
        }
    }

    /// Starts continuous hands-free speech capture that automatically finalizes after a short
    /// post-speech silence window (or immediately on `finishHandsFreeUtterance()`).
    func startHandsFreeListening(
        silenceTimeoutSeconds: TimeInterval = 1.65,
        onFinalUtterance: @escaping (String) -> Void,
        onError: @escaping (String) -> Void
    ) {
        stopSpeaking()
        cancelSilenceTimer()
        if state.isListening || state == .requestingPermission {
            stopAudioPipeline(cancelRecognition: true)
        }

        sessionGen &+= 1
        let myGen = sessionGen
        draftBeforeStart = ""
        latestTranscript = ""
        self.onTranscriptUpdate = nil
        self.onFinalUtterance = onFinalUtterance
        self.onRecognitionError = onError
        self.silenceTimeoutSeconds = max(0.6, silenceTimeoutSeconds)
        state = .requestingPermission

        Task { [weak self] in
            guard let self else { return }
            let authorized = await self.requestSpeechAndMicPermissions()
            guard self.sessionGen == myGen else { return }
            guard authorized else {
                let errCb = self.onRecognitionError
                self.clearCallbacks()
                let msg = "Enable Microphone & Speech Recognition in iOS Settings to use Hands-Free Mode."
                self.state = .error(msg)
                errCb?(msg)
                return
            }
            self.beginRecognition(generation: myGen, lockedHandsFree: true, playAndRecord: true)
        }
    }

    /// Immediately finalizes the active hands-free utterance and delivers any captured transcript.
    func finishHandsFreeUtterance() {
        guard state.isListening || state == .requestingPermission else { return }
        let captured = latestTranscript.trimmingCharacters(in: .whitespacesAndNewlines)
        let finalCallback = onFinalUtterance
        sessionGen &+= 1
        cancelSilenceTimer()
        stopAudioPipeline(cancelRecognition: false)
        clearCallbacks()
        latestTranscript = ""
        state = .idle
        audioLevel = 0
        finalCallback?(captured)
    }

    func lockHandsFree() {
        if case .listening(let transcript, false) = state {
            state = .listening(transcript: transcript, lockedHandsFree: true)
        }
    }

    func finishDictation() {
        guard state.isListening || state == .requestingPermission else { return }
        sessionGen &+= 1
        cancelSilenceTimer()
        stopAudioPipeline(cancelRecognition: false)
        clearCallbacks()
        latestTranscript = ""
        state = .idle
        audioLevel = 0
    }

    func cancelDictation() {
        let restore = draftBeforeStart
        let callback = onTranscriptUpdate
        sessionGen &+= 1
        cancelSilenceTimer()
        stopAudioPipeline(cancelRecognition: true)
        clearCallbacks()
        latestTranscript = ""
        state = .idle
        audioLevel = 0
        callback?(restore)
    }

    /// Speaks a single standalone utterance, replacing any active speech immediately.
    func speakText(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, Self.canSpeak(in: state) else { return }
        stopSpeaking(deactivateAudioSession: false)
        enqueueSpeech(trimmed)
    }

    /// Appends a clean sentence chunk onto the live `AVSpeechSynthesizer` queue without
    /// cutting off previously queued sentences (used for streaming Hands-Free responses).
    func enqueueSpeech(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, Self.canSpeak(in: state) else { return }

        let audioSession = AVAudioSession.sharedInstance()
        try? audioSession.setCategory(.playback, mode: .spokenAudio, options: [.duckOthers])
        try? audioSession.setActive(true)
        playbackAudioSessionActive = true

        nextUtteranceId &+= 1
        let utteranceId = nextUtteranceId
        let gen = speechGen
        activeUtteranceIds.insert(utteranceId)
        isSpeaking = true

        let utterance = TrackedSpeechUtterance(string: trimmed, generation: gen, utteranceId: utteranceId)
        SyncedPrefsCodec.configureUtterance(
            utterance,
            voiceIdentifier: preferredVoiceIdentifier,
            rateMultiplier: speechRateMultiplier
        )
        speechSynthesizer.speak(utterance)
    }

    func stopSpeaking(deactivateAudioSession: Bool = true) {
        speechGen &+= 1
        activeUtteranceIds.removeAll()
        isSpeaking = false
        if speechSynthesizer.isSpeaking || speechSynthesizer.isPaused {
            speechSynthesizer.stopSpeaking(at: .immediate)
        }
        if deactivateAudioSession {
            deactivatePlaybackAudioSessionIfIdle()
        }
    }

    func handleUtteranceEnded(generation: UInt64, utteranceId: UInt64) {
        guard generation == speechGen else { return }
        activeUtteranceIds.remove(utteranceId)
        if activeUtteranceIds.isEmpty {
            isSpeaking = false
            onSpeechQueueDrained?()
            deactivatePlaybackAudioSessionIfIdle()
        }
    }

    private func deactivatePlaybackAudioSessionIfIdle() {
        guard Self.shouldDeactivatePlaybackSession(
            playbackAudioSessionActive: playbackAudioSessionActive,
            recordAudioSessionActive: audioSessionActive,
            isSpeaking: isSpeaking,
            state: state
        ) else {
            return
        }
        playbackAudioSessionActive = false
        let audioSession = AVAudioSession.sharedInstance()
        try? audioSession.setActive(false, options: .notifyOthersOnDeactivation)
        try? audioSession.setCategory(.ambient, mode: .default)
    }

    private func clearCallbacks() {
        onTranscriptUpdate = nil
        onFinalUtterance = nil
        onRecognitionError = nil
        silenceTimeoutSeconds = nil
    }

    private func cancelSilenceTimer() {
        silenceTimerTask?.cancel()
        silenceTimerTask = nil
    }

    private func rescheduleSilenceEndpointTimer(generation: UInt64) {
        guard let timeout = silenceTimeoutSeconds,
              !latestTranscript.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        else {
            return
        }
        cancelSilenceTimer()
        let nanos = UInt64(timeout * 1_000_000_000)
        silenceTimerTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: nanos)
            guard !Task.isCancelled, let self, self.sessionGen == generation else { return }
            self.finishHandsFreeUtterance()
        }
    }

    private func requestSpeechAndMicPermissions() async -> Bool {
        let speechStatus = await withCheckedContinuation { continuation in
            SFSpeechRecognizer.requestAuthorization { status in
                continuation.resume(returning: status)
            }
        }
        guard speechStatus == .authorized else { return false }
        return await AVAudioApplication.requestRecordPermission()
    }

    private func beginRecognition(generation: UInt64, lockedHandsFree: Bool, playAndRecord: Bool) {
        guard let recognizer = SFSpeechRecognizer(locale: Locale.current), recognizer.isAvailable else {
            let errCb = onRecognitionError
            sessionGen &+= 1
            clearCallbacks()
            let msg = "Speech recognition is currently unavailable on this device."
            state = .error(msg)
            deactivatePlaybackAudioSessionIfIdle()
            errCb?(msg)
            return
        }

        stopSpeaking(deactivateAudioSession: false)
        if hasInputTap || audioEngine.isRunning || recognitionRequest != nil || recognitionTask != nil || audioSessionActive {
            stopAudioPipeline(cancelRecognition: true)
        }

        do {
            let audioSession = AVAudioSession.sharedInstance()
            if playAndRecord {
                try audioSession.setCategory(
                    .playAndRecord,
                    mode: .voiceChat,
                    options: [.defaultToSpeaker, .handsFreeBluetoothHfp, .allowBluetoothA2DP]
                )
            } else {
                try audioSession.setCategory(.record, mode: .measurement, options: [.duckOthers])
            }
            try audioSession.setActive(true, options: .notifyOthersOnDeactivation)
            audioSessionActive = true
            playbackAudioSessionActive = false

            let inputNode = audioEngine.inputNode
            let format = inputNode.outputFormat(forBus: 0)
            guard Self.isValidInputFormat(sampleRate: format.sampleRate, channelCount: format.channelCount) else {
                let errCb = onRecognitionError
                sessionGen &+= 1
                stopAudioPipeline(cancelRecognition: true)
                clearCallbacks()
                audioLevel = 0
                let msg = "Microphone input format is unavailable."
                state = .error(msg)
                errCb?(msg)
                return
            }

            let request = SFSpeechAudioBufferRecognitionRequest()
            request.shouldReportPartialResults = true
            if recognizer.supportsOnDeviceRecognition {
                request.requiresOnDeviceRecognition = true
            }
            recognitionRequest = request

            if hasInputTap {
                inputNode.removeTap(onBus: 0)
                hasInputTap = false
            }
            inputNode.installTap(onBus: 0, bufferSize: 1024, format: format) { [weak self] buffer, _ in
                request.append(buffer)
                let rms = Self.computeNormalizedRms(buffer: buffer)
                Task { @MainActor [weak self] in
                    guard let self, self.sessionGen == generation else { return }
                    self.audioLevel = rms
                }
            }
            hasInputTap = true

            audioEngine.prepare()
            try audioEngine.start()
            state = .listening(transcript: "", lockedHandsFree: lockedHandsFree)

            recognitionTask = recognizer.recognitionTask(with: request) { [weak self] result, error in
                let text = result?.bestTranscription.formattedString
                let isFinal = result?.isFinal ?? false
                let errMsg = error?.localizedDescription
                Task { @MainActor [weak self] in
                    guard let self, self.sessionGen == generation else { return }
                    if let text {
                        self.latestTranscript = text
                        let locked = self.state.isLockedHandsFree
                        self.state = .listening(transcript: text, lockedHandsFree: locked)
                        if let onUpdate = self.onTranscriptUpdate {
                            let merged = VoiceTranscriptMerger.merge(prefix: self.draftBeforeStart, spoken: text)
                            onUpdate(merged)
                        }
                        if self.silenceTimeoutSeconds != nil {
                            self.rescheduleSilenceEndpointTimer(generation: generation)
                        }
                    }
                    if isFinal || errMsg != nil {
                        let finalText = (text ?? self.latestTranscript).trimmingCharacters(in: .whitespacesAndNewlines)
                        let finalCb = self.onFinalUtterance
                        let errCb = self.onRecognitionError
                        let outcome = Self.resolveRecognitionTerminalOutcome(
                            finalText: finalText,
                            errorMessage: errMsg,
                            hasFinalCallback: finalCb != nil
                        )
                        self.sessionGen &+= 1
                        self.cancelSilenceTimer()
                        self.stopAudioPipeline(cancelRecognition: false)
                        self.clearCallbacks()
                        self.latestTranscript = ""
                        self.audioLevel = 0
                        switch outcome {
                        case .deliverFinal(let delivered):
                            self.state = .idle
                            finalCb?(delivered)
                        case .reportError(let message):
                            self.state = .error(message)
                            errCb?(message)
                        case .idle:
                            self.state = .idle
                        }
                    }
                }
            }
        } catch {
            let errCb = onRecognitionError
            sessionGen &+= 1
            stopAudioPipeline(cancelRecognition: true)
            clearCallbacks()
            audioLevel = 0
            let msg = "Microphone capture failed: \(error.localizedDescription)"
            state = .error(msg)
            deactivatePlaybackAudioSessionIfIdle()
            errCb?(msg)
        }
    }

    private func stopAudioPipeline(cancelRecognition: Bool) {
        let shouldReset = audioEngine.isRunning || hasInputTap
        if audioEngine.isRunning {
            audioEngine.stop()
        }
        if hasInputTap {
            audioEngine.inputNode.removeTap(onBus: 0)
            hasInputTap = false
        }
        if shouldReset {
            audioEngine.reset()
        }
        recognitionRequest?.endAudio()
        if cancelRecognition {
            recognitionTask?.cancel()
        } else {
            recognitionTask?.finish()
        }
        recognitionRequest = nil
        recognitionTask = nil
        if audioSessionActive {
            audioSessionActive = false
            let audioSession = AVAudioSession.sharedInstance()
            try? audioSession.setActive(false, options: .notifyOthersOnDeactivation)
            try? audioSession.setCategory(.ambient, mode: .default)
        }
    }

    private nonisolated static func computeNormalizedRms(buffer: AVAudioPCMBuffer) -> Double {
        guard let channelData = buffer.floatChannelData?[0] else { return 0 }
        let count = Int(buffer.frameLength)
        guard count > 0 else { return 0 }
        var sum: Float = 0
        for i in 0..<count {
            let sample = channelData[i]
            sum += sample * sample
        }
        let rms = sqrt(sum / Float(count))
        return min(max(Double(rms) * 8.0, 0.0), 1.0)
    }
}
