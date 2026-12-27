import CoreGraphics
import Foundation
import RedstartCore
import SwiftUI
import XCTest
@testable import Redstart

final class PrivateShellAndVirtualDisplayTests: XCTestCase {
    func testPrivateShellSecurityResolvesSecureUrlsAndRejectsPlaintextRemote() {
        switch PrivateShellSecurity.resolveSecurePtyUrl(from: "wss://workstation.tail.ts.net/acp") {
        case .valid(let url):
            XCTAssertTrue(url.hasPrefix("wss://workstation.tail.ts.net/"))
            XCTAssertTrue(url.contains("/ws/pty"))
        case .rejected(let err):
            XCTFail("Expected valid wss PTY URL, got error: \(err)")
        }

        switch PrivateShellSecurity.resolveSecurePtyUrl(from: "ws://127.0.0.1:9123/acp") {
        case .valid(let url):
            XCTAssertTrue(url.hasPrefix("ws://127.0.0.1:9123/"))
        case .rejected(let err):
            XCTFail("Expected loopback ws:// PTY URL to be allowed, got: \(err)")
        }

        if case .valid(let url) = PrivateShellSecurity.resolveSecurePtyUrl(from: "ws://100.64.0.9:9123/acp") {
            XCTFail("Expected non-loopback ws:// to be rejected, got: \(url)")
        }

        if case .valid(let url) = PrivateShellSecurity.resolveSecurePtyUrl(from: "https://user:pass@host.ts.net/acp") {
            XCTFail("Expected URL with userinfo to be rejected, got: \(url)")
        }
    }

    func testPrivateShellGridMathClampsBounds() {
        let tiny = PrivateShellGridMath.computeGrid(size: CGSize(width: 100, height: 100), fontPointSize: 13)
        XCTAssertEqual(tiny.cols, PrivateShellGridMath.minCols)
        XCTAssertEqual(tiny.rows, PrivateShellGridMath.minRows)

        let huge = PrivateShellGridMath.computeGrid(size: CGSize(width: 4000, height: 3000), fontPointSize: 12)
        XCTAssertEqual(huge.cols, PrivateShellGridMath.maxCols)
        XCTAssertEqual(huge.rows, PrivateShellGridMath.maxRows)

        let phone = PrivateShellGridMath.computeGrid(size: CGSize(width: 390, height: 520), fontPointSize: 12.5)
        XCTAssertGreaterThanOrEqual(phone.cols, PrivateShellGridMath.minCols)
        XCTAssertGreaterThanOrEqual(phone.rows, PrivateShellGridMath.minRows)
    }

    func testPrivateShellScreenRendererHandlesAnsiAndCursorSpans() {
        let row = PtyRow(spans: [
            PtySpan(
                text: "user@host ",
                fg: .indexed(idx: 2),
                bg: .default,
                bold: true,
                italic: false,
                underline: false,
                inverse: false,
                isCursor: false
            ),
            PtySpan(
                text: "ls",
                fg: .rgb(r: 120, g: 200, b: 255),
                bg: .default,
                bold: false,
                italic: true,
                underline: true,
                inverse: true,
                isCursor: false
            ),
            PtySpan(
                text: " ",
                fg: .default,
                bg: .default,
                bold: false,
                italic: false,
                underline: false,
                inverse: false,
                isCursor: true
            ),
        ])

        let rendered = PrivateShellScreenRenderer.renderRow(
            row,
            darkTheme: true,
            defaultForeground: .white,
            defaultBackground: .black,
            cursorColor: .orange
        )
        XCTAssertEqual(String(rendered.characters), "user@host ls ")

        let empty = PrivateShellScreenRenderer.renderRow(
            PtyRow(spans: []),
            darkTheme: false,
            defaultForeground: .black,
            defaultBackground: .white,
            cursorColor: .orange
        )
        XCTAssertEqual(String(empty.characters), " ")
    }

    func testCorePtyHelpersAndTabJsonParser() {
        let keys = corePtyExtraKeys()
        XCTAssertTrue(keys.contains { $0.label == "Esc" })
        XCTAssertTrue(keys.contains { $0.label == "Ctrl+C" })

        let ctrlC = coreEncodePtyInput(text: "c", ctrlArmed: true)
        XCTAssertEqual(ctrlC, Data([0x03]))

        let sanitized = coreSanitizePtyLabel(raw: "  Build Shell \n ")
        XCTAssertEqual(sanitized, "Build Shell")

        let tabsJson = """
        {
          "tabs": [
            {
              "session_id": "pty-1",
              "label": "Dev",
              "shell": "/bin/zsh",
              "cwd": "/repo",
              "attached": true,
              "persistent": true,
              "foreground_process": "cargo",
              "created_at_ms": 1700000000000,
              "last_activity_ms": 1700000001000
            }
          ]
        }
        """
        let tabs = coreParsePtyTabsJson(rawJson: tabsJson)
        XCTAssertEqual(tabs.count, 1)
        XCTAssertEqual(tabs.first?.sessionId, "pty-1")
        XCTAssertEqual(tabs.first?.persistent, true)
        XCTAssertTrue(coreParsePtyTabsJson(rawJson: "[]").isEmpty)
    }

