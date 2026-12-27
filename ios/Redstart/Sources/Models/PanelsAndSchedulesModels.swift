import Foundation
import RedstartCore
import SwiftUI

/// Semantic styling helpers for Dynamic Agent Panels (`CoreSessionPanel` / `CorePanelBlock`).
enum PanelStyleHelpers {
    static func toneColor(_ tone: String, palette: RedstartPalette) -> Color {
        switch tone.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "ok", "success", "good", "green":
            return palette.okText
        case "warn", "warning", "amber", "yellow":
            return palette.warnText
        case "caution", "orange":
            return palette.cautionText
        case "err", "error", "danger", "bad", "red":
            return palette.errText
        case "info", "blue", "accent", "primary":
            return palette.infoText
        case "purple", "violet":
            return palette.purpleText
        default:
            return palette.primaryText
        }
    }

    static func sfSymbol(for iconSlug: String) -> String {
        switch iconSlug.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "activity", "pulse", "heart": "waveform.path.ecg"
        case "chart", "metrics", "bar-chart", "gauge": "chart.bar.fill"
        case "checklist", "list", "check", "tasks": "checklist"
        case "terminal", "shell", "console": "terminal"
        case "git", "branch", "diff": "arrow.triangle.branch"
        case "database", "db", "storage": "cylinder.split.1x2"
        case "shield", "lock", "security": "lock.shield"
        case "server", "cpu", "host": "server.rack"
        case "clock", "timer", "schedule": "clock"
        case "bug", "alert", "warning": "exclamationmark.triangle"
        case "flame", "fire": "flame.fill"
        case "table", "grid": "tablecells"
        case "code", "file": "chevron.left.forwardslash.chevron.right"
        case "globe", "web", "browser": "globe"
        default: "rectangle.3.group"
        }
    }

    static func sortedPanels(_ panels: [CoreSessionPanel]) -> [CoreSessionPanel] {
        panels.sorted { lhs, rhs in
            if lhs.sortOrder != rhs.sortOrder {
                return lhs.sortOrder < rhs.sortOrder
            }
            if lhs.updatedAt != rhs.updatedAt {
                return lhs.updatedAt > rhs.updatedAt
            }
            return lhs.panelId < rhs.panelId
        }
    }

    /// Computes the minimum safe live-refresh interval in seconds across all panels (clamped 5...300s).
    static func minimumRefreshIntervalSeconds(for panels: [CoreSessionPanel]) -> UInt32? {
        let secs = panels.compactMap(\.liveRefreshSecs).filter { $0 > 0 }
        guard let minVal = secs.min() else { return nil }
        return max(5, min(minVal, 300))
    }

    static func panel(_ panel: CoreSessionPanel, containsActionId actionId: String) -> Bool {
        for block in panel.liveBlocks + panel.blocks {
            if case .actions(_, let items) = block,
               items.contains(where: { $0.id == actionId })
            {
                return true
            }
        }
        return false
    }

    /// Removes a dismissed panel locally and invalidates any pre-dismiss in-flight `loadPanels()`
    /// snapshot so stale GET responses cannot resurrect the removed panel or leave `isLoading` stuck.
    static func applyLocalDismiss(
        panelId: String,
        panels: inout [CoreSessionPanel],
        loadFence: inout SheetLoadFence,
        loadFailed: inout Bool
    ) {
        loadFence.invalidatePending()
        loadFence.isLoading = false
        loadFailed = false
        panels.removeAll { $0.panelId == panelId }
    }
}

/// Captures the exact connection/host/session/cwd tuple under which a Dynamic Panel alert or mutation began.
struct PanelSessionContext: Equatable, Sendable {
    let epoch: UInt64
    let hostId: String
    let sessionId: String
    let cwd: String
}

/// Fenced pending confirmation for an interactive Dynamic Panel action.
struct PendingPanelAction: Identifiable, Sendable {
    let id = UUID()
    let panelId: String
    let action: CorePanelAction
    let value: String?
    let context: PanelSessionContext

    func isValid(in panels: [CoreSessionPanel], currentContext: PanelSessionContext?) -> Bool {
        guard currentContext == context,
              let panel = panels.first(where: { $0.panelId == panelId })
        else {
            return false
        }
        return PanelStyleHelpers.panel(panel, containsActionId: action.id)
    }
}

