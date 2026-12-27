import Foundation
import RedstartCore
import XCTest
@testable import Redstart

private final class HandsFreeStubTokenStore: TokenStoring, @unchecked Sendable {
    func token(forHostId hostId: String) -> String? { nil }
    func saveToken(_ token: String?, forHostId hostId: String) {}
    func deleteToken(forHostId hostId: String) {}
}

@MainActor
final class HandsFreeCockpitEdgeCaseTests: XCTestCase {
    private var suiteName: String!
    private var defaults: UserDefaults!
    private var profileStore: HostProfileStore!

    override func setUp() {
        super.setUp()
        suiteName = "cc.westness.redstart.handsfree.edge.\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suiteName)!
        profileStore = HostProfileStore(defaults: defaults, tokens: HandsFreeStubTokenStore())
    }

    override func tearDown() {
        defaults.removePersistentDomain(forName: suiteName)
        super.tearDown()
    }

    private func waitUntil(
        timeoutSeconds: TimeInterval = 2.0,
        _ predicate: @MainActor () -> Bool
    ) async {
        let deadline = Date().addingTimeInterval(timeoutSeconds)
        while !predicate() && Date() < deadline {
            await Task.yield()
            try? await Task.sleep(nanoseconds: 10_000_000)
        }
    }

    private func makeStore(driver: FakeHandsFreeAudioDriver) -> RedstartAppStore {
        let coordinator = HandsFreeCockpitCoordinator(audio: driver, relistenDelayNanos: 0)
        let store = RedstartAppStore(profileStore: profileStore, handsFreeCoordinator: coordinator)
        store.connectionState = .connected
        store.activeSessionId = "s-1"
        return store
    }

    // MARK: - Barge-In Streaming Protection

    func testBargeInDuringStreamingTurnSuppressesSubsequentDeltasUntilSteerOrTurnFinish() {
        let driver = FakeHandsFreeAudioDriver()
        let coordinator = HandsFreeCockpitCoordinator(audio: driver, relistenDelayNanos: 0)
        var generating = true
        var sentPrompts: [String] = []

        coordinator.attachStoreBridge(
            HandsFreeStoreBridge(
                isConnected: { true },
                hasSession: { true },
                isGenerating: { generating },
                pendingPermissions: { [] },
                pendingElicitations: { [] },
                sendVoicePrompt: { sentPrompts.append($0) },
                cancelActiveTurn: {},
                respondToPermission: { _, _, _ in },
                respondToElicitation: { _, _, _ in }
            )
        )

        coordinator.enter()
        coordinator.onAssistantTextDelta("Sentence one. ")
        XCTAssertEqual(driver.spokenQueue, ["Sentence one."])
        XCTAssertTrue(driver.isSpeaking)

        // Tap to barge in during streaming turn.
        coordinator.handlePrimaryAction()
        XCTAssertFalse(driver.isSpeaking)
        XCTAssertTrue(driver.isListening)

        // Subsequent deltas and turn finish must NOT abort the user's open mic or talk over them.
        coordinator.onAssistantTextDelta("Sentence two. ")
        XCTAssertTrue(driver.isListening)
        XCTAssertFalse(driver.isSpeaking)
        XCTAssertEqual(driver.spokenQueue, ["Sentence one."])

        generating = false
        coordinator.onTurnFinished()
        XCTAssertTrue(driver.isListening)
        XCTAssertFalse(driver.isSpeaking)
        XCTAssertEqual(driver.spokenQueue, ["Sentence one."])

        // Delivering the user's prompt dispatches cleanly and re-enables TTS for the new turn.
        driver.deliverUtterance("Switch to unit tests instead")
        XCTAssertEqual(sentPrompts, ["Switch to unit tests instead"])

        generating = true
        coordinator.onAssistantTextDelta("Running unit tests now. ")
        XCTAssertEqual(driver.spokenQueue, ["Sentence one.", "Running unit tests now."])
        XCTAssertTrue(driver.isSpeaking)
    }

