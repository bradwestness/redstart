import Foundation
import RedstartCore

enum TimelineItemKind: Equatable, Hashable, Sendable {
    case userMessage
    case assistantMessage
    case thought
    case toolCall(toolCallId: String, title: String, kind: String?, status: String, detail: String?)
    case systemNotice
}

struct TimelineItem: Identifiable, Equatable, Hashable, Sendable {
    let id: String
    var kind: TimelineItemKind
    var text: String
    var isStreaming: Bool = false

    static func user(id: String = UUID().uuidString, text: String) -> TimelineItem {
        TimelineItem(id: id, kind: .userMessage, text: text)
    }

    static func assistant(
        id: String = UUID().uuidString,
        text: String,
        isStreaming: Bool = false
    ) -> TimelineItem {
        TimelineItem(id: id, kind: .assistantMessage, text: text, isStreaming: isStreaming)
    }

    static func thought(
        id: String = UUID().uuidString,
        text: String,
        isStreaming: Bool = false
    ) -> TimelineItem {
        TimelineItem(id: id, kind: .thought, text: text, isStreaming: isStreaming)
    }

    static func notice(id: String = UUID().uuidString, text: String) -> TimelineItem {
        TimelineItem(id: id, kind: .systemNotice, text: text)
    }
}

struct PendingPermission: Identifiable, Equatable, Hashable, Sendable {
    let requestId: UInt64
    let requestIdJson: String
    let sessionId: String
    let title: String
    let options: [PermissionOption]
    let questions: [UserQuestionInfo]

    var id: String { requestIdJson.isEmpty ? "\(requestId)" : requestIdJson }
}

struct PendingElicitation: Identifiable, Equatable, Hashable, Sendable {
    let requestIdJson: String
    let sessionId: String
    let mode: String
    let message: String
    let elicitationId: String?
    let url: String?
    let fields: [ElicitationFieldInfo]

    var id: String { elicitationId ?? requestIdJson }
}

struct SessionUsageState: Equatable, Sendable {
    var usedTokens: UInt64?
    var maxTokens: UInt64?
    var costAmount: Double?
    var costCurrency: String?
    var rateLimitUtilization: Double?

    var contextPercent: Int? {
        guard let used = usedTokens, let max = maxTokens, max > 0 else { return nil }
        return Int((Double(used) / Double(max) * 100.0).rounded()).clamped(to: 0...100)
    }
}

enum ReconnectBannerState: Equatable, Sendable {
    case hidden
    case reconnecting(attempt: Int, message: String)
    case disconnected(message: String)
}

/// Pure, deterministic timeline reducer shared by live WebSocket events and snapshot hydration.
enum TimelineMutationReducer {
    static func appendUserDelta(_ items: inout [TimelineItem], text: String) {
        guard !text.isEmpty else { return }
        if let last = items.last, last.kind == .userMessage {
            items[items.count - 1].text += text
        } else {
            items.append(.user(text: text))
        }
    }

    /// Formats the user-visible bubble text for a `queued_dispatched` notification, falling back
    /// to an attachment count summary when a queued/steered prompt had attachments but no text.
    static func queuedDispatchedDisplayText(body: String, attachmentsJson: String?) -> String? {
        let trimmed = body.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty {
            return body
        }
        guard let attachmentsJson,
              let data = attachmentsJson.data(using: .utf8),
              let arr = try? JSONSerialization.jsonObject(with: data) as? [Any],
              !arr.isEmpty
        else {
            return nil
        }
        let count = arr.count
        return "[Attached \(count) item\(count == 1 ? "" : "s")]"
    }

    /// Appends a dispatched queued/steered user prompt as its own `.userMessage` item without
    /// concatenating onto a prior user message or duplicating an identical trailing user prompt.
    static func appendQueuedDispatchedUserMessage(_ items: inout [TimelineItem], text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        if let last = items.last,
           last.kind == .userMessage,
           last.text.trimmingCharacters(in: .whitespacesAndNewlines) == trimmed
        {
            return
        }
        items.append(.user(text: text))
    }

