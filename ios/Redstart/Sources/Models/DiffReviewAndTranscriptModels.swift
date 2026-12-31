import Foundation
import RedstartCore

/// A single line-anchored inline diff review comment staged by tapping a diff row.
struct InlineDiffComment: Identifiable, Equatable, Sendable {
    let id: String
    let filePath: String
    let lineNumber: Int?
    let side: String
    let linePreview: String
    let comment: String

    init(
        id: String = UUID().uuidString,
        filePath: String,
        lineNumber: Int?,
        side: String,
        linePreview: String,
        comment: String
    ) {
        self.id = id
        self.filePath = filePath
        self.lineNumber = lineNumber
        self.side = side
        self.linePreview = linePreview
        self.comment = comment
    }
}

/// Compact working-tree diff summary shown in the clickable Turn Changes Pill (`+N -M`).
struct TurnChangesSummary: Equatable, Sendable {
    let fileCount: Int
    let added: Int
    let removed: Int

    static func from(files: [CoreGitFileChange]) -> TurnChangesSummary? {
        guard !files.isEmpty else { return nil }
        var added = 0
        var removed = 0
        for file in files {
            added += max(0, Int(file.added))
            removed += max(0, Int(file.removed))
        }
        return TurnChangesSummary(fileCount: files.count, added: added, removed: removed)
    }
}

enum InlineDiffReviewFormatter {
    static func formatCommentsForComposer(
        _ comments: [InlineDiffComment],
        existingDraft: String = ""
    ) -> String {
        let valid = comments.filter {
            !$0.comment.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }
        guard !valid.isEmpty else { return existingDraft }

        var lines: [String] = ["Please address these inline diff review comments:"]
        for item in valid {
            let loc: String = {
                if let num = item.lineNumber {
                    return "\(item.filePath):\(num)"
                }
                return item.filePath
            }()
            let cleanComment = item.comment.trimmingCharacters(in: .whitespacesAndNewlines)
            lines.append("- `\(loc)`: \(cleanComment)")
            let snippet = item.linePreview.trimmingCharacters(in: .whitespacesAndNewlines)
            if !snippet.isEmpty {
                let bounded = String(snippet.prefix(120))
                lines.append("  > `\(bounded)`")
            }
        }
        let block = lines.joined(separator: "\n")
        let trimmedDraft = existingDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmedDraft.isEmpty {
            return block
        }
        return "\(trimmedDraft)\n\n\(block)"
    }
}

enum TranscriptMarkdownExporter {
    static func renderMarkdown(
        title: String,
        hostName: String?,
        agentName: String?,
        cwd: String,
        items: [TimelineItem]
    ) -> String {
        let heading = title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? "Redstart Session Transcript"
            : title.trimmingCharacters(in: .whitespacesAndNewlines)
        var out: [String] = ["# \(heading)", ""]

        var meta: [String] = []
        if let host = hostName?.trimmingCharacters(in: .whitespacesAndNewlines), !host.isEmpty {
            meta.append("Host: `\(host)`")
        }
        if let agent = agentName?.trimmingCharacters(in: .whitespacesAndNewlines), !agent.isEmpty {
            meta.append("Agent: `\(agent)`")
        }
        let cleanCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        if !cleanCwd.isEmpty {
            meta.append("Workspace: `\(cleanCwd)`")
        }
        if !meta.isEmpty {
            out.append(meta.joined(separator: " · "))
            out.append("")
        }

        for item in items {
            let body = item.text.trimmingCharacters(in: .whitespacesAndNewlines)
            switch item.kind {
            case .userMessage:
                guard !body.isEmpty else { continue }
                out.append("## User")
                out.append("")
                out.append(body)
                out.append("")
            case .assistantMessage:
                guard !body.isEmpty else { continue }
                out.append("## Assistant")
                out.append("")
                out.append(body)
                out.append("")
            case .thought:
                guard !body.isEmpty else { continue }
                out.append("<details><summary>Thought</summary>")
                out.append("")
                out.append(body)
                out.append("")
                out.append("</details>")
                out.append("")
            case .toolCall(_, let title, _, let status, let detail):
                let label = title.trimmingCharacters(in: .whitespacesAndNewlines)
                let cleanStatus = status.trimmingCharacters(in: .whitespacesAndNewlines)
                let suffix = cleanStatus.isEmpty ? "" : " (\(cleanStatus))"
                out.append("> **Tool:** \(label.isEmpty ? "Tool call" : label)\(suffix)")
                let detailText = (detail ?? body).trimmingCharacters(in: .whitespacesAndNewlines)
                if !detailText.isEmpty {
                    let preview = String(detailText.prefix(400)).replacingOccurrences(of: "\n", with: "\n> ")
                    out.append("> \(preview)")
                }
                out.append("")
            case .systemNotice:
                guard !body.isEmpty else { continue }
                out.append("> *\(body)*")
                out.append("")
            }
        }
        return out.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines) + "\n"
    }
}

struct SessionHandoffRequestPayload: Encodable, Equatable, Sendable {
    let targetAgentId: String
    let sourceAgentId: String?
    let cwd: String?
    let note: String?
    let maxTurns: Int
    let autoSend: Bool

    enum CodingKeys: String, CodingKey {
        case targetAgentId = "target_agent_id"
        case sourceAgentId = "source_agent_id"
        case cwd
        case note
        case maxTurns = "max_turns"
        case autoSend = "auto_send"
    }
}

struct SessionHandoffResponse: Codable, Equatable, Sendable {
    let sessionId: String
    let agentId: String
    let agentLabel: String
    let cwd: String
    let title: String
    let handoffParentId: String
    let remoteHostId: String?
    let remoteHostName: String?
    let seeded: Bool
    let seedPrompt: String

    enum CodingKeys: String, CodingKey {
        case sessionId = "session_id"
        case agentId = "agent_id"
        case agentLabel = "agent_label"
        case cwd
        case title
        case handoffParentId = "handoff_parent_id"
        case remoteHostId = "remote_host_id"
        case remoteHostName = "remote_host_name"
        case seeded
        case seedPrompt = "seed_prompt"
    }
}