    func testMidTurnSteerUtteranceReenablesTtsForSteeredResponse() {
        let driver = FakeHandsFreeAudioDriver()
        let coordinator = HandsFreeCockpitCoordinator(audio: driver, relistenDelayNanos: 0)
        var sentPrompts: [String] = []

        coordinator.attachStoreBridge(
            HandsFreeStoreBridge(
                isConnected: { true },
                hasSession: { true },
                isGenerating: { true },
                pendingPermissions: { [] },
                pendingElicitations: { [] },
                sendVoicePrompt: { sentPrompts.append($0) },
                cancelActiveTurn: {},
                respondToPermission: { _, _, _ in },
                respondToElicitation: { _, _, _ in }
            )
        )

        coordinator.enter()
        coordinator.onAssistantTextDelta("First part. ")
        coordinator.handlePrimaryAction()
        XCTAssertTrue(driver.isListening)

        coordinator.onAssistantTextDelta("Ignored mid-barge-in. ")
        XCTAssertEqual(driver.spokenQueue, ["First part."])

        driver.deliverUtterance("Focus on error handling")
        XCTAssertEqual(sentPrompts, ["Focus on error handling"])

        coordinator.onAssistantTextDelta("Focusing on error handling. ")
        XCTAssertEqual(driver.spokenQueue, ["First part.", "Focusing on error handling."])
    }

    // MARK: - Permission & Elicitation Rollback

    func testPermissionAndElicitationRollbackCancelsOpenChatMicAndReannounces() async {
        let driver = FakeHandsFreeAudioDriver()
        let store = makeStore(driver: driver)
        store.enterHandsFreeMode()

        let perm = PendingPermission(
            requestId: 77,
            requestIdJson: "77",
            sessionId: "s-1",
            title: "Run cargo check",
            options: [
                PermissionOption(optionId: "allow-once", name: "Allow once", kind: "allow_once"),
                PermissionOption(optionId: "deny", name: "Deny", kind: "reject_once"),
            ],
            questions: []
        )
        store.pendingPermissions = [perm]
        store.handsFreeCoordinator.onInteractiveStateChanged()
        XCTAssertTrue(driver.spokenQueue.last?.contains("Run cargo check") == true)

        // Simulate voice approval, optimistic removal, and confirmation draining -> chat mic opens.
        store.handsFreeCoordinator.handlePrimaryAction()
        XCTAssertTrue(driver.isListening)
        driver.deliverUtterance("allow once")
        XCTAssertEqual(driver.spokenQueue.last, "Allowed.")
        store.pendingPermissions.removeAll()
        driver.drainSpeechQueue()
        await waitUntil { driver.isListening }
        XCTAssertTrue(driver.isListening)

        // RPC fails and rolls back: open mic MUST be cancelled and failure + prompt spoken.
        store.rollbackPermissionOnFailure(
            perm,
            originalIndex: 0,
            epoch: store.connectionEpoch,
            selectGen: store.sessionSelectGen,
            errorMessage: "RPC failed"
        )
        XCTAssertEqual(store.pendingPermissions.count, 1)
        XCTAssertFalse(driver.isListening)
        XCTAssertTrue(driver.isSpeaking)
        XCTAssertEqual(driver.spokenQueue.suffix(2).first, "Could not send response.")
        XCTAssertTrue(driver.spokenQueue.last?.contains("Permission requested: Run cargo check") == true)

        // Same verification for elicitation rollback while chat mic is open.
        store.pendingPermissions.removeAll()
        driver.drainSpeechQueue()
        await waitUntil { driver.isListening }
        XCTAssertTrue(driver.isListening)

        let elic = PendingElicitation(
            requestIdJson: "\"e-5\"",
            sessionId: "s-1",
            mode: "form",
            message: "Enable strict lint?",
            elicitationId: "e-5",
            url: nil,
            fields: [
                ElicitationFieldInfo(
                    name: "strict",
                    title: "Strict",
                    description: nil,
                    fieldType: "boolean",
                    required: true,
                    options: [],
                    defaultValue: nil
                ),
            ]
        )
        store.rollbackElicitationOnFailure(
            elic,
            originalIndex: 0,
            epoch: store.connectionEpoch,
            selectGen: store.sessionSelectGen,
            errorMessage: "Elicitation RPC failed"
        )
        XCTAssertEqual(store.pendingElicitations.count, 1)
        XCTAssertFalse(driver.isListening)
        XCTAssertTrue(driver.isSpeaking)
        XCTAssertEqual(driver.spokenQueue.suffix(2).first, "Could not send response.")
        XCTAssertTrue(driver.spokenQueue.last?.contains("Enable strict lint") == true)
    }

    // MARK: - Reconnect & Session Snapshot Hydration

