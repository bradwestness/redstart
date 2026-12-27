import Foundation
import RedstartCore
import SwiftUI
import UIKit
import XCTest
@testable import Redstart

final class RichRenderingParityTests: XCTestCase {
    // MARK: - Inline LaTeX Math Formatting

    func testInlineMathFormatsTextAndVariablesWhilePreservingCodeSpans() throws {
        let input = "Refill rate $r = 2\\text{ req/s}$ with burst $B = 10$ (`$r = 99$` untouched)."
        let attributed = try XCTUnwrap(InlineMathFormatter.attributedMarkdown(input, basePointSize: 16))
        let plain = String(attributed.characters)

        XCTAssertTrue(plain.contains("r = 2 req/s"))
        XCTAssertTrue(plain.contains("B = 10"))
        XCTAssertTrue(plain.contains("$r = 99$"))
        XCTAssertFalse(plain.contains("\\text"))
    }

    func testInlineMathFormatsGreekSymbolsFractionsAndScripts() {
        let rendered = InlineMathFormatter.renderLatex(
            "\\alpha + \\frac{x^2}{\\lambda_i} \\le \\infty",
            basePointSize: 16
        )
        let plain = String(rendered.characters)
        XCTAssertEqual(plain, "α + (x2)/(λi) ≤ ∞")
    }

    func testInlineMathLeavesCurrencyAmountsUntouched() throws {
        let input = "Budget is $10 to $25.50 or $5k total."
        let attributed = try XCTUnwrap(InlineMathFormatter.attributedMarkdown(input, basePointSize: 16))
        let plain = String(attributed.characters)
        XCTAssertEqual(plain, input)
    }

    func testInlineMathPreservesSafeMarkdownLinksAndStripsUnsafeLinks() throws {
        let input = "See [docs](https://westness.cc) and [bad](javascript:alert(1)) for $\\pi$."
        let attributed = try XCTUnwrap(InlineMathFormatter.attributedMarkdown(input, basePointSize: 16))
        let plain = String(attributed.characters)
        XCTAssertTrue(plain.contains("π"))

        let links = attributed.runs[\.link].compactMap { $0.0?.absoluteString }
        XCTAssertEqual(links, ["https://westness.cc"])
    }

    // MARK: - Host Diagram Renderer

    func testHostDiagramPayloadAndWidthBucketing() throws {
        XCTAssertEqual(HostDiagramRenderer.bucketMaxWidth(340), 320)
        XCTAssertEqual(HostDiagramRenderer.bucketMaxWidth(640), 640)
        XCTAssertEqual(HostDiagramRenderer.bucketMaxWidth(100), 240)
        XCTAssertEqual(HostDiagramRenderer.bucketMaxWidth(nil), nil)

        let mermaidPayload = HostDiagramRenderer.makePayload(
            kind: .mermaid,
            source: "flowchart LR\nA-->B",
            isDark: true,
            maxWidth: 400
        )
        XCTAssertEqual(mermaidPayload.kind, "mermaid")
        XCTAssertEqual(mermaidPayload.theme, "dark")
        XCTAssertEqual(mermaidPayload.format, "png")
        XCTAssertEqual(mermaidPayload.background, "transparent")
        XCTAssertEqual(mermaidPayload.maxWidth, 400)

        let mathPayload = HostDiagramRenderer.makePayload(
            kind: .math,
            source: "E = mc^2",
            isDark: false,
            maxWidth: 400
        )
        XCTAssertNil(mathPayload.maxWidth)
        XCTAssertEqual(mathPayload.theme, "light")
    }

    func testHostDiagramRendererCachesPngAndNegativeCachesUnsupported() async {
        let counter = RenderCallCounter()
        let pngData = makeTinyPngData()

        let renderer = HostDiagramRenderer { _, _, body in
            let count = await counter.increment()
            if let text = String(data: body, encoding: .utf8), text.contains("bad-diagram") {
                return .unsupported
            }
            _ = count
            return .ok(pngData)
        }

        let first = await renderer.render(
            wsUrl: "ws://127.0.0.1:19123/acp",
            token: nil,
            kind: .mermaid,
            source: "flowchart LR\nA-->B",
            isDark: true,
            maxWidth: 340
        )
        let second = await renderer.render(
            wsUrl: "ws://127.0.0.1:19123/acp",
            token: nil,
            kind: .mermaid,
            source: "flowchart LR\nA-->B",
            isDark: true,
            maxWidth: 340
        )
        XCTAssertNotNil(first)
        XCTAssertNotNil(second)
        let callsAfterHit = await counter.value
        XCTAssertEqual(callsAfterHit, 1)

        let bad1 = await renderer.render(
            wsUrl: "ws://127.0.0.1:19123/acp",
            token: nil,
            kind: .mermaid,
            source: "bad-diagram",
            isDark: true,
            maxWidth: 340
        )
        let bad2 = await renderer.render(
            wsUrl: "ws://127.0.0.1:19123/acp",
            token: nil,
            kind: .mermaid,
            source: "bad-diagram",
            isDark: true,
            maxWidth: 340
        )
        XCTAssertNil(bad1)
        XCTAssertNil(bad2)
        let callsAfterNegative = await counter.value
        XCTAssertEqual(callsAfterNegative, 2)
    }

