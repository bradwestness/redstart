import AVFoundation
import Foundation
import Observation
import RedstartCore

/// Pure helper validating and encoding recorded audio clips into bounded ACP audio attachments.
enum AudioClipEncoder {
    static let maxAudioBytes = 8 * 1024 * 1024
    static let maxDurationSeconds: Double = 120.0

    static func encodeBoundedAudioData(
        _ data: Data,
        mimeType: String = "audio/mp4",
        durationSeconds: Double,
        displayName: String? = nil
    ) -> Result<PendingComposerAttachment, AttachmentEncodeError> {
        guard !data.isEmpty else {
            return .failure(.unreadableFile("audio clip"))
        }
        guard data.count <= maxAudioBytes else {
            return .failure(.fileTooLarge(limitLabel: "8 MB"))
        }
        let clampedDuration = max(0.1, min(durationSeconds.isFinite ? durationSeconds : 0.1, maxDurationSeconds))
        let name = displayName ?? "Voice Clip (\(formatDuration(clampedDuration)))"
        let attachment = PromptAudioAttachment(
            mimeType: mimeType,
            dataBase64: data.base64EncodedString()
        )
        return .success(
            PendingComposerAttachment(
                displayName: name,
                byteCount: data.count,
                kind: .audio(attachment, durationSeconds: clampedDuration)
            )
        )
    }

    static func formatDuration(_ seconds: Double) -> String {
        let total = max(0, Int(seconds.rounded()))
        let mins = total / 60
        let secs = total % 60
        return mins > 0 ? String(format: "%d:%02d", mins, secs) : "\(secs)s"
    }
}

/// Native `AVAudioRecorder` controller for direct audio clip attachments (`ptt_raw_audio`).
@MainActor
@Observable
final class AudioClipRecorder {
    private(set) var isRecording = false
    private(set) var elapsedSeconds: Double = 0
    private(set) var errorMessage: String?

    @ObservationIgnored private var recorder: AVAudioRecorder?
    @ObservationIgnored private var recordingUrl: URL?
    @ObservationIgnored private var startedAt: Date?
    @ObservationIgnored private var timerTask: Task<Void, Never>?

    func startRecording() async -> Bool {
        stopAndCleanup(discardFile: true)
        errorMessage = nil

        let granted = await AVAudioApplication.requestRecordPermission()
        guard granted else {
            errorMessage = "Microphone permission is required to record audio clips."
            return false
        }

        let audioSession = AVAudioSession.sharedInstance()
        do {
            try audioSession.setCategory(.record, mode: .measurement, options: [.duckOthers])
            try audioSession.setActive(true, options: .notifyOthersOnDeactivation)
        } catch {
            errorMessage = "Could not activate audio session: \(error.localizedDescription)"
            return false
        }

        let tempUrl = FileManager.default.temporaryDirectory
            .appendingPathComponent("redstart-clip-\(UUID().uuidString).m4a")
        let settings: [String: Any] = [
            AVFormatIDKey: Int(kAudioFormatMPEG4AAC),
            AVSampleRateKey: 24_000,
            AVNumberOfChannelsKey: 1,
            AVEncoderAudioQualityKey: AVAudioQuality.medium.rawValue,
        ]

        do {
            let rec = try AVAudioRecorder(url: tempUrl, settings: settings)
            rec.prepareToRecord()
            guard rec.record() else {
                try? FileManager.default.removeItem(at: tempUrl)
                errorMessage = "Audio recorder failed to start."
                return false
            }
            recorder = rec
            recordingUrl = tempUrl
            startedAt = Date()
            elapsedSeconds = 0
            isRecording = true

            timerTask = Task { [weak self] in
                while !Task.isCancelled {
                    try? await Task.sleep(for: .milliseconds(250))
                    guard let self, self.isRecording, let start = self.startedAt else { break }
                    let elapsed = Date().timeIntervalSince(start)
                    self.elapsedSeconds = elapsed
                    if elapsed >= AudioClipEncoder.maxDurationSeconds {
                        break
                    }
                }
            }
            return true
        } catch {
            try? FileManager.default.removeItem(at: tempUrl)
            errorMessage = "Failed to initialize audio recorder: \(error.localizedDescription)"
            return false
        }
    }

    func finishRecording() -> Result<PendingComposerAttachment, AttachmentEncodeError>? {
        guard isRecording, let url = recordingUrl else { return nil }
        let duration = startedAt.map { Date().timeIntervalSince($0) } ?? elapsedSeconds
        stopAndCleanup(discardFile: false)
        defer { try? FileManager.default.removeItem(at: url) }

        guard let data = try? Data(contentsOf: url) else {
            return .failure(.unreadableFile("voice clip"))
        }
        return AudioClipEncoder.encodeBoundedAudioData(
            data,
            mimeType: "audio/mp4",
            durationSeconds: duration
        )
    }

    func cancelRecording() {
        stopAndCleanup(discardFile: true)
    }

    private func stopAndCleanup(discardFile: Bool) {
        timerTask?.cancel()
        timerTask = nil
        recorder?.stop()
        recorder = nil
        isRecording = false
        startedAt = nil
        elapsedSeconds = 0
        if discardFile, let url = recordingUrl {
            try? FileManager.default.removeItem(at: url)
        }
        recordingUrl = nil
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }
}
