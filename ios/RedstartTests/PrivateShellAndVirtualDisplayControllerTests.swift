import Foundation
import RedstartCore
import XCTest
@testable import Redstart

final class PrivateShellAndVirtualDisplayControllerTests: XCTestCase {
    @MainActor
    func testPrivateShellAttachTabUsesHandoffTokenAndFailsGracefullyWithoutSpawningDuplicate() async {
        let state = FakePtyHarness()
        let tab = makeSamplePtyTab(sessionId: "pty-persist", persistent: true)
        state.setHandoff(
            CorePtyHandoffToken(
                sessionId: "pty-persist",
                resumeToken: "tok-single-use",
                label: "Dev",
                shell: "/bin/zsh",
                cwd: "/repo",
                persistent: true
            )
        )
        let controller = PrivateShellController(dependencies: state.dependencies())
        controller.configure(baseUrl: "wss://workstation.tail.ts.net/acp", token: "t", cwd: "/repo")
        controller.attachTab(tab)

        await waitUntil { state.snapshotConnectCalls().count == 1 }
        XCTAssertEqual(state.snapshotHandoffRequests(), ["pty-persist"])
        let call = state.snapshotConnectCalls().first
        XCTAssertEqual(call?.resumeSessionId, "pty-persist")
        XCTAssertEqual(call?.resumeToken, "tok-single-use")

        state.setHandoff(nil)
        controller.attachTab(tab)
        await waitUntil {
            if case .failed = controller.connectionState { return true }
            return false
        }
        XCTAssertEqual(state.snapshotConnectCalls().count, 1)
    }

    @MainActor
    func testPrivateShellBootstrapHonorsDismissalAndHostSwitchClearsStaleTabs() async {
        let state = FakePtyHarness()
        let tab = makeSamplePtyTab(sessionId: "pty-a", persistent: true)
        let enteredFetch = DispatchSemaphore(value: 0)
        let releaseFetch = DispatchSemaphore(value: 0)
        var deps = state.dependencies()
        deps.fetchTabs = { _, _ in
            enteredFetch.signal()
            _ = releaseFetch.wait(timeout: .now() + 2)
            return [tab]
        }
        let controller = PrivateShellController(dependencies: deps)
        let bootTask = Task {
            await controller.bootstrap(baseUrl: "wss://host-a.tail.ts.net/acp", token: nil, cwd: ".")
        }
        await waitForSemaphore(enteredFetch)
        controller.dismissCleanup()
        bootTask.cancel()
        releaseFetch.signal()
        await bootTask.value
        XCTAssertEqual(state.snapshotConnectCalls().count, 0)

        controller.tabs = [tab]
        controller.configure(baseUrl: "wss://host-b.tail.ts.net/acp", token: nil, cwd: ".")
        XCTAssertTrue(controller.tabs.isEmpty)
        XCTAssertNil(controller.activeTabId)
    }

    @MainActor
    func testPrivateShellReconnectNowAndClosedPreserveFailedState() async {
        let state = FakePtyHarness()
        state.setShouldThrowConnect(true)
        let controller = PrivateShellController(dependencies: state.dependencies())
        controller.configure(baseUrl: "wss://workstation.tail.ts.net/acp", token: nil, cwd: ".")
        controller.connectNewTab(label: "Build", persistent: false)

        await waitUntil {
            if case .failed = controller.connectionState { return true }
            return false
        }
        XCTAssertEqual(state.snapshotConnectCalls().count, 1)

        // Retry after initial failure must start a fresh connection rather than waking a dead client.
        state.setShouldThrowConnect(false)
        controller.reconnectNow()
        await waitUntil { state.snapshotConnectCalls().count == 2 }
        XCTAssertEqual(state.snapshotReconnectWakeCount(), 0)

        let listener = state.snapshotLatestListener()
        listener?.onReconnecting(attempt: 1, reason: "network lost")
        await waitUntil {
            if case .reconnecting = controller.connectionState { return true }
            return false
        }
        controller.reconnectNow()
        XCTAssertEqual(state.snapshotReconnectWakeCount(), 1)

        // Fatal error followed by close must preserve `.failed` (not overwrite with `.idle`).
        listener?.onError(message: "session expired")
        listener?.onClosed()
        await waitUntil {
            if case .failed(let msg) = controller.connectionState { return msg == "session expired" }
            return false
        }
    }

