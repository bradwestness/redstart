import RedstartCore
import XCTest
@testable import Redstart

@MainActor
final class HandsFreeCockpitTests: XCTestCase {
    // MARK: - Phase Resolution & Oscilloscope Math

    func testPhaseResolverMatchesStrictPriorityWaterfall() {
        XCTAssertEqual(
            HandsFreePhaseResolver.resolve(
                isConnected: false,
                hasSession: true,
                isListening: true,
                isSpeaking: true,
                isGenerating: true,
                hasPendingInput: true,
                isPaused: true
            ),
            .disconnected
        )
        XCTAssertEqual(
            HandsFreePhaseResolver.resolve(
                isConnected: true,
                hasSession: true,
                isListening: true,
                isSpeaking: true,
                isGenerating: true,
                hasPendingInput: true,
                isPaused: true
            ),
            .listening
        )
        XCTAssertEqual(
            HandsFreePhaseResolver.resolve(
                isConnected: true,
                hasSession: true,
                isListening: false,
                isSpeaking: true,
                isGenerating: true,
                hasPendingInput: true,
                isPaused: true
            ),
            .speaking
        )
        XCTAssertEqual(
            HandsFreePhaseResolver.resolve(
                isConnected: true,
                hasSession: true,
                isListening: false,
                isSpeaking: false,
                isGenerating: true,
                hasPendingInput: true,
                isPaused: true
            ),
            .paused
        )
        XCTAssertEqual(
            HandsFreePhaseResolver.resolve(
                isConnected: true,
                hasSession: true,
                isListening: false,
                isSpeaking: false,
                isGenerating: true,
                hasPendingInput: true,
                isPaused: false
            ),
            .needsInput
        )
        XCTAssertEqual(
            HandsFreePhaseResolver.resolve(
                isConnected: true,
                hasSession: true,
                isListening: false,
                isSpeaking: false,
                isGenerating: true,
                hasPendingInput: false,
                isPaused: false
            ),
            .thinking
        )
        XCTAssertEqual(
            HandsFreePhaseResolver.resolve(
                isConnected: true,
                hasSession: true,
                isListening: false,
                isSpeaking: false,
                isGenerating: false,
                hasPendingInput: false,
                isPaused: false
            ),
            .ready
        )
    }

    func testOscilloscopeStillnessFirstBehaviorAndWaveBounds() {
        // Quiet listening below silence gate stays dead-flat.
        XCTAssertEqual(
            HandsFreeOscilloscopeMath.targetEnvelope(phase: .listening, normalizedLevel: 0.05, timeSec: 1.0),
            0
        )
        XCTAssertFalse(HandsFreeOscilloscopeMath.phaseNeedsContinuousAnimation(phase: .listening, normalizedLevel: 0.05))
        XCTAssertFalse(HandsFreeOscilloscopeMath.phaseNeedsContinuousAnimation(phase: .paused, normalizedLevel: 0.9))
        XCTAssertFalse(HandsFreeOscilloscopeMath.phaseNeedsContinuousAnimation(phase: .ready, normalizedLevel: 0.9))

        // Active speech above silence gate deflects smoothly within 0...1.
        let activeEnv = HandsFreeOscilloscopeMath.targetEnvelope(phase: .listening, normalizedLevel: 0.8, timeSec: 1.0)
        XCTAssertGreaterThan(activeEnv, 0.5)
        XCTAssertLessThanOrEqual(activeEnv, 1.0)
        XCTAssertTrue(HandsFreeOscilloscopeMath.phaseNeedsContinuousAnimation(phase: .listening, normalizedLevel: 0.8))

        // Smooth amplitude snaps to 0 below epsilon on release.
        let snapped = HandsFreeOscilloscopeMath.smoothAmplitude(current: 0.001, target: 0, dtSeconds: 0.016)
        XCTAssertEqual(snapped, 0)

        // Wave endpoints stay anchored at 0 via sine window.
        XCTAssertEqual(
            HandsFreeOscilloscopeMath.sampleWaveY(xNorm: 0, phase: .speaking, amplitude: 0.8, timeSec: 1.2),
            0,
            accuracy: 0.0001
        )
        XCTAssertEqual(
            HandsFreeOscilloscopeMath.sampleWaveY(xNorm: 1, phase: .speaking, amplitude: 0.8, timeSec: 1.2),
            0,
            accuracy: 0.0001
        )
    }