    func testHostDiagramRendererRejectsOversizedSourceWithoutNetworkCall() async {
        let counter = RenderCallCounter()
        let renderer = HostDiagramRenderer { _, _, _ in
            _ = await counter.increment()
            return .ok(Data())
        }
        let oversized = String(repeating: "A", count: HostDiagramRenderer.maxSourceBytes + 1)
        let result = await renderer.render(
            wsUrl: "ws://127.0.0.1:19123/acp",
            token: nil,
            kind: .mermaid,
            source: oversized,
            isDark: true,
            maxWidth: 340
        )
        XCTAssertNil(result)
        let calls = await counter.value
        XCTAssertEqual(calls, 0)
    }

    func testHostDiagramCardRenderTaskKeyChangesWhenDiagramCacheEpochOrTokenChanges() {
        let baseKey = HostDiagramCardView.makeRenderTaskKey(
            hostBaseUrl: "wss://box.ts.net/acp",
            authToken: "secret-token-alpha",
            diagramCacheEpoch: 0,
            kind: .mermaid,
            isDark: true,
            maxWidth: 340,
            isStreaming: false,
            source: "flowchart LR\nA-->B"
        )
        let nextEpochKey = HostDiagramCardView.makeRenderTaskKey(
            hostBaseUrl: "wss://box.ts.net/acp",
            authToken: "secret-token-alpha",
            diagramCacheEpoch: 1,
            kind: .mermaid,
            isDark: true,
            maxWidth: 340,
            isStreaming: false,
            source: "flowchart LR\nA-->B"
        )
        let rotatedTokenKey = HostDiagramCardView.makeRenderTaskKey(
            hostBaseUrl: "wss://box.ts.net/acp",
            authToken: "secret-token-beta",
            diagramCacheEpoch: 0,
            kind: .mermaid,
            isDark: true,
            maxWidth: 340,
            isStreaming: false,
            source: "flowchart LR\nA-->B"
        )

        XCTAssertNotEqual(baseKey, nextEpochKey)
        XCTAssertNotEqual(baseKey, rotatedTokenKey)
        XCTAssertNotEqual(baseKey.tokenFingerprint, "secret-token-alpha")
        XCTAssertFalse(baseKey.tokenFingerprint.contains("secret"))
    }

    @MainActor
    func testHostMutationsSerializeDiagramCacheClearBeforeIncrementingEpoch() async throws {
        let suiteName = "cc.westness.redstart.diagram-epoch.tests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let profileStore = HostProfileStore(defaults: defaults, tokens: DiagramTestTokenStore())
        let counter = RenderCallCounter()
        let pngData = makeTinyPngData()
        let renderer = HostDiagramRenderer { _, _, _ in
            _ = await counter.increment()
            return .ok(pngData)
        }
        let store = RedstartAppStore(profileStore: profileStore, diagramRenderer: renderer)

        // Seed cache before host mutation.
        let initial = await renderer.render(
            wsUrl: "ws://127.0.0.1:19123/acp",
            token: "tok-1",
            kind: .mermaid,
            source: "flowchart LR\nA-->B",
            isDark: true,
            maxWidth: 340
        )
        XCTAssertNotNil(initial)
        let initialCalls = await counter.value
        XCTAssertEqual(initialCalls, 1)
        XCTAssertEqual(store.diagramCacheEpoch, 0)

        // Saving a host schedules clearCache() and bumps diagramCacheEpoch strictly afterward.
        let saveErr = store.saveHost(
            name: "Local",
            rawUrl: "ws://127.0.0.1:19123/acp",
            token: "tok-1",
            keepExistingTokenIfEmpty: false,
            defaultCwd: ".",
            connectImmediately: false
        )
        XCTAssertNil(saveErr)
        XCTAssertEqual(store.diagramCacheEpoch, 0)
        await store.diagramCacheClearTask?.value
        XCTAssertEqual(store.diagramCacheEpoch, 1)
        XCTAssertNil(store.diagramCacheClearTask)

        // Cache was cleared prior to epoch increment, so re-rendering hits transport again.
        let afterClear = await renderer.render(
            wsUrl: "ws://127.0.0.1:19123/acp",
            token: "tok-1",
            kind: .mermaid,
            source: "flowchart LR\nA-->B",
            isDark: true,
            maxWidth: 340
        )
        XCTAssertNotNil(afterClear)
        let callsAfterClear = await counter.value
        XCTAssertEqual(callsAfterClear, 2)

        // Back-to-back host mutations (token rotation + unrelated inactive host delete)
        // serialize their clearCache() calls and coalesce the epoch bump until the last clear finishes.
        let inactive = try XCTUnwrap(
            profileStore.upsertHost(
                name: "Inactive",
                rawUrl: "ws://127.0.0.1:19124/acp",
                token: "tok-other"
            )
        )
        store.reloadHostsFromStore(selectId: store.activeHostId)

        let rotateErr = store.saveHost(
            id: store.activeHostId,
            name: "Local",
            rawUrl: "ws://127.0.0.1:19123/acp",
            token: "tok-2",
            keepExistingTokenIfEmpty: false,
            defaultCwd: ".",
            connectImmediately: false
        )
        XCTAssertNil(rotateErr)
        store.deleteHost(id: inactive.id)

        await store.diagramCacheClearTask?.value
        XCTAssertEqual(store.diagramCacheEpoch, 2)
        XCTAssertNil(store.diagramCacheClearTask)

        let rotated = await renderer.render(
            wsUrl: "ws://127.0.0.1:19123/acp",
            token: "tok-2",
            kind: .mermaid,
            source: "flowchart LR\nA-->B",
            isDark: true,
            maxWidth: 340
        )
        XCTAssertNotNil(rotated)
        let finalCalls = await counter.value
        XCTAssertEqual(finalCalls, 3)
    }