    @MainActor
    func testVirtualDisplayDismissalClosedAndHumanControlAutoSwitch() async {
        let state = FakeVirtualDisplayHarness()
        let summary = makeSampleDisplay(id: "vd-1", mode: "agent_autonomous")
        let enteredCreate = DispatchSemaphore(value: 0)
        let releaseCreate = DispatchSemaphore(value: 0)
        var deps = state.dependencies()
        deps.createDisplay = { _, _, _, _, _ in
            enteredCreate.signal()
            _ = releaseCreate.wait(timeout: .now() + 2)
            return summary
        }
        let controller = VirtualDisplayController(dependencies: deps)
        await controller.bootstrap(baseUrl: "wss://workstation.tail.ts.net/acp", token: nil)

        let launchTask = Task { await controller.createAndConnect(initialUrl: "example.com") }
        await waitForSemaphore(enteredCreate)
        controller.dismissCleanup()
        releaseCreate.signal()
        await launchTask.value
        XCTAssertEqual(state.snapshotConnectCount(), 0)

        await controller.bootstrap(baseUrl: "wss://workstation.tail.ts.net/acp", token: nil)
        controller.attach(summary: summary)
        await waitUntil { state.snapshotConnectCount() == 1 }

        controller.navigate(rawUrl: "example.com")
        controller.history("back")
        XCTAssertEqual(
            state.snapshotActions(),
            [
                "control:human_control",
                "navigate:https://example.com",
                "control:human_control",
                "history:back",
            ]
        )

        let humanSummary = makeSampleDisplay(id: "vd-1", mode: "human_control")
        state.snapshotLatestListener()?.onConnected(fingerprint: "fp-1234", summary: humanSummary)
        await waitUntil { controller.isHumanControl && controller.fingerprint == "fp-1234" }

        state.snapshotLatestListener()?.onClosed(reason: "browser exited")
        await waitUntil { controller.activeSummary == nil }
        XCTAssertFalse(controller.isHumanControl)
        XCTAssertNil(controller.fingerprint)
        XCTAssertNil(controller.frameImage)
        XCTAssertEqual(controller.errorMessage, "browser exited")
    }

    @MainActor
    func testPrivateShellBootstrapDefaultsPersistentPreservesLiveTabClearsSnapshotAndFlagsInsecure() async {
        let state = FakePtyHarness()
        let controller = PrivateShellController(dependencies: state.dependencies())

        // Plaintext remote ws:// immediately transitions to .insecureTransport without connecting.
        await controller.bootstrap(baseUrl: "ws://100.64.0.9:9123/acp", token: nil, cwd: ".")
        XCTAssertTrue(controller.connectionState.isInsecureTransport)
        XCTAssertEqual(state.snapshotConnectCalls().count, 0)

        // Fresh bootstrap on secure host defaults to persistent: true.
        await controller.bootstrap(baseUrl: "wss://host-a.tail.ts.net/acp", token: "t1", cwd: "/repo")
        await waitUntil { state.snapshotConnectCalls().count == 1 }
        XCTAssertEqual(state.snapshotConnectCalls().first?.persistent, true)

        state.snapshotLatestListener()?.onConnected(shell: "/bin/zsh", cwd: "/repo", fingerprint: "fp-1")
        await waitUntil { controller.connectionState.isLive && controller.snapshot != nil }

        // Re-running bootstrap on the same host & token preserves the live session.
        await controller.bootstrap(baseUrl: "wss://host-a.tail.ts.net/acp", token: "t1", cwd: "/repo/sub")
        XCTAssertEqual(state.snapshotConnectCalls().count, 1)
        XCTAssertEqual(state.snapshotDetachCount(), 0)
        XCTAssertEqual(state.snapshotDisconnectCount(), 0)

        // Switching tabs detaches (never disconnects) and clears stale snapshot immediately.
        let tabB = makeSamplePtyTab(sessionId: "pty-b", persistent: false)
        state.setHandoff(
            CorePtyHandoffToken(
                sessionId: "pty-b",
                resumeToken: "tok-b",
                label: "Temp",
                shell: "/bin/zsh",
                cwd: "/repo",
                persistent: false
            )
        )
        controller.attachTab(tabB)
        XCTAssertNil(controller.snapshot)
        XCTAssertEqual(state.snapshotDetachCount(), 1)
        XCTAssertEqual(state.snapshotDisconnectCount(), 0)
        await waitUntil { state.snapshotConnectCalls().count == 2 }

        // Dismissing detaches even a non-persistent tab (letting server grace timer handle cleanup).
        controller.dismissCleanup()
        XCTAssertEqual(state.snapshotDetachCount(), 2)
        XCTAssertEqual(state.snapshotDisconnectCount(), 0)

        // Re-bootstrapping with only a non-persistent host tab still attaches tabs.first.
        state.setFetchedTabs([tabB])
        await controller.bootstrap(baseUrl: "wss://host-a.tail.ts.net/acp", token: "t1", cwd: "/repo")
        await waitUntil { state.snapshotConnectCalls().count == 3 }
        XCTAssertEqual(state.snapshotConnectCalls().last?.resumeSessionId, "pty-b")
    }