    static func appendAssistantDelta(_ items: inout [TimelineItem], text: String) {
        guard !text.isEmpty else { return }
        if let last = items.last, last.kind == .assistantMessage, last.isStreaming {
            items[items.count - 1].text += text
        } else {
            items.append(.assistant(text: text, isStreaming: true))
        }
    }

    static func appendThoughtDelta(_ items: inout [TimelineItem], text: String) {
        guard !text.isEmpty else { return }
        if let last = items.last, last.kind == .thought, last.isStreaming {
            items[items.count - 1].text += text
        } else {
            items.append(.thought(text: text, isStreaming: true))
        }
    }

    static func upsertToolCall(
        _ items: inout [TimelineItem],
        toolCallId: String,
        title: String,
        kind: String?,
        status: String,
        detail: String?
    ) {
        let payload = TimelineItemKind.toolCall(
            toolCallId: toolCallId,
            title: title,
            kind: kind,
            status: status,
            detail: detail
        )
        if let idx = items.lastIndex(where: {
            if case .toolCall(let existingId, _, _, _, _) = $0.kind {
                return existingId == toolCallId
            }
            return false
        }) {
            var existingDetail = detail
            if case .toolCall(_, _, _, _, let oldDetail) = items[idx].kind,
               (detail?.isEmpty ?? true) {
                existingDetail = oldDetail
            }
            items[idx].kind = .toolCall(
                toolCallId: toolCallId,
                title: title.isEmpty ? items[idx].text : title,
                kind: kind,
                status: status,
                detail: existingDetail
            )
        } else {
            items.append(TimelineItem(id: "tool-\(toolCallId)", kind: payload, text: title))
        }
    }

    static func finishStreamingItems(_ items: inout [TimelineItem]) {
        for idx in items.indices where items[idx].isStreaming {
            items[idx].isStreaming = false
        }
    }

    /// Normalizes a slash command name to have a single leading `"/"` (or `nil` if blank).
    static func normalizedSlashCommandName(_ raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let stripped = trimmed.drop(while: { $0 == "/" })
        guard !stripped.isEmpty else { return nil }
        return "/\(stripped)"
    }

    /// Normalizes and deduplicates slash commands coming from either live ACP events (raw names)
    /// or session snapshots (already `/`-prefixed).
    static func normalizeSlashCommands(_ raw: [SlashCommandInfo]) -> [SlashCommandInfo] {
        var seen = Set<String>()
        return raw.compactMap { cmd in
            guard let name = normalizedSlashCommandName(cmd.name),
                  seen.insert(name).inserted
            else {
                return nil
            }
            return SlashCommandInfo(name: name, description: cmd.description)
        }
    }

    /// Converts a server `CoreSessionSnapshot` into renderable `TimelineItem`s.
    static func mapSnapshotItems(_ rawItems: [CoreSnapshotItem]) -> [TimelineItem] {
        var result: [TimelineItem] = []
        result.reserveCapacity(rawItems.count)
        for item in rawItems {
            switch item.kind.lowercased() {
            case "user":
                if !item.body.isEmpty {
                    result.append(.user(id: item.id, text: item.body))
                }
            case "assistant", "agent":
                if !item.thought.isEmpty {
                    result.append(.thought(id: "\(item.id)-thought", text: item.thought))
                }
                if !item.body.isEmpty {
                    result.append(.assistant(id: item.id, text: item.body))
                }
            case "thought":
                let content = item.thought.isEmpty ? item.body : item.thought
                if !content.isEmpty {
                    result.append(.thought(id: item.id, text: content))
                }
            case "tool", "tool_call":
                let callId = item.toolCallId ?? item.id
                let title = item.title?.isEmpty == false ? item.title! : "Tool call"
                result.append(TimelineItem(
                    id: item.id,
                    kind: .toolCall(
                        toolCallId: callId,
                        title: title,
                        kind: item.toolKind,
                        status: item.status ?? "completed",
                        detail: item.detail ?? (item.body.isEmpty ? nil : item.body)
                    ),
                    text: title
                ))
            default:
                if !item.body.isEmpty {
                    result.append(.notice(id: item.id, text: item.body))
                }
            }
        }
        return result
    }
}

private extension Comparable {
    func clamped(to range: ClosedRange<Self>) -> Self {
        min(max(self, range.lowerBound), range.upperBound)
    }
}
