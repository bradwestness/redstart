import Foundation
import RedstartCore
import SwiftUI
import UIKit
import XCTest
@testable import Redstart

final class RichRenderingEdgeCaseTests: XCTestCase {
    // MARK: - HostDiagramRenderer Auth, Caching, Bounds & Cancellation

    func testUnauthorizedDoesNotPoisonNegativeCacheAndAllowsFallbackAndTokenRecovery() async {
        let state = EndpointMockState()
        let pngData = makeTinyPngData()

        let renderer = HostDiagramRenderer { endpoint, token, _ in
            await state.record(endpoint: endpoint, token: token)
            if token == "valid-token" {
                return .ok(pngData)
            }
            if token == "fallback-token" {
                if endpoint.path.contains("/acp/") {
                    return .unauthorized
                }
                return .ok(pngData)
            }
            return .unauthorized
        }

        // 1. Missing/stale token receives 401/403 -> returns nil without poisoning negativeCache.
        let denied = await renderer.render(
            wsUrl: "ws://127.0.0.1:19123/acp/agy",
            token: "stale-token",
            kind: .mermaid,
            source: "flowchart LR\nA-->B",
            isDark: true,
            maxWidth: 340
        )
        XCTAssertNil(denied)

        // Repeating with same stale token retries (proving it was not negatively cached).
        let beforeRetry = await state.callCount
        let deniedAgain = await renderer.render(
            wsUrl: "ws://127.0.0.1:19123/acp/agy",
            token: "stale-token",
            kind: .mermaid,
            source: "flowchart LR\nA-->B",
            isDark: true,
            maxWidth: 340
        )
        XCTAssertNil(deniedAgain)
        let afterRetry = await state.callCount
        XCTAssertGreaterThan(afterRetry, beforeRetry)

        // 2. Updating to a valid token succeeds immediately for the same diagram.
        let recovered = await renderer.render(
            wsUrl: "ws://127.0.0.1:19123/acp/agy",
            token: "valid-token",
            kind: .mermaid,
            source: "flowchart LR\nA-->B",
            isDark: true,
            maxWidth: 340
        )
        XCTAssertNotNil(recovered)

        // 3. Reverse-proxy 403 on sub-path falls back to root /api/render/svg and succeeds.
        let fallbackResult = await renderer.render(
            wsUrl: "ws://127.0.0.1:19123/acp/agy",
            token: "fallback-token",
            kind: .mermaid,
            source: "flowchart TD\nX-->Y",
            isDark: false,
            maxWidth: 340
        )
        XCTAssertNotNil(fallbackResult)
    }

    func testDecodeSafeImageRejectsOversizedPngDimensionsAndMalformedBytes() {
        let validPng = makeTinyPngData()
        let decoded = HostDiagramRenderer.decodeSafeImage(data: validPng, scale: 2.0)
        XCTAssertNotNil(decoded)
        XCTAssertEqual(decoded?.pixelCost, 4 * 4 * 4)

        // Craft a valid PNG IHDR claiming 16384x16384 pixels (decompression bomb).
        let bombPng = makeSyntheticPngHeader(width: 16_384, height: 16_384)
        XCTAssertNil(HostDiagramRenderer.decodeSafeImage(data: bombPng, scale: 2.0))

        // Reject dimensions just over maxImageDimension.
        let widePng = makeSyntheticPngHeader(
            width: UInt32(HostDiagramRenderer.maxImageDimension + 1),
            height: 16
        )
        XCTAssertNil(HostDiagramRenderer.decodeSafeImage(data: widePng, scale: 2.0))

        // Reject empty and non-image payloads.
        XCTAssertNil(HostDiagramRenderer.decodeSafeImage(data: Data(), scale: 2.0))
        XCTAssertNil(HostDiagramRenderer.decodeSafeImage(data: Data("not-a-png".utf8), scale: 2.0))
    }