/// Fenced pending confirmation for dismissing a Dynamic Panel.
struct PendingPanelDismiss: Identifiable, Sendable {
    let id = UUID()
    let panel: CoreSessionPanel
    let context: PanelSessionContext

    func isValid(in panels: [CoreSessionPanel], currentContext: PanelSessionContext?) -> Bool {
        currentContext == context && panels.contains { $0.panelId == panel.panelId }
    }
}

/// Monotonic fence guarding Dynamic Panel mutations across session/host/epoch/cwd switches.
struct PanelMutationFence: Equatable, Sendable {
    private(set) var activeToken: UInt64?
    private(set) var nextToken: UInt64 = 0

    var isMutating: Bool { activeToken != nil }

    mutating func begin() -> UInt64? {
        guard activeToken == nil else { return nil }
        nextToken &+= 1
        activeToken = nextToken
        return nextToken
    }

    func isActive(token: UInt64) -> Bool {
        activeToken == token
    }

    @discardableResult
    mutating func finish(token: UInt64) -> Bool {
        guard activeToken == token else { return false }
        activeToken = nil
        return true
    }

    mutating func reset() {
        activeToken = nil
        nextToken &+= 1
    }
}

/// User-facing outcome banner produced by invoking a Dynamic Panel action or checklist toggle.
struct PanelActionFeedback: Equatable, Sendable {
    static let unsafeCommandMessage = "Suggested command failed safety validation."

    let ok: Bool
    let message: String
    let suggestedPrompt: String?
    let suggestedCommand: String?

    init(
        ok: Bool,
        message: String,
        suggestedPrompt: String? = nil,
        suggestedCommand: String? = nil
    ) {
        self.ok = ok
        self.message = message
        self.suggestedPrompt = suggestedPrompt
        self.suggestedCommand = suggestedCommand
    }

    /// Rejects any non-empty command that `coreSanitizeTerminalCommand` had to strip, truncate, or drop.
    static func validateSuggestedCommand(_ raw: String?) -> (hasCommand: Bool, validated: String?) {
        guard let raw else { return (false, nil) }
        let trimmedSpaces = raw.trimmingCharacters(in: CharacterSet(charactersIn: " "))
        guard !trimmedSpaces.isEmpty else { return (false, nil) }
        guard let sanitized = coreSanitizeTerminalCommand(raw: trimmedSpaces),
              sanitized == trimmedSpaces
        else {
            return (true, nil)
        }
        return (true, sanitized)
    }

    static func from(outcome: CorePanelActionOutcome?) -> PanelActionFeedback {
        guard let outcome else {
            return PanelActionFeedback(ok: false, message: "Panel action request failed.")
        }
        if !outcome.ok {
            let err = outcome.error?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return PanelActionFeedback(ok: false, message: err.isEmpty ? "Panel action failed." : err)
        }
        let mode = outcome.mode.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let prompt = outcome.prompt?.trimmingCharacters(in: .whitespacesAndNewlines)
        let (hasCommand, validatedCommand) = validateSuggestedCommand(outcome.command)
        let unsafeFeedback = PanelActionFeedback(ok: false, message: unsafeCommandMessage)

        switch mode {
        case "enqueued":
            return PanelActionFeedback(
                ok: true,
                message: "Sent panel action to agent.",
                suggestedCommand: validatedCommand
            )
        case "suggest_terminal", "suggest_command":
            if let validatedCommand {
                return PanelActionFeedback(
                    ok: true,
                    message: "Action suggested a terminal command.",
                    suggestedCommand: validatedCommand
                )
            }
            if hasCommand { return unsafeFeedback }
            return PanelActionFeedback(ok: true, message: "Suggested command sent to Private Shell.")
        case "updated":
            return PanelActionFeedback(
                ok: true,
                message: "Updated panel.",
                suggestedCommand: validatedCommand
            )
        default:
            if let validatedCommand {
                return PanelActionFeedback(
                    ok: true,
                    message: "Action suggested a terminal command.",
                    suggestedCommand: validatedCommand
                )
            }
            if hasCommand { return unsafeFeedback }
            if let prompt, !prompt.isEmpty {
                return PanelActionFeedback(
                    ok: true,
                    message: "Action ready to send to agent.",
                    suggestedPrompt: prompt
                )
            }
            return PanelActionFeedback(ok: true, message: "Updated panel.")
        }
    }
}

