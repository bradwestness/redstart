import Foundation
import RedstartCore
import XCTest
@testable import Redstart

private final class HandsFreeLifecycleStubTokenStore: TokenStoring, @unchecked Sendable {
    func token(forHostId hostId: String) -> String? { nil }
    func saveToken(_ token: String?, forHostId hostId: String) {}
    func deleteToken(forHostId hostId: String) {}
}

@MainActor
final class HandsFreeCockpitLifecycleTests: XCTestCase {
    private var suiteName: String!
    private var defaults: UserDefaults!
    private var profileStore: HostProfileStore!

    override func setUp() {
        super.setUp()
        suiteName = "cc.westness.redstart.handsfree.lifecycle.\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suiteName)!
        profileStore = HostProfileStore(defaults: defaults, tokens: HandsFreeLifecycleStubTokenStore())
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
        store.connectionEpoch = 4
        store.connectionState = .connected
        store.activeSessionId = "s-1"
        return store
    }

    // MARK: - HF-R2-001: sendVoicePrompt Failure Recovery & Steer Preservation

    func testVoicePromptFailureSpeaksCueResumesListeningAndPreservesSteerGenerating() async {
        let driver = FakeHandsFreeAudioDriver()
        let store = makeStore(driver: driver)
        store.enterHandsFreeMode()
        XCTAssertTrue(driver.isListening)

        // Utterance dropped when no client / session creation already in flight recovers instead of stalling.
        store.activeSessionId = nil
        store.isCreatingSession = true
        driver.deliverUtterance("Start a fresh session")
        XCTAssertTrue(driver.isSpeaking)
        XCTAssertEqual(driver.spokenQueue.last, "Could not send message.")
        driver.drainSpeechQueue()
        await waitUntil { driver.isListening }
        XCTAssertTrue(driver.isListening)

        // Normal voice prompt RPC failure clears isGenerating, speaks cue, and resumes relistening.
        store.isCreatingSession = false
        store.activeSessionId = "s-1"
        driver.cancelListening()
        store.isGenerating = true
        store.handleVoicePromptFailure(
            targetSessionId: "s-1",
            wasSteer: false,
            epoch: store.connectionEpoch,
            selectGen: store.sessionSelectGen,
            errorMessage: "RPC error"
        )
        XCTAssertFalse(store.isGenerating)
        XCTAssertEqual(store.errorNotice, "RPC error")
        XCTAssertTrue(driver.isSpeaking)
        XCTAssertEqual(driver.spokenQueue.last, "Could not send message.")
        driver.drainSpeechQueue()
        await waitUntil { driver.isListening }
        XCTAssertTrue(driver.isListening)

        // Failed steer RPC during an active turn preserves isGenerating == true and does not drop to .ready.
        driver.cancelListening()
        store.isGenerating = true
        store.errorNotice = nil
        let spokenCountBeforeSteerFail = driver.spokenQueue.count
        store.handleVoicePromptFailure(
            targetSessionId: "s-1",
            wasSteer: true,
            epoch: store.connectionEpoch,
            selectGen: store.sessionSelectGen,
            errorMessage: "Steer rejected"
        )
        XCTAssertTrue(store.isGenerating)
        XCTAssertEqual(store.handsFreeCoordinator.currentPhase, .thinking)
        XCTAssertEqual(store.errorNotice, "Steer rejected")
        XCTAssertEqual(driver.spokenQueue.count, spokenCountBeforeSteerFail)

        // Stale epoch failures are ignored.
        store.handleVoicePromptFailure(
            targetSessionId: "s-1",
            wasSteer: false,
            epoch: store.connectionEpoch + 99,
            selectGen: store.sessionSelectGen,
            errorMessage: "Stale error"
        )
        XCTAssertTrue(store.isGenerating)
        XCTAssertEqual(store.errorNotice, "Steer rejected")
    }

    // MARK: - HF-R2-01: AVAudioSession Playback Deactivation Policy