    // MARK: - Streaming Markdown-to-Speech Chunker

    func testSpeechSentenceChunkerStripsCodeFencesAndMarkdownIncrementally() {
        let chunker = SpeechSentenceChunker()
        let first = chunker.append("Implemented **rate limiting** in [metrics](https://example.com). Next ")
        XCTAssertEqual(first, ["Implemented rate limiting in metrics."])

        let second = chunker.append("we skip code:\n```rust\nfn secret() {}\n```\nAll tests pass!")
        XCTAssertEqual(second, ["Next we skip code:"])

        let flushed = chunker.flush()
        XCTAssertEqual(flushed, ["All tests pass!"])
    }

    // MARK: - Voice Safety & Elicitation Classifier

    func testVoiceSafetyBlocksSensitiveIdentifiersAndPreventsAllowEscalation() {
        XCTAssertTrue(HandsFreeVoiceSafety.containsSensitiveText("Enter your apiKey to continue"))
        XCTAssertTrue(HandsFreeVoiceSafety.containsSensitiveText("SSH_KEY passphrase required"))
        XCTAssertTrue(HandsFreeVoiceSafety.containsSensitiveText("Provide OAuth bearer token"))
        XCTAssertFalse(HandsFreeVoiceSafety.containsSensitiveText("Run cargo test in src/rate_limit.rs"))

        let options = [
            PermissionOption(optionId: "opt-once", name: "Allow once", kind: "allow_once"),
            PermissionOption(optionId: "opt-always", name: "Allow always", kind: "allow_always"),
            PermissionOption(optionId: "opt-deny", name: "Reject", kind: "reject_once"),
        ]
        XCTAssertEqual(HandsFreeVoiceSafety.findAllowOnceOption(options)?.optionId, "opt-once")
        XCTAssertEqual(HandsFreeVoiceSafety.findAllowAlwaysOption(options)?.optionId, "opt-always")
        XCTAssertEqual(HandsFreeVoiceSafety.findDenyOption(options)?.optionId, "opt-deny")

        // Negated phrases never match allow-once or allow-always.
        XCTAssertFalse(HandsFreeVoiceSafety.isAllowOnceUtterance("do not allow"))
        XCTAssertFalse(HandsFreeVoiceSafety.isAllowAlwaysUtterance("never allow always"))
        XCTAssertTrue(HandsFreeVoiceSafety.isDenyUtterance("do not allow"))

        // Ambiguous "yes" never escalates to allow_always when allow_once is absent.
        let alwaysOnlyPerm = PendingPermission(
            requestId: 1,
            requestIdJson: "1",
            sessionId: "s1",
            title: "Run git push",
            options: [
                PermissionOption(optionId: "opt-always", name: "Allow always", kind: "allow_always"),
                PermissionOption(optionId: "opt-deny", name: "Deny", kind: "reject_once"),
            ],
            questions: []
        )
        let plan = HandsFreeVoiceElicitation.classify(permission: alwaysOnlyPerm)
        XCTAssertEqual(HandsFreeVoiceElicitation.parseVoiceAnswer(plan: plan, rawTranscript: "yes"), .unrecognized)
        if case .resolvePermission(_, let optId, _, _) = HandsFreeVoiceElicitation.parseVoiceAnswer(
            plan: plan,
            rawTranscript: "allow always"
        ) {
            XCTAssertEqual(optId, "opt-always")
        } else {
            XCTFail("Expected explicit allow always to resolve")
        }
    }