/// Cron presets, friendly schedule labels, and Markdown preview cleaning (matching Web UI & Android v0.10.1).
enum ScheduleCronPreset: String, CaseIterable, Identifiable, Sendable {
    case every15m
    case hourly
    case daily9am
    case weekdays9am
    case weeklyMon9am
    case custom

    var id: String { rawValue }

    var label: String {
        switch self {
        case .every15m: "Every 15 min"
        case .hourly: "Every hour"
        case .daily9am: "Daily at 9:00"
        case .weekdays9am: "Weekdays at 9:00"
        case .weeklyMon9am: "Mondays at 9:00"
        case .custom: "Custom cron"
        }
    }

    var cronExpression: String? {
        switch self {
        case .every15m: "*/15 * * * *"
        case .hourly: "0 * * * *"
        case .daily9am: "0 9 * * *"
        case .weekdays9am: "0 9 * * 1-5"
        case .weeklyMon9am: "0 9 * * 1"
        case .custom: nil
        }
    }

    static func match(cron: String) -> ScheduleCronPreset {
        let normalized = cron
            .split(whereSeparator: \.isWhitespace)
            .joined(separator: " ")
        for preset in allCases {
            if preset.cronExpression == normalized {
                return preset
            }
        }
        return .custom
    }
}

enum ScheduleFormatters {
    static func humanCronLabel(_ cronExpr: String) -> String {
        let fields = cronExpr.split(whereSeparator: \.isWhitespace).map(String.init)
        guard fields.count == 5 else { return cronExpr }
        let (minF, hourF, domF, monF, dowF) = (fields[0], fields[1], fields[2], fields[3], fields[4])

        if minF == "*" && hourF == "*" && domF == "*" && monF == "*" && dowF == "*" {
            return "Every minute"
        }
        if minF.hasPrefix("*/"), let step = Int(minF.dropFirst(2)),
           hourF == "*", domF == "*", monF == "*", dowF == "*" {
            return "Every \(step) min"
        }
        if let m = Int(minF), hourF == "*", domF == "*", monF == "*", dowF == "*" {
            return m == 0 ? "Every hour" : String(format: "Hourly at :%02d", m)
        }
        if let m = Int(minF), let h = Int(hourF), domF == "*", monF == "*" {
            let time = String(format: "%02d:%02d", h, m)
            switch dowF {
            case "*": return "Daily at \(time)"
            case "1-5": return "Weekdays at \(time)"
            case "0,6", "6,0": return "Weekends at \(time)"
            case "1": return "Mondays at \(time)"
            case "2": return "Tuesdays at \(time)"
            case "3": return "Wednesdays at \(time)"
            case "4": return "Thursdays at \(time)"
            case "5": return "Fridays at \(time)"
            case "6": return "Saturdays at \(time)"
            case "0", "7": return "Sundays at \(time)"
            default: break
            }
        }
        return cronExpr
    }

    /// Strips Markdown syntax (headings, bold/italic/code markers, pipe-table rules) for clean
    /// single/two-line schedule prompt and last-reply previews (parity with Web UI & Android v0.10.1).
    static func cleanPreviewText(_ raw: String, maxChars: Int = 160) -> String {
        let lines = raw
            .replacingOccurrences(of: "\r\n", with: "\n")
            .split(separator: "\n", omittingEmptySubsequences: true)
            .map { String($0).trimmingCharacters(in: .whitespaces) }
            .filter { line in
                // Drop pure Markdown table dividers like |---|---|
                let stripped = line.replacingOccurrences(of: "|", with: "")
                    .replacingOccurrences(of: "-", with: "")
                    .replacingOccurrences(of: ":", with: "")
                    .trimmingCharacters(in: .whitespaces)
                return !stripped.isEmpty
            }
            .map { line -> String in
                var s = line
                while s.hasPrefix("#") {
                    s.removeFirst()
                }
                if s.hasPrefix(">") {
                    s.removeFirst()
                }
                s = s.trimmingCharacters(in: .whitespaces)
                if s.hasPrefix("- ") || s.hasPrefix("* ") {
                    s.removeFirst(2)
                }
                s = s.replacingOccurrences(of: "**", with: "")
                    .replacingOccurrences(of: "__", with: "")
                    .replacingOccurrences(of: "`", with: "")
                    .replacingOccurrences(of: "|", with: " ")
                return s.trimmingCharacters(in: .whitespaces)
            }
            .filter { !$0.isEmpty }

        let joined = lines
            .joined(separator: " ")
            .split(whereSeparator: \.isWhitespace)
            .joined(separator: " ")
        guard joined.count > maxChars else { return joined }
        return String(joined.prefix(max(1, maxChars - 1))) + "…"
    }