    func testDisconnectReconnectAndSnapshotHydrationResumeHandsFreeLoop() async {
        let driver = FakeHandsFreeAudioDriver()
        let store = makeStore(driver: driver)
        store.enterHandsFreeMode()
        XCTAssertTrue(driver.isListening)

        // Disconnect tears down audio and transitions to .disconnected.
        store.connectionState = .disconnected
        store.handsFreeCoordinator.onConnectionChanged()
        XCTAssertFalse(driver.isListening)
        XCTAssertEqual(store.handsFreeCoordinator.currentPhase, .disconnected)

        // Reconnect resumes listening automatically.
        store.connectionState = .connected
        store.handsFreeCoordinator.onConnectionChanged()
        await waitUntil { driver.isListening }
        XCTAssertTrue(driver.isListening)

        // Session reload (`resetSessionScopedState` + `applySessionSnapshot`) hydrates pending permissions.
        store.resetSessionScopedState()
        XCTAssertFalse(driver.isListening)

        let permJson = """
        {"id": 99, "params": {"toolCall": {"title": "Run git status"}, "options": [{"optionId": "allow-once", "name": "Allow once", "kind": "allow_once"}, {"optionId": "deny", "name": "Deny", "kind": "reject_once"}]}}
        """
        let snapWithPerm = CoreSessionSnapshot(
            sessionId: "s-1",
            cwd: "/srv/repo",
            loadedFromAgent: true,
            shortCircuited: false,
            replaySeq: 1,
            items: [],
            pendingPermissionsJson: [permJson],
            pendingElicitationsJson: [],
            plan: [],
            configOptions: [],
            availableCommands: [],
            activeTurn: nil,
            usage: nil,
            catalogRev: 1
        )
        store.applySessionSnapshot(snapWithPerm)
        XCTAssertTrue(driver.isSpeaking)
        XCTAssertTrue(driver.spokenQueue.last?.contains("Run git status") == true)

        // Hydrating an idle snapshot without pending permissions resumes listening once speech drains.
        driver.stopSpeaking()
        let idleSnap = CoreSessionSnapshot(
            sessionId: "s-1",
            cwd: "/srv/repo",
            loadedFromAgent: true,
            shortCircuited: false,
            replaySeq: 2,
            items: [],
            pendingPermissionsJson: [],
            pendingElicitationsJson: [],
            plan: [],
            configOptions: [],
            availableCommands: [],
            activeTurn: nil,
            usage: nil,
            catalogRev: 2
        )
        store.applySessionSnapshot(idleSnap)
        await waitUntil { driver.isListening }
        XCTAssertTrue(driver.isListening)
    }

    // MARK: - .requestingPermission Cancellation & Empty Recognition Recovery

    func testPendingCaptureCancelledBeforeTtsAndEnterHandsFreeCancelsPendingDictation() {
        let driver = FakeHandsFreeAudioDriver()
        driver.startWithPendingCapture = true
        driver.dropSpeechWhenCannotSpeak = true
        let store = makeStore(driver: driver)

        // Simulate Push-to-Talk stuck in `.requestingPermission` when entering Hands-Free Mode.
        store.voiceController.state = .requestingPermission
        store.enterHandsFreeMode()
        XCTAssertEqual(store.voiceController.state, .idle)
        XCTAssertTrue(driver.isCapturePending)

        // Incoming assistant sentence cancels pending capture first so TTS is not dropped.
        store.handsFreeCoordinator.onAssistantTextDelta("Build succeeded. ")
        XCTAssertFalse(driver.isCapturePending)
        XCTAssertEqual(driver.spokenQueue, ["Build succeeded."])
        XCTAssertTrue(driver.isSpeaking)

        // Re-enter pending capture and verify interactive prompt also cancels it before TTS.
        driver.stopSpeaking()
        store.handsFreeCoordinator.handlePrimaryAction()
        XCTAssertTrue(driver.isCapturePending)
        store.pendingPermissions = [
            PendingPermission(
                requestId: 12,
                requestIdJson: "12",
                sessionId: "s-1",
                title: "Format files",
                options: [PermissionOption(optionId: "allow", name: "Allow once", kind: "allow_once")],
                questions: []
            ),
        ]
        store.handsFreeCoordinator.onInteractiveStateChanged()
        XCTAssertFalse(driver.isCapturePending)
        XCTAssertTrue(driver.spokenQueue.last?.contains("Format files") == true)
    }

