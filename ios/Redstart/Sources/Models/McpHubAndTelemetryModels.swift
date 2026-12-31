import Foundation

/// Public projection of a managed MCP Hub server returned by `GET /api/mcp-hub/servers`.
struct McpHubServerItem: Codable, Equatable, Identifiable, Sendable {
    let id: String
    let name: String
    let transport: String
    let endpointUrl: String?
    let stdioCommand: String?
    let authMode: String
    let hasTokens: Bool
    let hasBearerToken: Bool
    let status: String
    let needsReconnect: Bool
    let lastError: String?
    let attachDefault: Bool
    let shareWithFleet: Bool
    let enabled: Bool
    let proxyPath: String

    enum CodingKeys: String, CodingKey {
        case id
        case name
        case transport
        case endpointUrl = "endpoint_url"
        case stdioCommand = "stdio_command"
        case authMode = "auth_mode"
        case hasTokens = "has_tokens"
        case hasBearerToken = "has_bearer_token"
        case status
        case needsReconnect = "needs_reconnect"
        case lastError = "last_error"
        case attachDefault = "attach_default"
        case shareWithFleet = "share_with_fleet"
        case enabled
        case proxyPath = "proxy_path"
    }
}

struct McpHubListResponse: Codable, Equatable, Sendable {
    let servers: [McpHubServerItem]
    let hostName: String?
    let hasMeshPeers: Bool?
    let callbackUrl: String?

    enum CodingKeys: String, CodingKey {
        case servers
        case hostName = "host_name"
        case hasMeshPeers = "has_mesh_peers"
        case callbackUrl = "callback_url"
    }
}

struct McpHubUpsertPayload: Encodable, Equatable, Sendable {
    let id: String?
    let name: String
    let transport: String
    let endpointUrl: String?
    let stdioCommand: String?
    let authMode: String
    let bearerToken: String?
    let attachDefault: Bool
    let shareWithFleet: Bool
    let enabled: Bool

    enum CodingKeys: String, CodingKey {
        case id
        case name
        case transport
        case endpointUrl = "endpoint_url"
        case stdioCommand = "stdio_command"
        case authMode = "auth_mode"
        case bearerToken = "bearer_token"
        case attachDefault = "attach_default"
        case shareWithFleet = "share_with_fleet"
        case enabled
    }
}

struct McpHubOAuthStartResponse: Codable, Equatable, Sendable {
    let authorizeUrl: String?
    let error: String?

    enum CodingKeys: String, CodingKey {
        case authorizeUrl = "authorize_url"
        case error
    }
}

/// Per-turn performance and token telemetry returned by `GET /api/sessions/{id}/telemetry`.
struct TurnTelemetryItem: Codable, Equatable, Identifiable, Sendable {
    let id: Int64
    let sessionId: String
    let turnIndex: Int64
    let agentId: String?
    let modelId: String?
    let stopReason: String?
    let startedAtMs: Int64
    let completedAtMs: Int64
    let ttftMs: Int64?
    let durationMs: Int64
    let thinkingMs: Int64
    let streamingMs: Int64
    let toolMs: Int64
    let toolCount: Int64
    let inputTokens: Int64?
    let outputTokens: Int64
    let thoughtTokens: Int64
    let cachedReadTokens: Int64?
    let costAmount: Double?
    let costCurrency: String?
    let isEstimated: Bool
    let activeTpsX10: Int64?
    let e2eTpsX10: Int64?
    let sparklineTpsX10: [Int64]

    enum CodingKeys: String, CodingKey {
        case id
        case sessionId = "session_id"
        case turnIndex = "turn_index"
        case agentId = "agent_id"
        case modelId = "model_id"
        case stopReason = "stop_reason"
        case startedAtMs = "started_at_ms"
        case completedAtMs = "completed_at_ms"
        case ttftMs = "ttft_ms"
        case durationMs = "duration_ms"
        case thinkingMs = "thinking_ms"
        case streamingMs = "streaming_ms"
        case toolMs = "tool_ms"
        case toolCount = "tool_count"
        case inputTokens = "input_tokens"
        case outputTokens = "output_tokens"
        case thoughtTokens = "thought_tokens"
        case cachedReadTokens = "cached_read_tokens"
        case costAmount = "cost_amount"
        case costCurrency = "cost_currency"
        case isEstimated = "is_estimated"
        case activeTpsX10 = "active_tps_x10"
        case e2eTpsX10 = "e2e_tps_x10"
        case sparklineTpsX10 = "sparkline_tps_x10"
    }
}

struct SessionTelemetryResponse: Codable, Equatable, Sendable {
    let sessionId: String
    let turns: [TurnTelemetryItem]

    enum CodingKeys: String, CodingKey {
        case sessionId = "session_id"
        case turns
    }
}

enum TelemetryFormatter {
    static func formatDurationMs(_ ms: Int64) -> String {
        let clamped = max(0, ms)
        if clamped < 1_000 {
            return "\(clamped)ms"
        }
        let totalSecs = Double(clamped) / 1_000.0
        if totalSecs < 60.0 {
            return String(format: "%.1fs", totalSecs)
        }
        let mins = Int(totalSecs) / 60
        let secs = Int(totalSecs) % 60
        return "\(mins)m \(secs)s"
    }

    static func formatTpsX10(_ x10: Int64?) -> String? {
        guard let x10, x10 > 0 else { return nil }
        return String(format: "%.1f tok/s", Double(x10) / 10.0)
    }

    static func formatCost(amount: Double?, currency: String?) -> String? {
        guard let amount, amount.isFinite, amount > 0 else { return nil }
        let sym = (currency?.uppercased() == "USD" || currency == nil) ? "$" : "\(currency!) "
        if amount < 0.01 {
            return String(format: "%@%.4f", sym, amount)
        }
        return String(format: "%@%.2f", sym, amount)
    }

    static func phaseFractions(for turn: TurnTelemetryItem) -> (thinking: Double, streaming: Double, tool: Double) {
        let t = max(0.0, Double(turn.thinkingMs))
        let s = max(0.0, Double(turn.streamingMs))
        let o = max(0.0, Double(turn.toolMs))
        let sum = t + s + o
        guard sum > 0 else { return (0, 0, 0) }
        return (t / sum, s / sum, o / sum)
    }

    static func statusLabel(for server: McpHubServerItem) -> String {
        if !server.enabled { return "Paused" }
        if server.needsReconnect { return "Needs Auth" }
        switch server.status.lowercased() {
        case "connected", "ready", "ok": return "Connected"
        case "needs_auth", "auth_expired": return "Needs Auth"
        case "error": return "Error"
        default: return server.status.capitalized
        }
    }
}
