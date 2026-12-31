import Foundation

enum LspSeverityLevel: String, Codable, Equatable, CaseIterable, Sendable {
    case error
    case warning
    case information
    case hint

    var label: String {
        switch self {
        case .error: "Error"
        case .warning: "Warning"
        case .information: "Info"
        case .hint: "Hint"
        }
    }

    var systemImage: String {
        switch self {
        case .error: "xmark.octagon.fill"
        case .warning: "exclamationmark.triangle.fill"
        case .information: "info.circle.fill"
        case .hint: "lightbulb.fill"
        }
    }
}

struct LspDiagnosticEntry: Codable, Equatable, Identifiable, Sendable {
    let path: String
    let line: Int
    let col: Int
    let endLine: Int?
    let endCol: Int?
    let severity: LspSeverityLevel
    let code: String?
    let source: String?
    let message: String

    var id: String { "\(path):\(line):\(col):\(severity.rawValue):\(message)" }

    enum CodingKeys: String, CodingKey {
        case path
        case line
        case col
        case endLine = "end_line"
        case endCol = "end_col"
        case severity
        case code
        case source
        case message
    }
}

struct LspFileDiagSummary: Codable, Equatable, Identifiable, Sendable {
    let path: String
    let errors: Int
    let warnings: Int
    let infos: Int
    let hints: Int

    var id: String { path }
}

struct LspDiagnosticsPayload: Codable, Equatable, Sendable {
    let language: String?
    let serverName: String?
    let available: Bool
    let totalErrors: Int
    let totalWarnings: Int
    let truncated: Bool
    let files: [LspFileDiagSummary]
    let items: [LspDiagnosticEntry]

    enum CodingKeys: String, CodingKey {
        case language
        case serverName = "server_name"
        case available
        case totalErrors = "total_errors"
        case totalWarnings = "total_warnings"
        case truncated
        case files
        case items
    }
}

struct LspActiveServerEntry: Codable, Equatable, Identifiable, Sendable {
    let language: String
    let serverName: String
    let alive: Bool
    let idleSecs: Int

    var id: String { "\(language):\(serverName)" }

    enum CodingKeys: String, CodingKey {
        case language
        case serverName = "server_name"
        case alive
        case idleSecs = "idle_secs"
    }
}

struct LspWorkspaceStatusPayload: Codable, Equatable, Sendable {
    let detectedLanguage: String?
    let availableServer: String?
    let activeServers: [LspActiveServerEntry]

    enum CodingKeys: String, CodingKey {
        case detectedLanguage = "detected_language"
        case availableServer = "available_server"
        case activeServers = "active_servers"
    }
}

enum LspDiagnosticsHelper {
    static func filter(
        items: [LspDiagnosticEntry],
        severityFilter: LspSeverityLevel?
    ) -> [LspDiagnosticEntry] {
        guard let severityFilter else { return items }
        return items.filter { $0.severity == severityFilter }
    }

    static func diagnostics(
        forFile filePath: String,
        in payload: LspDiagnosticsPayload
    ) -> [LspDiagnosticEntry] {
        let normalized = filePath.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !normalized.isEmpty else { return [] }
        return payload.items.filter { item in
            item.path == normalized || item.path.hasSuffix("/\(normalized)") || normalized.hasSuffix("/\(item.path)")
        }
    }

    static func summaryBadge(errors: Int, warnings: Int) -> String? {
        var parts: [String] = []
        if errors > 0 { parts.append("\(errors) err") }
        if warnings > 0 { parts.append("\(warnings) warn") }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }
}