    func testEmptyRecognitionFinishAndTerminalOutcomeKeepHandsFreeLoopAlive() async {
        // Pure terminal recognition resolver covers hands-free empty `isFinal` vs PTT.
        XCTAssertEqual(
            VoiceDictationController.resolveRecognitionTerminalOutcome(
                finalText: "  hello  ",
                errorMessage: nil,
                hasFinalCallback: true
            ),
            .deliverFinal("hello")
        )
        XCTAssertEqual(
            VoiceDictationController.resolveRecognitionTerminalOutcome(
                finalText: "   ",
                errorMessage: nil,
                hasFinalCallback: true
            ),
            .deliverFinal("")
        )
        XCTAssertEqual(
            VoiceDictationController.resolveRecognitionTerminalOutcome(
                finalText: "",
                errorMessage: "No speech",
                hasFinalCallback: true
            ),
            .reportError("No speech")
        )
        XCTAssertEqual(
            VoiceDictationController.resolveRecognitionTerminalOutcome(
                finalText: "",
                errorMessage: nil,
                hasFinalCallback: false
            ),
            .idle
        )

        // Empty `finishHandsFreeUtterance()` from tap-to-finish schedules relisten instead of stalling.
        let driver = FakeHandsFreeAudioDriver()
        let store = makeStore(driver: driver)
        store.enterHandsFreeMode()
        XCTAssertTrue(driver.isListening)

        store.handsFreeCoordinator.handlePrimaryAction()
        XCTAssertFalse(driver.isListening)
        await waitUntil { driver.isListening }
        XCTAssertTrue(driver.isListening)
    }

    // MARK: - Oscilloscope TimelineView Pause Settling

    func testOscilloscopeClockStateSettlesToZeroAndPausesAnimation() {
        let clock = OscilloscopeClockState()
        var now = Date(timeIntervalSince1970: 1_000)

        // Initially idle: animation is paused.
        XCTAssertFalse(clock.shouldAnimate(needsContinuous: false))

        // Active speaking drives amplitude above zero.
        clock.syncAnimationRequirement(needsContinuous: true)
        for _ in 0..<20 {
            now = now.addingTimeInterval(1.0 / 60.0)
            _ = clock.advance(now: now, phase: .speaking, normalizedLevel: 0)
        }
        XCTAssertGreaterThan(clock.amplitude, 0.05)
        XCTAssertTrue(clock.shouldAnimate(needsContinuous: true))

        // Transitioning to `.ready` enters settling mode so the wave decays smoothly.
        clock.syncAnimationRequirement(needsContinuous: false)
        XCTAssertTrue(clock.isSettling)
        XCTAssertTrue(clock.shouldAnimate(needsContinuous: false))

        // Step frames until amplitude decays to exact zero and triggers a single settle-stop.
        var scheduledGen: UInt64?
        for _ in 0..<300 {
            now = now.addingTimeInterval(1.0 / 60.0)
            _ = clock.advance(now: now, phase: .ready, normalizedLevel: 0)
            if let gen = clock.shouldScheduleSettleStop(needsContinuous: false) {
                scheduledGen = gen
                break
            }
        }
        XCTAssertEqual(clock.amplitude, 0)
        XCTAssertNotNil(scheduledGen)
        // Duplicate call while settle-stop is pending returns nil.
        XCTAssertNil(clock.shouldScheduleSettleStop(needsContinuous: false))

        // Completing the settle-stop pauses `TimelineView`.
        if let gen = scheduledGen {
            clock.completeSettleStop(generation: gen)
        }
        XCTAssertFalse(clock.isSettling)
        XCTAssertFalse(clock.shouldAnimate(needsContinuous: false))

        // Stale settle-stop generation cannot prematurely pause a subsequent settling cycle.
        clock.syncAnimationRequirement(needsContinuous: true)
        for _ in 0..<10 {
            now = now.addingTimeInterval(1.0 / 60.0)
            _ = clock.advance(now: now, phase: .speaking, normalizedLevel: 0)
        }
        clock.syncAnimationRequirement(needsContinuous: false)
        XCTAssertTrue(clock.isSettling)
        if let staleGen = scheduledGen {
            clock.completeSettleStop(generation: staleGen)
        }
        XCTAssertTrue(clock.isSettling)
    }
}