    @MainActor
    func testVirtualDisplayAttachFailureTearsDownWhileInStreamErrorKeepsSession() async {
        let state = FakeVirtualDisplayHarness()
        state.setShouldThrowConnect(true)
        let summary = makeSampleDisplay(id: "vd-err", mode: "human_control")
        let controller = VirtualDisplayController(dependencies: state.dependencies())
        await controller.bootstrap(baseUrl: "wss://host-a.tail.ts.net/acp", token: nil)

        controller.attach(summary: summary)
        await waitUntil { controller.errorMessage != nil && controller.activeSummary == nil }
        XCTAssertFalse(controller.isHumanControl)
        XCTAssertGreaterThanOrEqual(state.snapshotDisconnectCount(), 1)
        controller.navigate(rawUrl: "example.com")
        XCTAssertTrue(state.snapshotActions().isEmpty)

        // Mid-stream onError must surface message without clearing the live session.
        state.setShouldThrowConnect(false)
        controller.attach(summary: summary)
        await waitUntil { state.snapshotConnectCount() == 2 }
        state.snapshotLatestListener()?.onConnected(fingerprint: "fp-ok", summary: summary)
        await waitUntil { controller.fingerprint == "fp-ok" }
        state.snapshotLatestListener()?.onError(message: "transient frame warning")
        await waitUntil { controller.errorMessage == "transient frame warning" }
        XCTAssertEqual(controller.activeSummary?.id, "vd-err")
    }

    @MainActor
    func testVirtualDisplayCloseAndRefreshDoNotInvalidateConcurrentCreateAndConnect() async {
        let state = FakeVirtualDisplayHarness()
        let oldDisplay = makeSampleDisplay(id: "vd-old", mode: "human_control")
        let newDisplay = makeSampleDisplay(id: "vd-new", mode: "agent_autonomous")
        let closeEntered = DispatchSemaphore(value: 0)
        let closeRelease = DispatchSemaphore(value: 0)
        let createEntered = DispatchSemaphore(value: 0)
        let createRelease = DispatchSemaphore(value: 0)

        var deps = state.dependencies()
        deps.closeDisplay = { _, _, _ in
            closeEntered.signal()
            _ = closeRelease.wait(timeout: .now() + 2)
            return true
        }
        deps.createDisplay = { _, _, _, _, _ in
            createEntered.signal()
            _ = createRelease.wait(timeout: .now() + 2)
            return newDisplay
        }

        let controller = VirtualDisplayController(dependencies: deps)
        await controller.bootstrap(baseUrl: "wss://host-a.tail.ts.net/acp", token: nil)
        controller.sessions = [oldDisplay]
        controller.attach(summary: oldDisplay)
        await waitUntil { state.snapshotConnectCount() == 1 }

        let closeTask = Task { await controller.closeActiveSession() }
        await waitForSemaphore(closeEntered)
        XCTAssertTrue(controller.isLoading)
        XCTAssertNil(controller.activeSummary)

        let createTask = Task { await controller.createAndConnect(initialUrl: "example.com") }
        await waitForSemaphore(createEntered)

        // Trailing close completion + manual refreshSessions must NOT invalidate in-flight createAndConnect.
        closeRelease.signal()
        await closeTask.value
        await controller.refreshSessions(autoAttach: false)
        XCTAssertTrue(controller.isLoading)

        createRelease.signal()
        await createTask.value
        await waitUntil { state.snapshotConnectCount() == 2 }
        XCTAssertEqual(controller.activeSummary?.id, "vd-new")
        XCTAssertTrue(controller.sessions.contains(where: { $0.id == "vd-new" }))
        XCTAssertFalse(controller.isLoading)
    }
}

