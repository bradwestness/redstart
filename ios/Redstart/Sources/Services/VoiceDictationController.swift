import AVFoundation
import Foundation
import Observation
import Speech

/// `@MainActor` controller managing native on-device/online Push-to-Talk dictation
/// (`AVAudioEngine` + `SFSpeechRecognizer`) and spoken TTS replies (`AVSpeechSynthesizer`).
@MainActor
@Observable
final class VoiceDictationController {
    var state: VoiceDictationState = .idle
    var audioLevel: Double = 0.0

    @ObservationIgnored private let audioEngine = AVAudioEngine()
    @ObservationIgnored private var recognitionRequest: SFSpeechAudioBufferRecognitionRequest?
    @ObservationIgnored private var recognitionTask: SFSpeechRecognitionTask?
    @ObservationIgnored private let speechSynthesizer = AVSpeechSynthesizer()
    @ObservationIgnored private var sessionGen: UInt64 = 0
    @ObservationIgnored private var draftBeforeStart: String = ""
    @ObservationIgnored private var onTranscriptUpdate: ((String) -> Void)?
    @ObservationIgnored private var hasInputTap = false
    @ObservationIgnored private var audioSessionActive = false

    nonisolated static func isValidInputFormat(sampleRate: Double, channelCount: AVAudioChannelCount) -> Bool {
        sampleRate.isFinite && sampleRate > 0 && channelCount > 0
    }

    nonisolated static func canSpeak(in state: VoiceDictationState) -> Bool {
        switch state {
        case .idle, .error:
            true
        case .requestingPermission, .listening:
            false
        }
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
        sessionGen &+= 1
        let myGen = sessionGen
        draftBeforeStart = currentDraft
        self.onTranscriptUpdate = onTranscriptUpdate
        state = .requestingPermission

        Task { [weak self] in
            guard let self else { return }
            let authorized = await self.requestSpeechAndMicPermissions()
            guard self.sessionGen == myGen else { return }
            guard authorized else {
                self.onTranscriptUpdate = nil
                self.state = .error("Enable Microphone & Speech Recognition in iOS Settings to use voice dictation.")
                return
            }
            self.beginRecognition(generation: myGen, lockedHandsFree: lockedHandsFree)
        }
    }

    func lockHandsFree() {
        if case .listening(let transcript, false) = state {
            state = .listening(transcript: transcript, lockedHandsFree: true)
        }
    }

    func finishDictation() {
        guard state.isListening || state == .requestingPermission else { return }
        sessionGen &+= 1
        stopAudioPipeline(cancelRecognition: false)
        state = .idle
        audioLevel = 0
        onTranscriptUpdate = nil
    }

    func cancelDictation() {
        let restore = draftBeforeStart
        let callback = onTranscriptUpdate
        sessionGen &+= 1
        stopAudioPipeline(cancelRecognition: true)
        state = .idle
        audioLevel = 0
        onTranscriptUpdate = nil
        callback?(restore)
    }

    func speakText(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, Self.canSpeak(in: state) else { return }
        if speechSynthesizer.isSpeaking {
            speechSynthesizer.stopSpeaking(at: .immediate)
        }
        let audioSession = AVAudioSession.sharedInstance()
        try? audioSession.setCategory(.playback, mode: .spokenAudio, options: [.duckOthers])
        try? audioSession.setActive(true)
        let utterance = AVSpeechUtterance(string: trimmed)
        utterance.rate = AVSpeechUtteranceDefaultSpeechRate
        speechSynthesizer.speak(utterance)
    }

    func stopSpeaking() {
        if speechSynthesizer.isSpeaking {
            speechSynthesizer.stopSpeaking(at: .immediate)
        }
    }

    private func requestSpeechAndMicPermissions() async -> Bool {
        let speechStatus = await withCheckedContinuation { continuation in
            SFSpeechRecognizer.requestAuthorization { status in
                continuation.resume(returning: status)
            }
        }
        guard speechStatus == .authorized else { return false }

        let micGranted = await AVAudioApplication.requestRecordPermission()
        return micGranted
    }

    private func beginRecognition(generation: UInt64, lockedHandsFree: Bool) {
        guard let recognizer = SFSpeechRecognizer(locale: Locale.current), recognizer.isAvailable else {
            sessionGen &+= 1
            onTranscriptUpdate = nil
            state = .error("Speech recognition is currently unavailable on this device.")
            return
        }

        stopSpeaking()
        if hasInputTap || audioEngine.isRunning || recognitionRequest != nil || recognitionTask != nil || audioSessionActive {
            stopAudioPipeline(cancelRecognition: true)
        }

        do {
            let audioSession = AVAudioSession.sharedInstance()
            try audioSession.setCategory(.record, mode: .measurement, options: [.duckOthers])
            try audioSession.setActive(true, options: .notifyOthersOnDeactivation)
            audioSessionActive = true

            let inputNode = audioEngine.inputNode
            let format = inputNode.outputFormat(forBus: 0)
            guard Self.isValidInputFormat(sampleRate: format.sampleRate, channelCount: format.channelCount) else {
                sessionGen &+= 1
                stopAudioPipeline(cancelRecognition: true)
                onTranscriptUpdate = nil
                audioLevel = 0
                state = .error("Microphone input format is unavailable.")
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
                        let locked = self.state.isLockedHandsFree
                        self.state = .listening(transcript: text, lockedHandsFree: locked)
                        let merged = VoiceTranscriptMerger.merge(prefix: self.draftBeforeStart, spoken: text)
                        self.onTranscriptUpdate?(merged)
                    }
                    if isFinal || errMsg != nil {
                        self.sessionGen &+= 1
                        self.stopAudioPipeline(cancelRecognition: false)
                        self.onTranscriptUpdate = nil
                        if let errMsg, text == nil {
                            self.state = .error(errMsg)
                        } else {
                            self.state = .idle
                        }
                        self.audioLevel = 0
                    }
                }
            }
        } catch {
            sessionGen &+= 1
            stopAudioPipeline(cancelRecognition: true)
            onTranscriptUpdate = nil
            audioLevel = 0
            state = .error("Microphone capture failed: \(error.localizedDescription)")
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