    func testVirtualDisplayMathMapsCoordinatesAndValidatesSandboxUrls() {
        let mapped = VirtualDisplayMath.mapTouchToViewport(
            touch: CGPoint(x: 150, y: 100),
            boxSize: CGSize(width: 300, height: 200),
            viewportWidth: 1280,
            viewportHeight: 800
        )
        XCTAssertEqual(mapped.x, 640, accuracy: 0.01)
        XCTAssertEqual(mapped.y, 400, accuracy: 0.01)

        // Clamps out-of-bounds touches cleanly.
        let clamped = VirtualDisplayMath.mapTouchToViewport(
            touch: CGPoint(x: -20, y: 999),
            boxSize: CGSize(width: 300, height: 200),
            viewportWidth: 1280,
            viewportHeight: 800
        )
        XCTAssertEqual(clamped.x, 0, accuracy: 0.01)
        XCTAssertEqual(clamped.y, 800, accuracy: 0.01)

        let overlay = VirtualDisplayMath.mapViewportToOverlay(
            x: 640,
            y: 400,
            boxSize: CGSize(width: 320, height: 200),
            viewportWidth: 1280,
            viewportHeight: 800
        )
        XCTAssertEqual(overlay.x, 160, accuracy: 0.01)
        XCTAssertEqual(overlay.y, 100, accuracy: 0.01)

        XCTAssertEqual(VirtualDisplayMath.normalizeUserUrl("example.com"), "https://example.com")
        XCTAssertEqual(VirtualDisplayMath.normalizeUserUrl("about:blank"), "about:blank")
        XCTAssertNil(VirtualDisplayMath.normalizeUserUrl("javascript:alert(1)"))
        XCTAssertNil(VirtualDisplayMath.normalizeUserUrl("file:///etc/passwd"))
        XCTAssertNil(VirtualDisplayMath.normalizeUserUrl("chrome://settings"))
        XCTAssertNil(VirtualDisplayMath.normalizeUserUrl("data:text/html,<h1>x</h1>"))

        let fittedPortrait = VirtualDisplayMath.fittedViewportSize(
            containerSize: CGSize(width: 390, height: 620),
            viewportWidth: 1280,
            viewportHeight: 800,
            padding: 10
        )
        XCTAssertEqual(fittedPortrait.width, 370, accuracy: 0.01)
        XCTAssertEqual(fittedPortrait.height, 231.25, accuracy: 0.01)

        let fittedLandscape = VirtualDisplayMath.fittedViewportSize(
            containerSize: CGSize(width: 820, height: 320),
            viewportWidth: 1280,
            viewportHeight: 800,
            padding: 10
        )
        XCTAssertEqual(fittedLandscape.height, 300, accuracy: 0.01)
        XCTAssertEqual(fittedLandscape.width, 480, accuracy: 0.01)
    }

    func testVirtualDisplaySessionParserAndFences() {
        let json = """
        {
          "computer_use_enabled": true,
          "browser_available": true,
          "sessions": [
            {
              "id": "vd-1",
              "backend": "chromium_cdp",
              "url": "https://example.com",
              "title": "Example",
              "width": 1280,
              "height": 800,
              "control_mode": "human_control",
              "computer_use_enabled": true,
              "viewer_count": 1,
              "created_at_ms": 1700000000000,
              "last_activity_ms": 1700000005000
            }
          ]
        }
        """
        let list = coreParseVirtualDisplaysJson(rawJson: json)
        XCTAssertNotNil(list)
        XCTAssertEqual(list?.browserAvailable, true)
        XCTAssertEqual(list?.sessions.count, 1)
        XCTAssertEqual(
            VirtualDisplayMath.controlModeLabel(list?.sessions.first?.controlMode),
            "You are in control"
        )

        var ptyFence = PrivateShellSessionFence()
        let g1 = ptyFence.advance()
        XCTAssertTrue(ptyFence.isCurrent(g1))
        let g2 = ptyFence.advance()
        XCTAssertFalse(ptyFence.isCurrent(g1))
        XCTAssertTrue(ptyFence.isCurrent(g2))

        var vdFence = VirtualDisplaySessionFence()
        let v1 = vdFence.advance()
        let v2 = vdFence.advance()
        XCTAssertFalse(vdFence.isCurrent(v1))
        XCTAssertTrue(vdFence.isCurrent(v2))
    }
}