private struct FakeTestError: Error {}

private func makeSamplePtyTab(sessionId: String, persistent: Bool) -> CorePtyTabSummary {
    CorePtyTabSummary(
        sessionId: sessionId,
        label: "Dev",
        shell: "/bin/zsh",
        cwd: "/repo",
        attached: false,
        persistent: persistent,
        foregroundProcess: nil,
        programStatus: nil,
        statusDetail: nil,
        createdAtMs: 1,
        lastActivityMs: 2
    )
}

private func makeSampleDisplay(id: String, mode: String) -> CoreVirtualDisplaySummary {
    CoreVirtualDisplaySummary(
        id: id,
        backend: "chromium_cdp",
        url: "https://example.com",
        title: "Example",
        width: 1280,
        height: 800,
        controlMode: mode,
        computerUseEnabled: true,
        viewerCount: 1,
        createdAtMs: 1,
        lastActivityMs: 2,
        takeoverReason: nil
    )
}

@MainActor
private func waitUntil(timeoutSeconds: Double = 2.0, _ predicate: @escaping @MainActor () -> Bool) async {
    let deadline = Date().addingTimeInterval(timeoutSeconds)
    while !predicate() && Date() < deadline {
        try? await Task.sleep(for: .milliseconds(10))
    }
    XCTAssertTrue(predicate())
}

private func waitForSemaphore(_ semaphore: DispatchSemaphore) async {
    await withCheckedContinuation { continuation in
        DispatchQueue.global(qos: .userInitiated).async {
            _ = semaphore.wait(timeout: .now() + 2)
            continuation.resume()
        }
    }
}

private final class FakePtyHarness: @unchecked Sendable {
    struct ConnectCall {
        let label: String?
        let persistent: Bool
        let resumeSessionId: String?
        let resumeToken: String?
    }

    private let lock = NSLock()
    private var fetchedTabs: [CorePtyTabSummary] = []
    private var handoff: CorePtyHandoffToken?
    private var shouldThrowConnect = false
    private var handoffRequests: [String] = []
    private var connectCalls: [ConnectCall] = []
    private var reconnectWakeCount = 0
    private var detachCount = 0
    private var disconnectCount = 0
    private var latestListener: PtyEventListener?

    func setFetchedTabs(_ value: [CorePtyTabSummary]) { lock.withLock { fetchedTabs = value } }
    func setHandoff(_ value: CorePtyHandoffToken?) { lock.withLock { handoff = value } }
    func setShouldThrowConnect(_ value: Bool) { lock.withLock { shouldThrowConnect = value } }
    func snapshotHandoffRequests() -> [String] { lock.withLock { handoffRequests } }
    func snapshotConnectCalls() -> [ConnectCall] { lock.withLock { connectCalls } }
    func snapshotReconnectWakeCount() -> Int { lock.withLock { reconnectWakeCount } }
    func snapshotDetachCount() -> Int { lock.withLock { detachCount } }
    func snapshotDisconnectCount() -> Int { lock.withLock { disconnectCount } }
    func snapshotLatestListener() -> PtyEventListener? { lock.withLock { latestListener } }

    func recordHandoff(_ sid: String) -> CorePtyHandoffToken? {
        lock.withLock {
            handoffRequests.append(sid)
            return handoff
        }
    }

    func recordConnect(_ call: ConnectCall) throws {
        let shouldFail = lock.withLock {
            connectCalls.append(call)
            return shouldThrowConnect
        }
        if shouldFail { throw FakeTestError() }
    }

    func recordWake() { lock.withLock { reconnectWakeCount += 1 } }
    func recordDetach() { lock.withLock { detachCount += 1 } }
    func recordDisconnect() { lock.withLock { disconnectCount += 1 } }

    func dependencies() -> PrivateShellDependencies {
        PrivateShellDependencies(
            fetchTabs: { [weak self] _, _ in self?.lock.withLock { self?.fetchedTabs } ?? [] },
            requestHandoff: { [weak self] _, _, sid in self?.recordHandoff(sid) },
            closeTab: { _, _, _ in true },
            makeClient: { [weak self] _, _, _, _, _, listener in
                self?.lock.withLock { self?.latestListener = listener }
                return FakePtyClient(harness: self)
            }
        )
    }
}

