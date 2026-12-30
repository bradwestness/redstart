import Foundation

/// Supported wake-up push and smart speaker delivery transports on `redstart-server`.
enum PushTransportKind: String, CaseIterable, Identifiable, Sendable {
    case ntfy
    case webhook
    case unifiedpush
    case cast

    var id: String { rawValue }

    var displayLabel: String {
        switch self {
        case .ntfy: "ntfy"
        case .webhook: "Webhook"
        case .unifiedpush: "UnifiedPush"
        case .cast: "Google Cast"
        }
    }

    var labelPlaceholder: String {
        switch self {
        case .cast: "Office Nest Mini"
        case .webhook: "Home Webhook"
        case .unifiedpush: "Phone UnifiedPush"
        case .ntfy: "Tailnet ntfy"
        }
    }

    var urlPlaceholder: String {
        switch self {
        case .cast: "cast://192.168.1.42:8009"
        case .webhook: "https://hooks.my-tailnet.ts.net/redstart"
        case .unifiedpush: "https://ntfy.my-tailnet.ts.net/up..."
        case .ntfy: "https://ntfy.my-tailnet.ts.net/redstart"
        }
    }

    var supportsBearerToken: Bool {
        self != .cast
    }

    static func displayLabel(for rawKind: String) -> String {
        PushTransportKind(rawValue: rawKind.lowercased())?.displayLabel ?? rawKind
    }
}

struct PushEndpointItem: Codable, Equatable, Identifiable, Sendable {
    let id: String
    let label: String
    let kind: String
    let url: String
    let hasAuthToken: Bool
    let events: [String]
    let enabled: Bool
    let deviceId: String?
    let lastSentAt: Int64?
    let lastStatus: String?
    let lastError: String?

    enum CodingKeys: String, CodingKey {
        case id
        case label
        case kind
        case url
        case hasAuthToken = "has_auth_token"
        case events
        case enabled
        case deviceId = "device_id"
        case lastSentAt = "last_sent_at"
        case lastStatus = "last_status"
        case lastError = "last_error"
    }
}

struct PushEndpointsResponse: Codable, Equatable, Sendable {
    let hostId: String?
    let hostName: String?
    let hasEnabledEndpoints: Bool
    let endpoints: [PushEndpointItem]

    enum CodingKeys: String, CodingKey {
        case hostId = "host_id"
        case hostName = "host_name"
        case hasEnabledEndpoints = "has_enabled_endpoints"
        case endpoints
    }
}

struct PushTestOutcome: Codable, Equatable, Sendable {
    let ok: Bool
    let statusCode: Int?
    let message: String

    enum CodingKeys: String, CodingKey {
        case ok
        case statusCode = "status_code"
        case message
    }
}

struct PushUpsertPayload: Encodable, Equatable, Sendable {
    let id: String?
    let label: String
    let kind: String
    let url: String
    let authToken: String?
    let events: [String]
    let enabled: Bool
    let deviceId: String?

    enum CodingKeys: String, CodingKey {
        case id
        case label
        case kind
        case url
        case authToken = "auth_token"
        case events
        case enabled
        case deviceId = "device_id"
    }
}

struct DiscoveredCastSpeaker: Codable, Equatable, Identifiable, Sendable {
    let id: String
    let name: String
    let model: String
    let host: String
    let port: Int
    let url: String
}

struct TtsCapabilitiesInfo: Codable, Equatable, Sendable {
    let neuralConfigured: Bool
    let neuralHost: String?
    let osFallback: String?
    let ready: Bool

    enum CodingKeys: String, CodingKey {
        case neuralConfigured = "neural_configured"
        case neuralHost = "neural_host"
        case osFallback = "os_fallback"
        case ready
    }
}

struct SpeakerDiscoverResponse: Codable, Equatable, Sendable {
    let speakers: [DiscoveredCastSpeaker]
    let tts: TtsCapabilitiesInfo
    let savedCastCount: Int?

    enum CodingKeys: String, CodingKey {
        case speakers
        case tts
        case savedCastCount = "saved_cast_count"
    }
}

enum PushAndSpeakersParser {
    static let defaultPushEvents: [String] = [
        "permission",
        "elicitation",
        "turn_completed",
        "schedule",
        "notify",
        "watch",
    ]

    static func decodeEndpointsResponse(_ data: Data) throws -> PushEndpointsResponse {
        try JSONDecoder().decode(PushEndpointsResponse.self, from: data)
    }

    static func decodeSpeakerDiscoverResponse(_ data: Data) throws -> SpeakerDiscoverResponse {
        try JSONDecoder().decode(SpeakerDiscoverResponse.self, from: data)
    }

    static func decodeTestOutcome(_ data: Data) throws -> PushTestOutcome {
        try JSONDecoder().decode(PushTestOutcome.self, from: data)
    }

    static func formatTtsSummary(_ tts: TtsCapabilitiesInfo) -> String {
        if tts.neuralConfigured {
            let host = tts.neuralHost?.trimmingCharacters(in: .whitespacesAndNewlines)
            if let host, !host.isEmpty {
                return "TTS: neural (\(host))"
            }
            return "TTS: neural"
        }
        if let fallback = tts.osFallback?.trimmingCharacters(in: .whitespacesAndNewlines),
           !fallback.isEmpty
        {
            return "TTS: \(fallback)"
        }
        return "No local TTS engine detected on host"
    }

    static func extractServerError(_ data: Data) -> String? {
        guard !data.isEmpty else { return nil }
        if let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let err = obj["error"] as? String
        {
            let trimmed = err.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { return trimmed }
        }
        let raw = String(data: data, encoding: .utf8)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        if let raw, !raw.isEmpty {
            return String(raw.prefix(160))
        }
        return nil
    }
}