    func testVoiceDictationPlaybackAudioSessionDeactivationPolicy() {
        // Deactivates only when playback session is owned and controller is fully idle.
        XCTAssertTrue(
            VoiceDictationController.shouldDeactivatePlaybackSession(
                playbackAudioSessionActive: true,
                recordAudioSessionActive: false,
                isSpeaking: false,
                state: .idle
            )
        )
        XCTAssertTrue(
            VoiceDictationController.shouldDeactivatePlaybackSession(
                playbackAudioSessionActive: true,
                recordAudioSessionActive: false,
                isSpeaking: false,
                state: .error("transient")
            )
        )

        // Never deactivates if playback was not activated, recording owns the session,
        // TTS is still speaking, or mic capture/permission is active.
        XCTAssertFalse(
            VoiceDictationController.shouldDeactivatePlaybackSession(
                playbackAudioSessionActive: false,
                recordAudioSessionActive: false,
                isSpeaking: false,
                state: .idle
            )
        )
        XCTAssertFalse(
            VoiceDictationController.shouldDeactivatePlaybackSession(
                playbackAudioSessionActive: true,
                recordAudioSessionActive: true,
                isSpeaking: false,
                state: .idle
            )
        )
        XCTAssertFalse(
            VoiceDictationController.shouldDeactivatePlaybackSession(
                playbackAudioSessionActive: true,
                recordAudioSessionActive: false,
                isSpeaking: true,
                state: .idle
            )
        )
        XCTAssertFalse(
            VoiceDictationController.shouldDeactivatePlaybackSession(
                playbackAudioSessionActive: true,
                recordAudioSessionActive: false,
                isSpeaking: false,
                state: .requestingPermission
            )
        )
        XCTAssertFalse(
            VoiceDictationController.shouldDeactivatePlaybackSession(
                playbackAudioSessionActive: true,
                recordAudioSessionActive: false,
                isSpeaking: false,
                state: .listening(transcript: "hi", lockedHandsFree: true)
            )
        )

        let controller = VoiceDictationController()
        XCTAssertFalse(controller.playbackAudioSessionActive)
        controller.stopSpeaking()
        XCTAssertFalse(controller.isSpeaking)
        XCTAssertFalse(controller.playbackAudioSessionActive)
        // Stale utterance end notifications are safely ignored.
        controller.handleUtteranceEnded(generation: 999, utteranceId: 1)
        XCTAssertFalse(controller.isSpeaking)
        XCTAssertFalse(controller.playbackAudioSessionActive)
    }

    // MARK: - HF-R2-02: Phone-Bridge Speak Routes Through HandsFreeCockpitCoordinator

    func testPhoneBridgeSpeakRespectsHandsFreeCoordinatorGuardsAndDoesNotInterruptPrompts() async {
        let driver = FakeHandsFreeAudioDriver()
        let store = makeStore(driver: driver)
        store.spokenRepliesEnabled = true
        store.enterHandsFreeMode()

        let speakJson = """
        {"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"speak","text":"Background status update.","sessionId":"s-1"}}
        """

        // Case 1: User is actively listening -> phone-bridge speak must NOT interrupt mic.
        XCTAssertTrue(driver.isListening)
        store.handleRawNotification(speakJson, epoch: store.connectionEpoch)
        XCTAssertTrue(driver.isListening)
        XCTAssertTrue(driver.spokenQueue.isEmpty)
        XCTAssertEqual(store.phoneActionBanner?.subtitle, "Background status update.")

        // Case 2: Interactive permission prompt is active -> phone-bridge speak must NOT interrupt it.
        let perm = PendingPermission(
            requestId: 55,
            requestIdJson: "55",
            sessionId: "s-1",
            title: "Run git push",
            options: [
                PermissionOption(optionId: "allow-once", name: "Allow once", kind: "allow_once"),
                PermissionOption(optionId: "deny", name: "Deny", kind: "reject_once"),
            ],
            questions: []
        )
        store.pendingPermissions = [perm]
        store.handsFreeCoordinator.onInteractiveStateChanged()
        let queueAfterPerm = driver.spokenQueue
        XCTAssertTrue(queueAfterPerm.last?.contains("Run git push") == true)
        store.handleRawNotification(speakJson, epoch: store.connectionEpoch)
        XCTAssertEqual(driver.spokenQueue, queueAfterPerm)

        // Clear interactive prompt and drain speech; then pause -> speak must be suppressed.
        store.pendingPermissions = []
        driver.stopSpeaking()
        store.handsFreeCoordinator.togglePause()
        XCTAssertTrue(store.handsFreeCoordinator.isPaused)
        store.handleRawNotification(speakJson, epoch: store.connectionEpoch)
        XCTAssertEqual(driver.spokenQueue, queueAfterPerm)

        // Unpause and background -> speak must be suppressed.
        store.handsFreeCoordinator.togglePause()
        store.handsFreeCoordinator.handleScenePhaseChanged(isForeground: false)
        store.handleRawNotification(speakJson, epoch: store.connectionEpoch)
        XCTAssertEqual(driver.spokenQueue, queueAfterPerm)

        // Foreground during a barge-in muted turn -> speak must be suppressed.
        store.isGenerating = true
        store.handsFreeCoordinator.handleScenePhaseChanged(isForeground: true)
        store.handsFreeCoordinator.onAssistantTextDelta("Streaming line. ")
        store.handsFreeCoordinator.handlePrimaryAction() // barge-in
        driver.cancelListening()
        let queueAfterBargeIn = driver.spokenQueue
        store.handleRawNotification(speakJson, epoch: store.connectionEpoch)
        XCTAssertEqual(driver.spokenQueue, queueAfterBargeIn)

        // Clear barge-in via turn finish, stay idle (not listening), and deliver speak -> queues cleanly & relistens.
        store.isGenerating = false
        store.handsFreeCoordinator.onTurnFinished()
        driver.cancelListening()
        store.handleRawNotification(speakJson, epoch: store.connectionEpoch)
        XCTAssertEqual(driver.spokenQueue.last, "Background status update.")
        XCTAssertTrue(driver.isSpeaking)
        driver.drainSpeechQueue()
        await waitUntil { driver.isListening }
        XCTAssertTrue(driver.isListening)
    }