private final class FakePtyClient: RedstartPtyClientProtocol, @unchecked Sendable {
    weak var harness: FakePtyHarness?
    init(harness: FakePtyHarness?) { self.harness = harness }
    func connect() async throws {}
    func connectTab(label: String?, persistent: Bool, resumeSessionId: String?, resumeToken: String?) async throws {
        try harness?.recordConnect(
            .init(label: label, persistent: persistent, resumeSessionId: resumeSessionId, resumeToken: resumeToken)
        )
    }
    func detach() { harness?.recordDetach() }
    func disconnect() { harness?.recordDisconnect() }
    func reconnectNow() { harness?.recordWake() }
    func resize(cols: UInt16, rows: UInt16) async throws {}
    func sendBytesNow(data: Data) -> Bool { true }
    func sendInput(data: Data) async throws {}
    func sendTextNow(text: String, ctrlArmed: Bool) -> Bool { true }
    func setScrollback(offset: UInt32) -> PtyScreenSnapshot { snapshot() }
    func snapshot() -> PtyScreenSnapshot {
        PtyScreenSnapshot(
            cols: 80,
            rows: 24,
            cursorRow: 0,
            cursorCol: 0,
            cursorVisible: true,
            alternateScreen: false,
            title: "",
            scrollbackLen: 0,
            scrollbackOffset: 0,
            lines: []
        )
    }
    func updateSizeNow(cols: UInt16, rows: UInt16) {}
}

private final class FakeVirtualDisplayHarness: @unchecked Sendable {
    private let lock = NSLock()
    private var shouldThrowConnect = false
    private var connectCount = 0
    private var disconnectCount = 0
    private var actions: [String] = []
    private var latestListener: VirtualDisplayEventListener?

    func setShouldThrowConnect(_ value: Bool) { lock.withLock { shouldThrowConnect = value } }
    func snapshotConnectCount() -> Int { lock.withLock { connectCount } }
    func snapshotDisconnectCount() -> Int { lock.withLock { disconnectCount } }
    func snapshotActions() -> [String] { lock.withLock { actions } }
    func snapshotLatestListener() -> VirtualDisplayEventListener? { lock.withLock { latestListener } }

    func recordConnect() throws {
        let shouldFail = lock.withLock {
            connectCount += 1
            return shouldThrowConnect
        }
        if shouldFail { throw FakeTestError() }
    }
    func recordDisconnect() { lock.withLock { disconnectCount += 1 } }
    func recordAction(_ action: String) { lock.withLock { actions.append(action) } }

    func dependencies() -> VirtualDisplayDependencies {
        VirtualDisplayDependencies(
            fetchDisplays: { _, _ in
                CoreVirtualDisplayList(computerUseEnabled: true, browserAvailable: true, sessions: [])
            },
            createDisplay: { _, _, _, _, _ in nil },
            closeDisplay: { _, _, _ in true },
            deriveWsUrl: { _ in "wss://workstation.tail.ts.net/ws/vdisplay" },
            makeClient: { [weak self] _, _, listener in
                self?.lock.withLock { self?.latestListener = listener }
                return FakeVirtualDisplayClient(harness: self)
            }
        )
    }
}

private final class FakeVirtualDisplayClient: RedstartVirtualDisplayClientProtocol, @unchecked Sendable {
    weak var harness: FakeVirtualDisplayHarness?
    init(harness: FakeVirtualDisplayHarness?) { self.harness = harness }
    func closeRemote(reason: String) -> Bool { true }
    func connect(displayId: String, maxFps: UInt8, quality: UInt8) async throws { try harness?.recordConnect() }
    func disconnect() { harness?.recordDisconnect() }
    func history(direction: String) -> Bool { harness?.recordAction("history:\(direction)"); return true }
    func navigate(url: String) -> Bool { harness?.recordAction("navigate:\(url)"); return true }
    func resize(width: UInt16, height: UInt16) -> Bool { true }
    func sendKey(key: String, down: Bool, shift: Bool, ctrl: Bool, alt: Bool, meta: Bool) -> Bool { true }
    func sendPointer(action: String, x: Double, y: Double, button: String) -> Bool { true }
    func sendText(text: String) -> Bool { true }
    func sendWheel(x: Double, y: Double, deltaX: Double, deltaY: Double) -> Bool { true }
    func setControlMode(mode: String) -> Bool { harness?.recordAction("control:\(mode)"); return true }
}
