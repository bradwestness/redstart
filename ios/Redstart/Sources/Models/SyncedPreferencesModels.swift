import AVFoundation
import Foundation

/// Action taken when sending a message while the active agent turn is still running.
enum BusySendMode: String, CaseIterable, Identifiable, Sendable {
    case queue
    case interrupt

    var id: String { rawValue }

    var label: String {
        switch self {
        case .queue: "Queue"
        case .interrupt: "Interrupt"
        }
    }

    var wireQueueMode: String {
        switch self {
        case .queue: "queue"
        case .interrupt: "steer"
        }
    }
}

/// Auto-archive threshold (in days) for idle, unpinned sessions synced across hosts.
enum AutoArchiveDays: Int, CaseIterable, Identifiable, Sendable {
    case off = 0
    case seven = 7
    case fourteen = 14
    case thirty = 30

    var id: Int { rawValue }

    var label: String {
        switch self {
        case .off: "Off"
        case .seven: "7d"
        case .fourteen: "14d"
        case .thirty: "30d"
        }
    }

    var wireValue: String { String(rawValue) }
}

/// Snapshot of user preferences synced with `redstart-server` (`/api/fleet/prefs`).
struct SyncedPrefsSnapshot: Equatable, Sendable {
    var theme: ThemePreference = .system
    var busySendMode: BusySendMode = .queue
    var autoArchiveDays: AutoArchiveDays = .off
    var conciseMode: Bool = false
    var pttAutoSend: Bool = true
    var pttRawAudio: Bool = false
    var spokenRepliesEnabled: Bool = true
    var ttsVoiceIdentifier: String = ""
    var ttsSpeechRate: Double = 1.0
}

struct FleetPrefsResponse: Codable, Equatable, Sendable {
    let prefs: [String: String]
    let hasMultipleHosts: Bool?

    enum CodingKeys: String, CodingKey {
        case prefs
        case hasMultipleHosts = "has_multiple_hosts"
    }
}

struct FleetSyncResponse: Codable, Equatable, Sendable {
    let peersSynced: Int?
    let peersFailed: Int?

    enum CodingKeys: String, CodingKey {
        case peersSynced = "peers_synced"
        case peersFailed = "peers_failed"
    }
}

enum SyncedPrefsCodec {
    static let minSpeechRateMultiplier: Double = 0.8
    static let maxSpeechRateMultiplier: Double = 1.5

    static let conciseModeSystemPrompt =
        "Keep responses concise, direct, and easy to skim or hear read aloud on mobile. "
        + "Lead with the answer or action taken, avoid filler, and keep code snippets focused."

    static func clampSpeechRateMultiplier(_ value: Double) -> Double {
        guard value.isFinite else { return 1.0 }
        return min(max(value, minSpeechRateMultiplier), maxSpeechRateMultiplier)
    }

    static func avSpeechRate(for multiplier: Double) -> Float {
        let clamped = clampSpeechRateMultiplier(multiplier)
        let scaled = AVSpeechUtteranceDefaultSpeechRate * Float(clamped)
        return min(max(scaled, AVSpeechUtteranceMinimumSpeechRate), AVSpeechUtteranceMaximumSpeechRate)
    }

    static func configureUtterance(
        _ utterance: AVSpeechUtterance,
        voiceIdentifier: String,
        rateMultiplier: Double
    ) {
        utterance.rate = avSpeechRate(for: rateMultiplier)
        let trimmed = voiceIdentifier.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty, let voice = AVSpeechSynthesisVoice(identifier: trimmed) {
            utterance.voice = voice
        }
    }

    static func availableVoicesForCurrentLanguage() -> [AVSpeechSynthesisVoice] {
        let langPrefix = Locale.current.language.languageCode?.identifier.lowercased() ?? "en"
        let all = AVSpeechSynthesisVoice.speechVoices()
        let matching = all.filter { $0.language.lowercased().hasPrefix(langPrefix) }
        let pool = matching.isEmpty ? all : matching
        var seenIds = Set<String>()
        return pool
            .filter { seenIds.insert($0.identifier).inserted }
            .sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
    }

    static func applyRemotePrefs(_ map: [String: String], to snapshot: inout SyncedPrefsSnapshot) {
        if let rawTheme = map["theme"], let parsed = ThemePreference(rawValue: rawTheme) {
            snapshot.theme = parsed
        }
        if let rawBusy = map["busy_send_mode"], let parsed = BusySendMode(rawValue: rawBusy) {
            snapshot.busySendMode = parsed
        }
        if let rawDays = map["auto_archive_days"],
           let intDays = Int(rawDays),
           let parsed = AutoArchiveDays(rawValue: intDays)
        {
            snapshot.autoArchiveDays = parsed
        }
        if let rawConcise = map["concise_mode"], let val = parseBool(rawConcise) {
            snapshot.conciseMode = val
        }
        if let rawPtt = map["ptt_auto_send"], let val = parseBool(rawPtt) {
            snapshot.pttAutoSend = val
        }
        if let rawAudio = map["ptt_raw_audio"], let val = parseBool(rawAudio) {
            snapshot.pttRawAudio = val
        }
        if let rawVoice = map["voice_replies"], let val = parseBool(rawVoice) {
            snapshot.spokenRepliesEnabled = val
        }
        if let rawVoiceId = map["tts_voice"] {
            snapshot.ttsVoiceIdentifier = rawVoiceId.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        if let rawRate = map["tts_rate"], let parsed = Double(rawRate), parsed.isFinite {
            snapshot.ttsSpeechRate = clampSpeechRateMultiplier(parsed)
        }
    }

    static func formatSpeechRateWireValue(_ multiplier: Double) -> String {
        String(format: "%.2f", clampSpeechRateMultiplier(multiplier))
    }

    static func formatSyncSummary(_ response: FleetSyncResponse) -> String {
        let synced = response.peersSynced ?? 0
        let failed = response.peersFailed ?? 0
        if synced == 0 && failed == 0 {
            return "Settings saved on this host."
        }
        if failed > 0 {
            return "Synced with \(synced) host(s); \(failed) unreachable."
        }
        return "Synced settings with \(synced) peer host(s)."
    }

    private static func parseBool(_ raw: String) -> Bool? {
        switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "true", "1": true
        case "false", "0": false
        default: nil
        }
    }
}