    // MARK: - Grouped Tool Runs

    func testToolRunGrouperCollapsesConsecutiveToolsAndThoughts() {
        let timeline: [TimelineItem] = [
            .user(id: "u1", text: "Add rate limiter"),
            .thought(id: "th1", text: "Checking middleware"),
            TimelineItem(
                id: "t1",
                kind: .toolCall(toolCallId: "t1", title: "Read src/lib.rs", kind: "read", status: "completed", detail: nil),
                text: "Read src/lib.rs"
            ),
            TimelineItem(
                id: "t2",
                kind: .toolCall(toolCallId: "t2", title: "Edit src/rate_limit.rs", kind: "edit", status: "completed", detail: nil),
                text: "Edit src/rate_limit.rs"
            ),
            TimelineItem(
                id: "t3",
                kind: .toolCall(toolCallId: "t3", title: "cargo test", kind: "execute", status: "completed", detail: nil),
                text: "cargo test"
            ),
            .assistant(id: "a1", text: "Done!"),
        ]

        let grouped = ToolRunGrouper.group(items: timeline, isGenerating: false)
        XCTAssertEqual(grouped.count, 3)

        guard case .single(let first) = grouped[0] else {
            return XCTFail("Expected leading user message")
        }
        XCTAssertEqual(first.id, "u1")

        guard case .activityGroup(let grpId, let items, let summary, let toolCount, let status) = grouped[1] else {
            return XCTFail("Expected grouped activity run")
        }
        XCTAssertEqual(grpId, "grp:th1")
        XCTAssertEqual(items.count, 4)
        XCTAssertEqual(toolCount, 3)
        XCTAssertEqual(status, .done)
        XCTAssertEqual(summary, "Read 1 file · Edited 1 file · Ran 1 command")

        guard case .single(let last) = grouped[2] else {
            return XCTFail("Expected trailing assistant message")
        }
        XCTAssertEqual(last.id, "a1")
    }

    func testToolRunGrouperTracksActiveAndFailedStatusesAndCompactPaths() {
        XCTAssertEqual(
            ToolRunGrouper.formatCompactToolTitle("Read /var/home/brad/repo/src/rate_limit.rs"),
            "Read rate_limit.rs · …/src"
        )

        let runningTimeline: [TimelineItem] = [
            TimelineItem(
                id: "t1",
                kind: .toolCall(toolCallId: "t1", title: "Read src/main.rs", kind: "read", status: "completed", detail: nil),
                text: "Read src/main.rs"
            ),
            TimelineItem(
                id: "t2",
                kind: .toolCall(toolCallId: "t2", title: "Edit /repo/src/rate_limit.rs", kind: "edit", status: "in_progress", detail: nil),
                text: "Edit /repo/src/rate_limit.rs"
            ),
        ]
        let activeEntries = ToolRunGrouper.group(items: runningTimeline, isGenerating: true)
        guard case .activityGroup(_, _, let activeSummary, _, let activeStatus) = activeEntries.first else {
            return XCTFail("Expected active activityGroup")
        }
        XCTAssertEqual(activeStatus, .active)
        XCTAssertEqual(activeSummary, "Read 1 file · Edit rate_limit.rs · …/src")

        let failedTimeline: [TimelineItem] = [
            TimelineItem(
                id: "t1",
                kind: .toolCall(toolCallId: "t1", title: "cargo test", kind: "execute", status: "failed", detail: "exit 1"),
                text: "cargo test"
            ),
        ]
        let failedEntries = ToolRunGrouper.group(items: failedTimeline, isGenerating: false)
        guard case .activityGroup(_, _, let failedSummary, _, let failedStatus) = failedEntries.first else {
            return XCTFail("Expected failed activityGroup")
        }
        XCTAssertEqual(failedStatus, .error)
        XCTAssertEqual(failedSummary, "Ran 1 command · 1 failed")
    }

