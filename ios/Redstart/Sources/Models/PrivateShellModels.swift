import CoreGraphics
import Foundation
import RedstartCore
import SwiftUI

enum PrivateShellConnectionState: Equatable, Sendable {
    case idle
    case connecting
    case connected(shell: String, cwd: String, fingerprint: String)
    case reconnecting(attempt: UInt32, reason: String)
    case exited(exitCode: Int32)
    case failed(String)
    case insecureTransport(String)

    var isLive: Bool {
        if case .connected = self { return true }
        return false
    }

    var isConnectingOrReconnecting: Bool {
        switch self {
        case .connecting, .reconnecting: true
        default: false
        }
    }

    var isInsecureTransport: Bool {
        if case .insecureTransport = self { return true }
        return false
    }

    var fingerprint: String? {
        if case .connected(_, _, let fp) = self { return fp }
        return nil
    }

    var statusLabel: String {
        switch self {
        case .idle: "Disconnected"
        case .connecting: "Connecting…"
        case .connected: "E2EE Connected"
        case .reconnecting(let attempt, _): "Reconnecting (\(attempt))…"
        case .exited(let code): "Exited (\(code))"
        case .failed: "Connection Error"
        case .insecureTransport: "HTTPS/WSS Required"
        }
    }
}

/// Validates and resolves the Private Shell `/ws/pty` URL, refusing insecure non-loopback `ws://`.
enum PrivateShellSecurity {
    enum ResolvedUrl: Equatable, Sendable {
        case valid(String)
        case rejected(String)
    }

    static func resolveSecurePtyUrl(from acpOrBaseUrl: String) -> ResolvedUrl {
        let resolved = coreResolvePtyWsUrl(acpWsUrl: acpOrBaseUrl)
        guard !resolved.isEmpty else {
            return .rejected("Unable to derive Private Shell endpoint from host URL.")
        }
        guard coreIsSecurePtyUrl(url: resolved) else {
            return .rejected("Private Shell requires wss:// (or loopback ws://) for encrypted terminal access.")
        }
        return .valid(resolved)
    }

    static func shortFingerprint(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count > 14 else { return trimmed }
        return String(trimmed.prefix(14))
    }
}

/// Pure terminal grid dimension calculator clamped to sane VT100 bounds.
enum PrivateShellGridMath {
    static let minCols: UInt16 = 40
    static let maxCols: UInt16 = 220
    static let minRows: UInt16 = 12
    static let maxRows: UInt16 = 80

    static func computeGrid(
        size: CGSize,
        fontPointSize: CGFloat,
        horizontalPadding: CGFloat = 16,
        verticalPadding: CGFloat = 12
    ) -> (cols: UInt16, rows: UInt16) {
        let usableWidth = max(0, size.width - horizontalPadding)
        let usableHeight = max(0, size.height - verticalPadding)
        let charWidth = max(5.5, fontPointSize * 0.62)
        let lineHeight = max(11.0, fontPointSize * 1.38)
        let rawCols = Int((usableWidth / charWidth).rounded(.down))
        let rawRows = Int((usableHeight / lineHeight).rounded(.down))
        let cols = UInt16(min(max(rawCols, Int(minCols)), Int(maxCols)))
        let rows = UInt16(min(max(rawRows, Int(minRows)), Int(maxRows)))
        return (cols, rows)
    }
}

/// Monotonic generation fence guarding asynchronous `PtyEventListener` callbacks and tab switches.
struct PrivateShellSessionFence: Equatable, Sendable {
    private(set) var generation: UInt64 = 0

    mutating func advance() -> UInt64 {
        generation &+= 1
        return generation
    }

    func isCurrent(_ token: UInt64) -> Bool {
        token == generation
    }
}

/// Injectable I/O and client factory dependencies for `PrivateShellController` (defaulting to `RedstartCore`).
struct PrivateShellDependencies: Sendable {
    var fetchTabs: @Sendable (String, String?) -> [CorePtyTabSummary]? = { wsUrl, token in
        coreFetchPtyTabs(wsUrl: wsUrl, token: token)
    }
    var requestHandoff: @Sendable (String, String?, String) -> CorePtyHandoffToken? = { wsUrl, token, sessionId in
        coreRequestPtyHandoff(wsUrl: wsUrl, token: token, sessionId: sessionId)
    }
    var closeTab: @Sendable (String, String?, String) -> Bool = { wsUrl, token, sessionId in
        coreClosePtyTab(wsUrl: wsUrl, token: token, sessionId: sessionId)
    }
    var makeClient: @Sendable (
        String,
        String?,
        UInt16,
        UInt16,
        String?,
        PtyEventListener
    ) -> any RedstartPtyClientProtocol = { url, token, cols, rows, cwd, listener in
        RedstartPtyClient(url: url, token: token, cols: cols, rows: rows, cwd: cwd, listener: listener)
    }
}

/// Converts `redstart-core` VT100 `PtyRow` / `PtySpan` snapshots into styled SwiftUI `AttributedString`s.
enum PrivateShellScreenRenderer {
    static func colorFromArgb(_ argb: UInt32) -> Color {
        let a = Double((argb >> 24) & 0xFF) / 255.0
        let r = Double((argb >> 16) & 0xFF) / 255.0
        let g = Double((argb >> 8) & 0xFF) / 255.0
        let b = Double(argb & 0xFF) / 255.0
        return Color(.sRGB, red: r, green: g, blue: b, opacity: a)
    }

    static func renderRow(
        _ row: PtyRow,
        darkTheme: Bool,
        defaultForeground: Color,
        defaultBackground: Color,
        cursorColor: Color
    ) -> AttributedString {
        var result = AttributedString()
        if row.spans.isEmpty {
            return AttributedString(" ")
        }
        for span in row.spans {
            var segment = AttributedString(span.text)
            let rawFg = corePtyColorToArgb(color: span.fg, darkTheme: darkTheme).map(colorFromArgb)
            let rawBg = corePtyColorToArgb(color: span.bg, darkTheme: darkTheme).map(colorFromArgb)

            var fg = rawFg ?? defaultForeground
            var bg = rawBg

            if span.inverse {
                let swappedFg = rawBg ?? defaultBackground
                let swappedBg = rawFg ?? defaultForeground
                fg = swappedFg
                bg = swappedBg
            }

            if span.isCursor {
                fg = defaultBackground
                bg = cursorColor
            }

            segment.foregroundColor = fg
            if let bg {
                segment.backgroundColor = bg
            }
            if span.underline {
                segment.underlineStyle = .single
            }
            if span.bold && span.italic {
                segment.inlinePresentationIntent = [.stronglyEmphasized, .emphasized]
            } else if span.bold {
                segment.inlinePresentationIntent = .stronglyEmphasized
            } else if span.italic {
                segment.inlinePresentationIntent = .emphasized
            }
            result.append(segment)
        }
        return result
    }
}