    // MARK: - HF-R2-002: Raw Notification turnFinished Calls onTurnFinished()

    func testRawNotificationTurnFinishedClearsBargeInMuteFlushesChunkerAndResumesRelisten() async {
        let driver = FakeHandsFreeAudioDriver()
        let store = makeStore(driver: driver)
        store.enterHandsFreeMode()
        driver.cancelListening()

        let activeTurnDoneJson = """
        {"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"turn_finished","sessionId":"s-1","stopReason":"end_turn"}}
        """
        let otherTurnDoneJson = """
        {"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"turn_finished","sessionId":"s-other","stopReason":"end_turn"}}
        """

        // Part 1: Barge-in during a server-pushed turn + CoreRawNotification.turnFinished clears bargeInMutedTurn.
        store.isGenerating = true
        store.handsFreeCoordinator.onAssistantTextDelta("Initial sentence. ")
        store.handsFreeCoordinator.handlePrimaryAction() // barge-in -> sets bargeInMutedTurn = true
        XCTAssertTrue(driver.isListening)

        // Another session's turn_finished must not affect active session.
        store.handleRawNotification(otherTurnDoneJson, epoch: store.connectionEpoch)
        XCTAssertTrue(store.isGenerating)

        // Active session's raw turn_finished clears isGenerating and bargeInMutedTurn without cutting off user's open mic.
        store.handleRawNotification(activeTurnDoneJson, epoch: store.connectionEpoch)
        XCTAssertFalse(store.isGenerating)
        XCTAssertTrue(driver.isListening)

        // Next turn's streaming text is NOT stuck muted!
        driver.cancelListening()
        store.isGenerating = true
        store.handsFreeCoordinator.onAssistantTextDelta("Trailing unpunctuated update")
        XCTAssertFalse(driver.isSpeaking)

        // Part 2: CoreRawNotification.turnFinished flushes unpunctuated trailing text and schedules relisten when drained.
        store.handleRawNotification(activeTurnDoneJson, epoch: store.connectionEpoch)
        XCTAssertFalse(store.isGenerating)
        XCTAssertEqual(driver.spokenQueue.last, "Trailing unpunctuated update")
        XCTAssertTrue(driver.isSpeaking)

        // Duplicate RedstartEvent.turnFinished for the same turn is idempotent (does not duplicate speech).
        let countBeforeDup = driver.spokenQueue.count
        store.handleEvent(.turnFinished(sessionId: "s-1", stopReason: "end_turn"), epoch: store.connectionEpoch)
        XCTAssertEqual(driver.spokenQueue.count, countBeforeDup)

        driver.drainSpeechQueue()
        await waitUntil { driver.isListening }
        XCTAssertTrue(driver.isListening)
    }
}