    // MARK: - Git Commit Graph Rails

    func testGitRailGeometrySynthesizesFallbackMergeAndTracks() {
        let commit = CoreGitGraphCommit(
            hash: "abc1234567890",
            shortHash: "abc1234",
            parents: ["p1", "p2"],
            author: "Brad",
            timestamp: 1_700_000_000,
            subject: "Merge branch 'feat/rate-limit'",
            refs: ["HEAD -> main"],
            col: 0,
            colorIdx: 0,
            passThrough: [2],
            inEdges: [CoreGraphEdge(fromCol: 0, toCol: 0, colorIdx: 0)],
            outEdges: [
                CoreGraphEdge(fromCol: 0, toCol: 0, colorIdx: 0),
                CoreGraphEdge(fromCol: 0, toCol: 1, colorIdx: 1),
            ],
            rail: nil
        )

        let row = GitRailGeometry.resolveRow(for: commit, maxLanes: 3)
        XCTAssertEqual(row.lanes, 3)
        XCTAssertEqual(row.node.kind, .merge)
        XCTAssertEqual(row.node.lane, 0)
        XCTAssertEqual(row.tracks.count, 4)
        XCTAssertTrue(row.tracks.contains { $0.kind == .passThrough && $0.fromLane == 2 })
        XCTAssertTrue(row.tracks.contains { $0.kind == .outFork && $0.fromLane == 0 && $0.toLane == 1 })
        XCTAssertEqual(GitRailGeometry.canvasWidth(lanes: 3), 54)
        XCTAssertEqual(GitRailGeometry.canvasWidth(lanes: 99), 152)
    }

    func testGitRailGeometryPreservesServerSemanticRailAndPaletteFallback() {
        let serverRail = CoreSemanticRailRow(
            lanes: 2,
            node: CoreRailNode(lane: 1, colorIdx: 3, kind: .tip),
            tracks: [
                CoreRailTrack(kind: .passThrough, fromLane: 0, toLane: 0, colorIdx: 0),
                CoreRailTrack(kind: .outJoin, fromLane: 1, toLane: 0, colorIdx: 3),
            ]
        )
        let commit = CoreGitGraphCommit(
            hash: "def5678",
            shortHash: "def5678",
            parents: ["p1"],
            author: "Brad",
            timestamp: 1_700_000_100,
            subject: "Add feature",
            refs: ["feat/x"],
            col: 1,
            colorIdx: 3,
            passThrough: [],
            inEdges: [],
            outEdges: [],
            rail: serverRail
        )

        let resolved = GitRailGeometry.resolveRow(for: commit, maxLanes: 4)
        XCTAssertEqual(resolved.lanes, 4)
        XCTAssertEqual(resolved.node.kind, .tip)
        XCTAssertEqual(resolved.tracks.count, 2)
        XCTAssertEqual(GitRailGeometry.parsePalette([]).count, GitRailGeometry.fallbackPaletteHex.count)
        XCTAssertEqual(GitRailGeometry.parsePalette(["#FF0000", "invalid", "#00FF00"]).count, 2)
    }

    private func makeTinyPngData() -> Data {
        let renderer = UIGraphicsImageRenderer(size: CGSize(width: 4, height: 4))
        return renderer.pngData { ctx in
            UIColor.systemOrange.setFill()
            ctx.fill(CGRect(x: 0, y: 0, width: 4, height: 4))
        }
    }
}

private actor RenderCallCounter {
    private(set) var value = 0
    func increment() -> Int {
        value += 1
        return value
    }
}

private final class DiagramTestTokenStore: TokenStoring, @unchecked Sendable {
    private let lock = NSLock()
    private var storage: [String: String] = [:]

    func token(forHostId hostId: String) -> String? {
        lock.lock()
        defer { lock.unlock() }
        return storage[hostId]
    }

    func saveToken(_ token: String?, forHostId hostId: String) {
        lock.lock()
        defer { lock.unlock() }
        if let token, !token.isEmpty {
            storage[hostId] = token
        } else {
            storage.removeValue(forKey: hostId)
        }
    }

    func deleteToken(forHostId hostId: String) {
        lock.lock()
        defer { lock.unlock() }
        storage.removeValue(forKey: hostId)
    }
}