    func testVoiceElicitationKeepsSensitiveAndUrlFormsScreenOnlyAndParsesEnumChoice() {
        let sensitivePerm = PendingPermission(
            requestId: 2,
            requestIdJson: "2",
            sessionId: "s1",
            title: "Read ~/.ssh/id_ed25519 private_key",
            options: [PermissionOption(optionId: "a", name: "Allow once", kind: "allow_once")],
            questions: []
        )
        XCTAssertTrue(HandsFreeVoiceElicitation.classify(permission: sensitivePerm).isScreenOnly)

        let urlElic = PendingElicitation(
            requestIdJson: "\"e-url\"",
            sessionId: "s1",
            mode: "url",
            message: "Sign in via browser",
            elicitationId: "e-url",
            url: "https://example.com/oauth",
            fields: []
        )
        XCTAssertTrue(HandsFreeVoiceElicitation.classify(elicitation: urlElic).isScreenOnly)

        let enumElic = PendingElicitation(
            requestIdJson: "\"e-enum\"",
            sessionId: "s1",
            mode: "form",
            message: "Choose test runner",
            elicitationId: "e-enum",
            url: nil,
            fields: [
                ElicitationFieldInfo(
                    name: "runner",
                    title: "Runner",
                    description: nil,
                    fieldType: "enum",
                    required: true,
                    defaultValue: nil,
                    options: [
                        ElicitationOptionInfo(value: "cargo", label: "Cargo Test (Recommended)", description: nil),
                        ElicitationOptionInfo(value: "nextest", label: "Cargo Nextest", description: nil),
                    ]
                ),
            ]
        )
        let plan = HandsFreeVoiceElicitation.classify(elicitation: enumElic)
        XCTAssertFalse(plan.isScreenOnly)
        let answer = HandsFreeVoiceElicitation.parseVoiceAnswer(plan: plan, rawTranscript: "option 2")
        if case .resolveElicitation(_, let action, let json, let conf) = answer {
            XCTAssertEqual(action, "accept")
            XCTAssertEqual(json, "{\"runner\":\"nextest\"}")
            XCTAssertEqual(conf, "Selected Cargo Nextest.")
        } else {
            XCTFail("Expected enum choice resolution, got \(answer)")
        }
    }

    // MARK: - Cockpit Coordinator Lifecycle, Barge-In & Permissions