    func testInFlightCancellationCancelsUnderlyingTaskWhenLastWaiterCancels() async {
        let gate = SyncAsyncGate()
        let transportCancelled = CancellationFlag()

        let renderer = HostDiagramRenderer { _, _, _ in
            gate.signalStarted()
            do {
                try await Task.sleep(nanoseconds: 5_000_000_000)
            } catch {
                await transportCancelled.markCancelled()
                return .transientError
            }
            return .ok(Data())
        }

        let caller = Task {
            await renderer.render(
                wsUrl: "ws://127.0.0.1:19123/acp",
                token: "tok",
                kind: .mermaid,
                source: "graph LR\nA-->B",
                isDark: true,
                maxWidth: 340
            )
        }

        await gate.waitUntilStarted()
        caller.cancel()

        let result = await caller.value
        XCTAssertNil(result)

        let observedCancel = await transportCancelled.waitUntilCancelled(timeoutNanoseconds: 2_000_000_000)
        XCTAssertTrue(observedCancel)
    }

    func testSharedInFlightSurvivesSingleWaiterCancellation() async {
        let gate = SyncAsyncGate()
        let pngData = makeTinyPngData()
        let calls = RenderCounter()

        let renderer = HostDiagramRenderer { _, _, _ in
            _ = await calls.increment()
            gate.signalStarted()
            await gate.waitForRelease()
            return .ok(pngData)
        }

        let waiter1 = Task {
            await renderer.render(
                wsUrl: "ws://127.0.0.1:19123/acp",
                token: "tok",
                kind: .mermaid,
                source: "graph LR\nC-->D",
                isDark: true,
                maxWidth: 340
            )
        }
        await gate.waitUntilStarted()

        let waiter2 = Task {
            await renderer.render(
                wsUrl: "ws://127.0.0.1:19123/acp",
                token: "tok",
                kind: .mermaid,
                source: "graph LR\nC-->D",
                isDark: true,
                maxWidth: 340
            )
        }

        // Poll deterministically until waiter2 has joined the shared in-flight request.
        var joined = false
        for _ in 0..<200 {
            if await renderer.activeWaiterCount() >= 2 {
                joined = true
                break
            }
            try? await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertTrue(joined)
        waiter1.cancel()
        let result1 = await waiter1.value
        XCTAssertNil(result1)

        gate.release()
        let result2 = await waiter2.value
        XCTAssertNotNil(result2)
        let totalCalls = await calls.value
        XCTAssertEqual(totalCalls, 1)
    }

    func testClearCacheCancelsInFlightAndIgnoresStalePreClearResult() async {
        let gate = SyncAsyncGate()
        let pngData = makeTinyPngData()
        let calls = RenderCounter()

        let renderer = HostDiagramRenderer { _, _, _ in
            let n = await calls.increment()
            if n == 1 {
                gate.signalStarted()
                await gate.waitForRelease()
                return .ok(pngData)
            }
            return .ok(pngData)
        }

        let staleCaller = Task {
            await renderer.render(
                wsUrl: "ws://127.0.0.1:19123/acp",
                token: "tok",
                kind: .mermaid,
                source: "graph TD\nA-->B",
                isDark: true,
                maxWidth: 340
            )
        }

        await gate.waitUntilStarted()
        await renderer.clearCache()

        // Release the first transport AFTER clearCache(); generation fencing must ignore its write.
        gate.release()
        let staleResult = await staleCaller.value
        XCTAssertNil(staleResult)

        // A subsequent request must hit transport again (not read a stale cached entry).
        let freshResult = await renderer.render(
            wsUrl: "ws://127.0.0.1:19123/acp",
            token: "tok",
            kind: .mermaid,
            source: "graph TD\nA-->B",
            isDark: true,
            maxWidth: 340
        )
        XCTAssertNotNil(freshResult)
        let totalCalls = await calls.value
        XCTAssertEqual(totalCalls, 2)
    }

    // MARK: - InlineMathFormatter Link Safety & Linear Complexity

    func testInlineMathPreservesMarkdownLinkDestinationsAngleAutolinksAndBareUrls() throws {
        let mdLink = "Check [docs](https://example.com/path/$x$/$y$) for $\\alpha$."
        let attributed1 = try XCTUnwrap(InlineMathFormatter.attributedMarkdown(mdLink, basePointSize: 16))
        XCTAssertTrue(String(attributed1.characters).contains("α"))
        let links1 = attributed1.runs[\.link].compactMap { $0.0?.absoluteString }
        XCTAssertEqual(links1, ["https://example.com/path/$x$/$y$"])

        let crossBoundary = "Buy [item $10](https://example.com/a$b) now."
        let attributed2 = try XCTUnwrap(InlineMathFormatter.attributedMarkdown(crossBoundary, basePointSize: 16))
        XCTAssertTrue(String(attributed2.characters).contains("item $10"))
        let links2 = attributed2.runs[\.link].compactMap { $0.0?.absoluteString }
        XCTAssertEqual(links2, ["https://example.com/a$b"])

        let mathInLabel = "See [area $\\pi r^2$](https://example.com/path/$x$)."
        let attributed3 = try XCTUnwrap(InlineMathFormatter.attributedMarkdown(mathInLabel, basePointSize: 16))
        XCTAssertTrue(String(attributed3.characters).contains("π"))
        let links3 = attributed3.runs[\.link].compactMap { $0.0?.absoluteString }
        XCTAssertEqual(links3, ["https://example.com/path/$x$"])

        let angleAuto = "Visit <https://example.com/$x$/$y$> and $\\beta$."
        let attributed4 = try XCTUnwrap(InlineMathFormatter.attributedMarkdown(angleAuto, basePointSize: 16))
        XCTAssertTrue(String(attributed4.characters).contains("β"))
        let links4 = attributed4.runs[\.link].compactMap { $0.0?.absoluteString }
        XCTAssertEqual(links4, ["https://example.com/$x$/$y$"])

        let bareUrl = "See https://example.com/$foo and $bar"
        let attributed5 = try XCTUnwrap(InlineMathFormatter.attributedMarkdown(bareUrl, basePointSize: 16))
        XCTAssertTrue(String(attributed5.characters).contains("https://example.com/$foo"))
        XCTAssertTrue(String(attributed5.characters).contains("$bar"))
    }

    func testInlineMathFormatsOptionalSqrtRootIndexAndHandlesPathologicalInputsLinearly() throws {
        let cubeRoot = InlineMathFormatter.renderLatex("\\sqrt[3]{x + 1}", basePointSize: 16)
        XCTAssertEqual(String(cubeRoot.characters), "√(x + 1)")

        // Pathological unclosed \sqrt[ repeated thousands of times must remain O(N).
        let unclosedSqrts = String(repeating: "\\sqrt[x", count: 4_000)
        let renderedSqrts = InlineMathFormatter.renderLatex(unclosedSqrts, basePointSize: 16)
        XCTAssertFalse(String(renderedSqrts.characters).isEmpty)

        // Pathological unmatched backtick runs of distinct lengths + $ must remain O(N).
        var backticks = ""
        for len in 1...120 {
            backticks += String(repeating: "`", count: len) + " "
        }
        backticks += "$x$"
        let attributedTicks = try XCTUnwrap(InlineMathFormatter.attributedMarkdown(backticks, basePointSize: 16))
        XCTAssertTrue(String(attributedTicks.characters).hasSuffix("x"))

        // Thousands of repeated short inline math spans must substitute in O(N).
        let manySpans = Array(repeating: "$x$", count: 1_500).joined(separator: " ")
        let attributedMany = try XCTUnwrap(InlineMathFormatter.attributedMarkdown(manySpans, basePointSize: 16))
        XCTAssertEqual(String(attributedMany.characters).filter { $0 == "x" }.count, 1_500)
    }

    // MARK: - Helpers

    private func makeTinyPngData() -> Data {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1.0
        let renderer = UIGraphicsImageRenderer(size: CGSize(width: 4, height: 4), format: format)
        return renderer.pngData { ctx in
            UIColor.systemOrange.setFill()
            ctx.fill(CGRect(x: 0, y: 0, width: 4, height: 4))
        }
    }

    /// Builds a PNG signature + valid-CRC IHDR chunk with custom pixel dimensions.
    private func makeSyntheticPngHeader(width: UInt32, height: UInt32) -> Data {
        var data = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
        data.append(contentsOf: [0x00, 0x00, 0x00, 0x0D])

        var ihdrBody = Data([0x49, 0x48, 0x44, 0x52])
        var w = width.bigEndian
        withUnsafeBytes(of: &w) { ihdrBody.append(contentsOf: $0) }
        var h = height.bigEndian
        withUnsafeBytes(of: &h) { ihdrBody.append(contentsOf: $0) }
        ihdrBody.append(contentsOf: [0x08, 0x06, 0x00, 0x00, 0x00])
        data.append(ihdrBody)

        var crc = pngCrc32(ihdrBody).bigEndian
        withUnsafeBytes(of: &crc) { data.append(contentsOf: $0) }
        data.append(contentsOf: [0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82])
        return data
    }

    private func pngCrc32(_ bytes: Data) -> UInt32 {
        var crc: UInt32 = 0xFFFF_FFFF
        for byte in bytes {
            crc ^= UInt32(byte)
            for _ in 0..<8 {
                if (crc & 1) != 0 {
                    crc = (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >>= 1
                }
            }
        }
        return crc ^ 0xFFFF_FFFF
    }
}

private actor EndpointMockState {
    private(set) var callCount = 0

    func record(endpoint: URL, token: String?) {
        _ = (endpoint, token)
        callCount += 1
    }
}

private actor RenderCounter {
    private(set) var value = 0

    func increment() -> Int {
        value += 1
        return value
    }
}

private final class SyncAsyncGate: @unchecked Sendable {
    private let lock = NSLock()
    private var started = false
    private var released = false
    private var startWaiters: [CheckedContinuation<Void, Never>] = []
    private var releaseWaiters: [CheckedContinuation<Void, Never>] = []

    func signalStarted() {
        let waiters = markStarted()
        waiters.forEach { $0.resume() }
    }

    func waitUntilStarted() async {
        await withCheckedContinuation { cont in
            self.enqueueStartWaiter(cont)
        }
    }

    func release() {
        let waiters = markReleased()
        waiters.forEach { $0.resume() }
    }

    func waitForRelease() async {
        await withCheckedContinuation { cont in
            self.enqueueReleaseWaiter(cont)
        }
    }

    private func markStarted() -> [CheckedContinuation<Void, Never>] {
        lock.lock()
        defer { lock.unlock() }
        started = true
        let waiters = startWaiters
        startWaiters.removeAll()
        return waiters
    }

    private func enqueueStartWaiter(_ cont: CheckedContinuation<Void, Never>) {
        let immediate: Bool
        lock.lock()
        if started {
            immediate = true
        } else {
            immediate = false
            startWaiters.append(cont)
        }
        lock.unlock()
        if immediate {
            cont.resume()
        }
    }

    private func markReleased() -> [CheckedContinuation<Void, Never>] {
        lock.lock()
        defer { lock.unlock() }
        released = true
        let waiters = releaseWaiters
        releaseWaiters.removeAll()
        return waiters
    }

    private func enqueueReleaseWaiter(_ cont: CheckedContinuation<Void, Never>) {
        let immediate: Bool
        lock.lock()
        if released {
            immediate = true
        } else {
            immediate = false
            releaseWaiters.append(cont)
        }
        lock.unlock()
        if immediate {
            cont.resume()
        }
    }
}

private actor CancellationFlag {
    private var cancelled = false

    func markCancelled() {
        cancelled = true
    }

    func waitUntilCancelled(timeoutNanoseconds: UInt64) async -> Bool {
        let step: UInt64 = 10_000_000
        var elapsed: UInt64 = 0
        while !cancelled && elapsed < timeoutNanoseconds {
            try? await Task.sleep(nanoseconds: step)
            elapsed += step
        }
        return cancelled
    }
}
