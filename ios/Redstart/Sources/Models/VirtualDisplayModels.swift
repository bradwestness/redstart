import CoreGraphics
import Foundation
import RedstartCore
import SwiftUI

enum VirtualDisplayControlMode: String, Sendable {
    case agentAutonomous = "agent_autonomous"
    case humanControl = "human_control"
    case paused = "paused"

    var label: String {
        switch self {
        case .humanControl: "You are in control"
        case .agentAutonomous: "Agent controlling"
        case .paused: "Paused"
        }
    }

    var shortLabel: String {
        switch self {
        case .humanControl: "Human"
        case .agentAutonomous: "Agent"
        case .paused: "Paused"
        }
    }

    static func parse(_ raw: String?) -> VirtualDisplayControlMode? {
        guard let raw else { return nil }
        return VirtualDisplayControlMode(rawValue: raw)
    }
}

/// Pure coordinate, URL, and control-mode math matching Android `VirtualDisplayMath` and Web UI.
enum VirtualDisplayMath {
    static func mapTouchToViewport(
        touch: CGPoint,
        boxSize: CGSize,
        viewportWidth: Int,
        viewportHeight: Int
    ) -> (x: Double, y: Double) {
        let bw = max(1.0, Double(boxSize.width))
        let bh = max(1.0, Double(boxSize.height))
        let nx = min(max(Double(touch.x) / bw, 0.0), 1.0)
        let ny = min(max(Double(touch.y) / bh, 0.0), 1.0)
        let vx = nx * Double(max(1, viewportWidth))
        let vy = ny * Double(max(1, viewportHeight))
        return (vx, vy)
    }

    static func mapViewportToOverlay(
        x: Double,
        y: Double,
        boxSize: CGSize,
        viewportWidth: Int,
        viewportHeight: Int
    ) -> CGPoint {
        let vw = Double(max(1, viewportWidth))
        let vh = Double(max(1, viewportHeight))
        let nx = min(max(x / vw, 0.0), 1.0)
        let ny = min(max(y / vh, 0.0), 1.0)
        return CGPoint(
            x: CGFloat(nx) * boxSize.width,
            y: CGFloat(ny) * boxSize.height
        )
    }

    static func fittedViewportSize(
        containerSize: CGSize,
        viewportWidth: Int,
        viewportHeight: Int,
        padding: CGFloat = 10
    ) -> CGSize {
        let availW = max(1, containerSize.width - padding * 2)
        let availH = max(1, containerSize.height - padding * 2)
        let aspect = CGFloat(max(1, viewportWidth)) / CGFloat(max(1, viewportHeight))
        let width: CGFloat
        let height: CGFloat
        if availW / availH > aspect {
            height = availH
            width = availH * aspect
        } else {
            width = availW
            height = availW / aspect
        }
        return CGSize(width: max(1, width), height: max(1, height))
    }

    static func normalizeUserUrl(_ raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let lower = trimmed.lowercased()
        let candidate: String
        if lower == "about:blank" || lower.hasPrefix("http://") || lower.hasPrefix("https://") {
            candidate = trimmed
        } else if trimmed.contains("://")
            || lower.hasPrefix("javascript:")
            || lower.hasPrefix("data:")
            || lower.hasPrefix("file:") {
            candidate = trimmed
        } else {
            candidate = "https://\(trimmed)"
        }
        return coreValidateSandboxUrl(raw: candidate)
    }

    static func controlModeLabel(_ rawMode: String?) -> String {
        VirtualDisplayControlMode.parse(rawMode)?.label ?? "Disconnected"
    }

    static func controlModeColor(_ rawMode: String?, palette: RedstartPalette) -> Color {
        switch VirtualDisplayControlMode.parse(rawMode) {
        case .humanControl: palette.okText
        case .agentAutonomous: palette.infoText
        case .paused: palette.warnText
        case nil: palette.secondaryText
        }
    }

    static func shortFingerprint(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count > 14 else { return trimmed }
        return String(trimmed.prefix(14))
    }
}

/// Monotonic generation fence guarding virtual display stream and reticle callbacks.
struct VirtualDisplaySessionFence: Equatable, Sendable {
    private(set) var generation: UInt64 = 0

    mutating func advance() -> UInt64 {
        generation &+= 1
        return generation
    }

    func isCurrent(_ token: UInt64) -> Bool {
        token == generation
    }
}

/// Injectable I/O and client factory dependencies for `VirtualDisplayController` (defaulting to `RedstartCore`).
struct VirtualDisplayDependencies: Sendable {
    var fetchDisplays: @Sendable (String, String?) -> CoreVirtualDisplayList? = { wsUrl, token in
        coreFetchVirtualDisplays(wsUrl: wsUrl, token: token)
    }
    var createDisplay: @Sendable (String, String?, String?, UInt16?, UInt16?) -> CoreVirtualDisplaySummary? = { wsUrl, token, url, width, height in
        coreCreateVirtualDisplay(wsUrl: wsUrl, token: token, url: url, width: width, height: height)
    }
    var closeDisplay: @Sendable (String, String?, String) -> Bool = { wsUrl, token, displayId in
        coreCloseVirtualDisplay(wsUrl: wsUrl, token: token, displayId: displayId)
    }
    var deriveWsUrl: @Sendable (String) -> String? = { wsUrl in
        coreDeriveVdisplayWsUrl(wsUrl: wsUrl)
    }
    var makeClient: @Sendable (
        String,
        String?,
        VirtualDisplayEventListener
    ) -> any RedstartVirtualDisplayClientProtocol = { url, token, listener in
        RedstartVirtualDisplayClient(url: url, token: token, listener: listener)
    }
}

struct VirtualDisplayQuickKey: Identifiable, Equatable, Sendable {
    let id: String
    let label: String
    let keyName: String

    static let defaults: [VirtualDisplayQuickKey] = [
        VirtualDisplayQuickKey(id: "enter", label: "Enter", keyName: "Enter"),
        VirtualDisplayQuickKey(id: "bs", label: "⌫", keyName: "Backspace"),
        VirtualDisplayQuickKey(id: "tab", label: "Tab", keyName: "Tab"),
        VirtualDisplayQuickKey(id: "esc", label: "Esc", keyName: "Escape"),
        VirtualDisplayQuickKey(id: "up", label: "↑", keyName: "ArrowUp"),
        VirtualDisplayQuickKey(id: "down", label: "↓", keyName: "ArrowDown"),
        VirtualDisplayQuickKey(id: "left", label: "←", keyName: "ArrowLeft"),
        VirtualDisplayQuickKey(id: "right", label: "→", keyName: "ArrowRight"),
        VirtualDisplayQuickKey(id: "pgup", label: "PgUp", keyName: "PageUp"),
        VirtualDisplayQuickKey(id: "pgdn", label: "PgDn", keyName: "PageDown"),
    ]
}
