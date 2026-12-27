import Foundation

/// Execution status of a collapsed run of consecutive tools and agent thoughts.
enum ToolGroupStatus: Equatable, Hashable, Sendable {
    case active
    case done
    case error
}

/// Top-level renderable timeline row after collapsing consecutive tool/thought runs.
enum TimelineDisplayEntry: Identifiable, Equatable, Hashable, Sendable {
    case single(TimelineItem)
    case activityGroup(
        id: String,
        items: [TimelineItem],
        summary: String,
        toolCount: Int,
        status: ToolGroupStatus
    )

    var id: String {
        switch self {
        case .single(let item):
            return item.id
        case .activityGroup(let id, _, _, _, _):
            return id
        }
    }
}

/// Groups consecutive `.toolCall` and `.thought` timeline items into compact, stable
/// expandable summary runs matching Redstart Web UI and Android (`ToolGroup.kt`).
enum ToolRunGrouper {
    private enum ToolCategory {
        case read
        case edit
        case command
        case other
    }

    private static let editKinds: Set<String> = ["edit", "write", "delete"]
    private static let editPrefixes = ["edit ", "write ", "create ", "patch ", "modify ", "delete "]
    private static let readKinds: Set<String> = ["read", "search", "list"]
    private static let readPrefixes = ["file ", "read ", "view ", "list ", "find ", "search "]
    private static let cmdKinds: Set<String> = ["execute", "bash", "shell", "command"]
    private static let cmdPrefixes = ["run ", "exec ", "grep ", "git ", "cargo ", "bash ", "./", "sh "]

    private static let compactVerbPrefixes = [
        "File ", "Read ", "Edit ", "Write ", "Create ", "View ", "Delete ", "Patch ",
    ]

    static func group(items: [TimelineItem], isGenerating: Bool) -> [TimelineDisplayEntry] {
        guard !items.isEmpty else { return [] }

        var output: [TimelineDisplayEntry] = []
        output.reserveCapacity(items.count)

        var run: [(index: Int, item: TimelineItem)] = []
        let lastIndex = items.count - 1

        func flushRun() {
            guard let first = run.first else { return }
            let summary = summarize(run: run, isGenerating: isGenerating, lastTimelineIndex: lastIndex)
            output.append(.activityGroup(
                id: "grp:\(first.item.id)",
                items: run.map(\.item),
                summary: summary.text,
                toolCount: summary.toolCount,
                status: summary.status
            ))
            run.removeAll(keepingCapacity: true)
        }

        for (index, item) in items.enumerated() {
            switch item.kind {
            case .toolCall, .thought:
                run.append((index: index, item: item))
            case .userMessage, .assistantMessage, .systemNotice:
                flushRun()
                output.append(.single(item))
            }
        }
        flushRun()
        return output
    }

    static func formatCompactToolTitle(_ rawTitle: String) -> String {
        let trimmed = rawTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.contains("/") || trimmed.contains("\\") else { return trimmed }

        let matchedPrefix = compactVerbPrefixes.first {
            trimmed.lowercased().hasPrefix($0.lowercased())
        } ?? ""
        let prefix = matchedPrefix.isEmpty
            ? ""
            : String(trimmed.prefix(matchedPrefix.count))
        let candidate = String(trimmed.dropFirst(prefix.count))
            .trimmingCharacters(in: .whitespaces)

        if candidate.contains(" ") && !candidate.hasPrefix("/") && !candidate.hasPrefix("~") {
            return trimmed
        }

        let normalized = candidate
            .replacingOccurrences(of: "\\", with: "/")
            .trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        let parts = normalized.split(separator: "/").map(String.init)
        guard parts.count >= 2 else { return trimmed }

        let fileName = parts[parts.count - 1]
        let parent = parts[parts.count - 2]
        let hint = parts.count > 2 ? "…/\(parent)" : parent
        return prefix.isEmpty ? "\(fileName) · \(hint)" : "\(prefix)\(fileName) · \(hint)"
    }

    // MARK: - Classification & Summarization

    private struct GroupSummary {
        let text: String
        let toolCount: Int
        let status: ToolGroupStatus
    }

    private static func summarize(
        run: [(index: Int, item: TimelineItem)],
        isGenerating: Bool,
        lastTimelineIndex: Int
    ) -> GroupSummary {
        var reads = 0
        var edits = 0
        var cmds = 0
        var others = 0
        var failed = 0
        var thoughts = 0
        var totalTools = 0
        var activeToolTitle: String?

        for entry in run {
            switch entry.item.kind {
            case .toolCall(_, let title, let kind, let status, _):
                totalTools += 1
                if isFailedStatus(status) {
                    failed += 1
                }
                if !isDoneStatus(status) {
                    activeToolTitle = title
                } else {
                    switch classifyTool(kind: kind, title: title) {
                    case .read: reads += 1
                    case .edit: edits += 1
                    case .command: cmds += 1
                    case .other: others += 1
                    }
                }
            case .thought:
                if !entry.item.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    thoughts += 1
                }
            case .userMessage, .assistantMessage, .systemNotice:
                break
            }
        }

        let isThinking = isGenerating
            && activeToolTitle == nil
            && run.last?.index == lastTimelineIndex
            && run.last?.item.kind == .thought

        var parts: [String] = []
        if reads > 0 { parts.append(reads == 1 ? "Read 1 file" : "Read \(reads) files") }
        if edits > 0 { parts.append(edits == 1 ? "Edited 1 file" : "Edited \(edits) files") }
        if cmds > 0 { parts.append(cmds == 1 ? "Ran 1 command" : "Ran \(cmds) commands") }
        if others > 0 { parts.append(others == 1 ? "1 tool" : "\(others) tools") }

        if let activeTitle = activeToolTitle {
            let compact = formatCompactToolTitle(activeTitle)
            parts.append(compact.isEmpty ? "Running tool…" : compact)
        } else if isThinking {
            parts.append("Thinking…")
        }

        if failed > 0 && activeToolTitle == nil {
            parts.append("\(failed) failed")
        }

        let summaryText: String
        if !parts.isEmpty {
            summaryText = parts.joined(separator: " · ")
        } else if thoughts > 0 {
            summaryText = thoughts == 1 ? "Thought" : "Thought (\(thoughts))"
        } else {
            summaryText = "\(run.count) steps"
        }

        let status: ToolGroupStatus
        if activeToolTitle != nil || isThinking {
            status = .active
        } else if failed > 0 {
            status = .error
        } else {
            status = .done
        }

        return GroupSummary(text: summaryText, toolCount: totalTools, status: status)
    }

    private static func classifyTool(kind: String?, title: String) -> ToolCategory {
        let normKind = (kind ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let normTitle = title.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()

        if editKinds.contains(normKind) || editPrefixes.contains(where: { normTitle.hasPrefix($0) }) {
            return .edit
        }
        if readKinds.contains(normKind) || readPrefixes.contains(where: { normTitle.hasPrefix($0) }) {
            return .read
        }
        if cmdKinds.contains(normKind) || cmdPrefixes.contains(where: { normTitle.hasPrefix($0) }) {
            return .command
        }
        return .other
    }

    private static func isDoneStatus(_ status: String) -> Bool {
        let norm = status.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return norm == "completed"
            || norm == "done"
            || norm == "ok"
            || norm == "cancelled"
            || norm == "canceled"
            || norm == "failed"
            || norm == "error"
    }

    private static func isFailedStatus(_ status: String) -> Bool {
        let norm = status.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return norm == "failed" || norm == "error"
    }
}