    func testCoordinatorLifecycleWakeLockStreamingTtsAndAutoRelisten() async {
        let driver = FakeHandsFreeAudioDriver()
        let coordinator = HandsFreeCockpitCoordinator(audio: driver, relistenDelayNanos: 0)
        var connected = true
        var generating = false
        var sentPrompts: [String] = []

        coordinator.attachStoreBridge(
            HandsFreeStoreBridge(
                isConnected: { connected },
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
        XCTAssertTrue(coordinator.isActive)
        XCTAssertEqual(driver.idleTimerDisabled, true)
        XCTAssertTrue(driver.isListening)
        XCTAssertEqual(coordinator.currentPhase, .listening)

        // Utterance dispatches directly to sendVoicePrompt.
        driver.deliverUtterance("Run the unit tests")
        XCTAssertEqual(sentPrompts, ["Run the unit tests"])

        // Streaming assistant reply speaks sentence-by-sentence.
        generating = true
        coordinator.onAssistantTextDelta("Tests started. ")
        XCTAssertEqual(driver.spokenQueue, ["Tests started."])
        XCTAssertTrue(driver.isSpeaking)
        XCTAssertEqual(coordinator.currentPhase, .speaking)

        // Tap-to-barge-in interrupts TTS immediately and starts listening.
        coordinator.handlePrimaryAction()
        XCTAssertFalse(driver.isSpeaking)
        XCTAssertTrue(driver.isListening)

        // Backgrounding releases wake-lock and stops mic; foregrounding restores it.
        coordinator.handleScenePhaseChanged(isForeground: false)
        XCTAssertEqual(driver.idleTimerDisabled, false)
        XCTAssertFalse(driver.isListening)

        generating = false
        coordinator.handleScenePhaseChanged(isForeground: true)
        XCTAssertEqual(driver.idleTimerDisabled, true)
        await Task.yield()
        try? await Task.sleep(nanoseconds: 20_000_000)
        XCTAssertTrue(driver.isListening)

        // Exiting cleans up wake-lock and audio.
        coordinator.exit()
        XCTAssertFalse(coordinator.isActive)
        XCTAssertEqual(driver.idleTimerDisabled, false)
        XCTAssertFalse(driver.isListening)
        _ = connected
    }

    func testCoordinatorVoicePermissionResolutionAndUnrecognizedIsolation() {
        let driver = FakeHandsFreeAudioDriver()
        let coordinator = HandsFreeCockpitCoordinator(audio: driver, relistenDelayNanos: 0)
        var permissions: [PendingPermission] = []
        var sentPrompts: [String] = []
        var resolvedPermOption: String?

        coordinator.attachStoreBridge(
            HandsFreeStoreBridge(
                isConnected: { true },
                hasSession: { true },
                isGenerating: { false },
                pendingPermissions: { permissions },
                pendingElicitations: { [] },
                sendVoicePrompt: { sentPrompts.append($0) },
                cancelActiveTurn: {},
                respondToPermission: { perm, optId, _ in
                    resolvedPermOption = optId
                    permissions.removeAll { $0.id == perm.id }
                },
                respondToElicitation: { _, _, _ in }
            )
        )

        coordinator.enter()
        let perm = PendingPermission(
            requestId: 42,
            requestIdJson: "42",
            sessionId: "s1",
            title: "Run cargo test",
            options: [
                PermissionOption(optionId: "allow-once", name: "Allow once", kind: "allow_once"),
                PermissionOption(optionId: "deny-once", name: "Deny", kind: "reject_once"),
            ],
            questions: []
        )
        permissions = [perm]
        coordinator.onInteractiveStateChanged()
        XCTAssertTrue(driver.spokenQueue.last?.contains("Permission requested: Run cargo test") == true)

        // Tap primary to answer while TTS is speaking, then say something unrecognized.
        coordinator.handlePrimaryAction()
        XCTAssertTrue(driver.isListening)
        driver.deliverUtterance("maybe later")
        XCTAssertTrue(sentPrompts.isEmpty, "Unrecognized permission reply must never dispatch as chat prompt")
        XCTAssertNil(resolvedPermOption)
        XCTAssertTrue(driver.spokenQueue.last?.contains("Didn't catch that") == true)

        // Say "allow once" -> resolves permission cleanly.
        coordinator.handlePrimaryAction()
        driver.deliverUtterance("allow once")
        XCTAssertEqual(resolvedPermOption, "allow-once")
        XCTAssertEqual(driver.spokenQueue.last, "Allowed.")
        XCTAssertTrue(sentPrompts.isEmpty)
    }
}

@MainActor
final class FakeHandsFreeAudioDriver: HandsFreeAudioDriver {
    var isListening = false
    var isCapturePending = false
    var isSpeaking = false
    var audioLevel: Double = 0
    var onSpeechQueueDrained: (() -> Void)?
    var idleTimerDisabled: Bool?
    var spokenQueue: [String] = []
    var startWithPendingCapture = false
    var dropSpeechWhenCannotSpeak = false
    var cancelListeningCount = 0

    private var onFinalUtterance: ((String) -> Void)?
    private var onError: ((String) -> Void)?

    func startHandsFreeListening(
        onFinalUtterance: @escaping (String) -> Void,
        onError: @escaping (String) -> Void
    ) {
        if startWithPendingCapture {
            isCapturePending = true
            isListening = false
        } else {
            isCapturePending = false
            isListening = true
        }
        self.onFinalUtterance = onFinalUtterance
        self.onError = onError
    }

    func finishHandsFreeUtterance() {
        guard isListening || isCapturePending else { return }
        let cb = onFinalUtterance
        isListening = false
        isCapturePending = false
        onFinalUtterance = nil
        onError = nil
        cb?("")
    }

    func cancelListening() {
        cancelListeningCount += 1
        isListening = false
        isCapturePending = false
        onFinalUtterance = nil
        onError = nil
    }

    func enqueueSpeech(_ text: String) {
        if dropSpeechWhenCannotSpeak && (isListening || isCapturePending) {
            return
        }
        isSpeaking = true
        spokenQueue.append(text)
    }

    func stopSpeaking() {
        isSpeaking = false
    }

    func setIdleTimerDisabled(_ disabled: Bool) {
        idleTimerDisabled = disabled
    }

    func deliverUtterance(_ text: String) {
        let cb = onFinalUtterance
        isListening = false
        isCapturePending = false
        onFinalUtterance = nil
        onError = nil
        cb?(text)
    }

    func drainSpeechQueue() {
        isSpeaking = false
        onSpeechQueueDrained?()
    }
}