    static func formatEpochTimestamp(_ secondsOrMs: Int64?, now: Date = Date()) -> String? {
        guard let raw = secondsOrMs, raw > 0 else { return nil }
        // Server schedule timestamps may be Unix seconds or milliseconds.
        let seconds = raw > 10_000_000_000 ? Double(raw) / 1000.0 : Double(raw)
        let target = Date(timeIntervalSince1970: seconds)
        let delta = Int(target.timeIntervalSince(now).rounded())
        if abs(delta) < 60 {
            return delta >= 0 ? "in <1m" : "just now"
        }
        let absMin = abs(delta) / 60
        if absMin < 60 {
            return delta >= 0 ? "in \(absMin)m" : "\(absMin)m ago"
        }
        let absHours = absMin / 60
        if absHours < 48 {
            return delta >= 0 ? "in \(absHours)h" : "\(absHours)h ago"
        }
        let absDays = absHours / 24
        return delta >= 0 ? "in \(absDays)d" : "\(absDays)d ago"
    }
}

/// Fenced create/edit presentation target for `ScheduleEditorSheet`.
struct ScheduleEditorTarget: Identifiable, Sendable {
    let id = UUID()
    let hostId: String
    let existing: CoreScheduledTask?
}

/// Fenced delete confirmation payload for a local scheduled task.
struct PendingDeleteSchedule: Identifiable, Sendable {
    let task: CoreScheduledTask
    let hostId: String
    let epoch: UInt64
    var id: String { "\(hostId):\(task.id)" }
}

enum ScheduleActionRoute: Equatable, Sendable {
    case local
    case remote(hostId: String)
    case invalid(String)
}

/// Validates local vs. remote routing for fleet schedule actions so non-self actions with a
/// blank, reserved (`self`/`local`), or self-matching `hostId` never target the local host.
enum ScheduleActionRouter {
    static let invalidRemoteHostIdMessage = "Invalid or missing remote host ID."

    static func resolve(
        hostId: String?,
        isSelf: Bool,
        selfHostIds: [String?] = [],
        selfHostNames: [String?] = []
    ) -> ScheduleActionRoute {
        if isSelf {
            return .local
        }
        let trimmed = hostId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !trimmed.isEmpty,
              trimmed.caseInsensitiveCompare("self") != .orderedSame,
              trimmed.caseInsensitiveCompare("local") != .orderedSame
        else {
            return .invalid(invalidRemoteHostIdMessage)
        }
        for rawId in selfHostIds {
            let candidate = rawId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            if !candidate.isEmpty && trimmed == candidate {
                return .invalid(invalidRemoteHostIdMessage)
            }
        }
        for rawName in selfHostNames {
            let candidate = rawName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            if !candidate.isEmpty && trimmed.caseInsensitiveCompare(candidate) == .orderedSame {
                return .invalid(invalidRemoteHostIdMessage)
            }
        }
        return .remote(hostId: trimmed)
    }
}

/// Monotonic fence guarding Scheduled Task mutations across host/epoch/scope switches.
struct ScheduleMutationFence: Equatable, Sendable {
    static let contextChangedWhileSavingMessage =
        "Connection or host changed while saving. Please retry."

    private(set) var activeToken: UInt64?
    private(set) var nextToken: UInt64 = 0

    var isMutating: Bool { activeToken != nil }

    mutating func begin() -> UInt64? {
        guard activeToken == nil else { return nil }
        nextToken &+= 1
        activeToken = nextToken
        return nextToken
    }

    func isActive(token: UInt64) -> Bool {
        activeToken == token
    }

    @discardableResult
    mutating func finish(token: UInt64) -> Bool {
        guard activeToken == token else { return false }
        activeToken = nil
        return true
    }

    mutating func reset() {
        activeToken = nil
        nextToken &+= 1
    }
}
