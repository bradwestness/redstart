import Foundation
import RedstartCore
import UIKit
import XCTest
@testable import Redstart

private final class Milestone4NoopTokenStore: TokenStoring, @unchecked Sendable {
    func token(forHostId hostId: String) -> String? { nil }
    func saveToken(_ token: String?, forHostId hostId: String) {}
    func deleteToken(forHostId hostId: String) {}
}

final class VoiceAttachmentsNotificationsTests: XCTestCase {
    func testVoiceTranscriptMergerFormatsSpacingCleanly() {
        XCTAssertEqual(VoiceTranscriptMerger.merge(prefix: "", spoken: "run tests"), "run tests")
        XCTAssertEqual(VoiceTranscriptMerger.merge(prefix: "Please", spoken: "run tests"), "Please run tests")
        XCTAssertEqual(VoiceTranscriptMerger.merge(prefix: "Please ", spoken: "run tests"), "Please run tests")
        XCTAssertEqual(VoiceTranscriptMerger.merge(prefix: "Line 1\n", spoken: "line 2"), "Line 1\nline 2")
        XCTAssertEqual(VoiceTranscriptMerger.merge(prefix: "Keep me", spoken: "   "), "Keep me")
    }

    func testAttachmentEncoderEncodesImagesAndTextResourcesWithLimits() {
        // Create a real in-memory 200x100 PNG image to verify downscaling/JPEG encoding.
        let renderer = UIGraphicsImageRenderer(size: CGSize(width: 200, height: 100))
        let pngData = renderer.pngData { ctx in
            UIColor.systemOrange.setFill()
            ctx.fill(CGRect(x: 0, y: 0, width: 200, height: 100))
        }

        switch AttachmentEncoder.encodeImageData(pngData, displayName: "screenshot.png") {
        case .success(let att):
            XCTAssertTrue(att.isImage)
            XCTAssertEqual(att.displayName, "screenshot.png")
            let split = AttachmentEncoder.splitForPrompt([att])
            XCTAssertEqual(split.images.count, 1)
            XCTAssertEqual(split.images.first?.mimeType, "image/jpeg")
            XCTAssertFalse(split.images.first?.dataBase64.isEmpty ?? true)
        case .failure(let err):
            XCTFail("Expected valid image attachment, got \(err)")
        }

        if case .success = AttachmentEncoder.encodeImageData(Data([0x00, 0x01, 0x02])) {
            XCTFail("Expected invalid image bytes to fail")
        }

        let swiftSource = Data("struct Hello {}\n".utf8)
        switch AttachmentEncoder.encodeTextResource(data: swiftSource, fileName: "Hello.swift") {
        case .success(let att):
            XCTAssertFalse(att.isImage)
            let split = AttachmentEncoder.splitForPrompt([att])
            XCTAssertEqual(split.resources.count, 1)
            XCTAssertEqual(split.resources.first?.mimeType, "text/x-swift")
            XCTAssertEqual(split.resources.first?.text, "struct Hello {}\n")
        case .failure(let err):
            XCTFail("Expected valid text resource, got \(err)")
        }

        // Oversized text file rejected cleanly.
        let oversized = Data(repeating: 0x41, count: AttachmentEncoder.maxTextFileBytes + 1)
        if case .failure(.fileTooLarge) = AttachmentEncoder.encodeTextResource(data: oversized, fileName: "big.txt") {
            // Expected
        } else {
            XCTFail("Expected oversized text file to fail with .fileTooLarge")
        }

        // Invalid UTF-8 rejected cleanly.
        let badUtf8 = Data([0xFF, 0xFE, 0xFD])
        if case .failure(.nonUtf8File) = AttachmentEncoder.encodeTextResource(data: badUtf8, fileName: "bin.dat") {
            // Expected
        } else {
            XCTFail("Expected non-UTF-8 data to fail with .nonUtf8File")
        }
    }

    func testPhoneBridgeParserValidatesUrlsAndSessionCorrelation() {
        let validUrlJson = #"{"action":"open_url_on_phone","url":"https://redstart.westness.cc","label":"Docs","sessionId":"s-1"}"#
        XCTAssertEqual(
            PhoneBridgeParser.parse(rawParamsJson: validUrlJson),
            .openUrl(url: "https://redstart.westness.cc", label: "Docs", sessionId: "s-1")
        )

        let evilJsJson = #"{"action":"open_url_on_phone","url":"javascript:alert(1)","sessionId":"s-1"}"#
        XCTAssertEqual(PhoneBridgeParser.parse(rawParamsJson: evilJsJson), .ignored)

        let deepLinkJson = #"{"action":"open_url_on_phone","url":"redstart://connect?url=ws://evil","sessionId":"s-1"}"#
        XCTAssertEqual(PhoneBridgeParser.parse(rawParamsJson: deepLinkJson), .ignored)

        let copyJson = #"{"action":"copy_to_phone_clipboard","text":"cargo test","label":"Test Cmd","session_id":"s-2"}"#
        XCTAssertEqual(
            PhoneBridgeParser.parse(rawParamsJson: copyJson),
            .copyClipboard(text: "cargo test", label: "Test Cmd", sensitive: false, sessionId: "s-2")
        )

        let sensitiveCopyJson = #"{"action":"copy_clipboard","text":"sk-secret-123","label":"API Key","sensitive":true,"sessionId":"s-2"}"#
        XCTAssertEqual(
            PhoneBridgeParser.parse(rawParamsJson: sensitiveCopyJson),
            .copyClipboard(text: "sk-secret-123", label: "API Key", sensitive: true, sessionId: "s-2")
        )

        let receiveFileJson = #"{"action":"receive_file","cwd":"/srv/repo","path":"reports/out.md","filename":"out.md","label":"Build Report","sessionId":"s-3"}"#
        XCTAssertEqual(
            PhoneBridgeParser.parse(rawParamsJson: receiveFileJson),
            .sharedFile(path: "reports/out.md", title: "Build Report", cwd: "/srv/repo", sessionId: "s-3")
        )

        let receiveFileFallbackTitleJson = #"{"action":"receive_file","cwd":"/srv/repo","path":"reports/out.md","filename":"out.md","sessionId":"s-3"}"#
        XCTAssertEqual(
            PhoneBridgeParser.parse(rawParamsJson: receiveFileFallbackTitleJson),
            .sharedFile(path: "reports/out.md", title: "out.md", cwd: "/srv/repo", sessionId: "s-3")
        )

        XCTAssertTrue(PhoneBridgeParser.matchesActiveSession(actionSessionId: nil, activeSessionId: "s-1"))
        XCTAssertTrue(PhoneBridgeParser.matchesActiveSession(actionSessionId: "s-1", activeSessionId: "s-1"))
        XCTAssertFalse(PhoneBridgeParser.matchesActiveSession(actionSessionId: "s-other", activeSessionId: "s-1"))
        XCTAssertFalse(PhoneBridgeParser.matchesActiveSession(actionSessionId: "s-1", activeSessionId: nil))
    }

    func testAttachmentEncoderBoundedFileLoadingAndRawImageCap() throws {
        let tmpDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("redstart-att-test-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tmpDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tmpDir) }

        let validFile = tmpDir.appendingPathComponent("notes.md")
        try Data("# Hello\n".utf8).write(to: validFile)
        switch AttachmentEncoder.loadBoundedAttachment(from: validFile) {
        case .success(let att):
            XCTAssertEqual(att.displayName, "notes.md")
            XCTAssertEqual(att.byteCount, 8)
        case .failure(let err):
            XCTFail("Expected valid file attachment, got \(err)")
        }

        let oversizedFile = tmpDir.appendingPathComponent("huge.log")
        try Data(repeating: 0x61, count: AttachmentEncoder.maxTextFileBytes + 64).write(to: oversizedFile)
        if case .failure(.fileTooLarge(let label)) = AttachmentEncoder.loadBoundedAttachment(from: oversizedFile) {
            XCTAssertEqual(label, "256 KB")
        } else {
            XCTFail("Expected oversized file to fail before full decode")
        }

        if case .failure(.unreadableFile) = AttachmentEncoder.loadBoundedAttachment(from: tmpDir) {
            // Directories must be rejected cleanly.
        } else {
            XCTFail("Expected directory URL to fail with .unreadableFile")
        }

        let hugeRawImage = Data(repeating: 0x00, count: AttachmentEncoder.maxRawImageImportBytes + 1)
        if case .failure(.fileTooLarge(let label)) = AttachmentEncoder.encodeBoundedImageData(hugeRawImage) {
            XCTAssertEqual(label, "25 MB")
        } else {
            XCTFail("Expected raw image exceeding 25 MB to fail cleanly")
        }
    }

    func testVoiceDictationFormatAndSpeakStateGuards() {
        XCTAssertTrue(VoiceDictationController.isValidInputFormat(sampleRate: 48_000, channelCount: 1))
        XCTAssertFalse(VoiceDictationController.isValidInputFormat(sampleRate: 0, channelCount: 1))
        XCTAssertFalse(VoiceDictationController.isValidInputFormat(sampleRate: -1, channelCount: 1))
        XCTAssertFalse(VoiceDictationController.isValidInputFormat(sampleRate: .nan, channelCount: 1))
        XCTAssertFalse(VoiceDictationController.isValidInputFormat(sampleRate: 48_000, channelCount: 0))

        XCTAssertTrue(VoiceDictationController.canSpeak(in: .idle))
        XCTAssertTrue(VoiceDictationController.canSpeak(in: .error("transient")))
        XCTAssertFalse(VoiceDictationController.canSpeak(in: .requestingPermission))
        XCTAssertFalse(VoiceDictationController.canSpeak(in: .listening(transcript: "hi", lockedHandsFree: false)))
    }

    func testNotificationRouteRoundTrips() {
        let routes: [NotificationRoute] = [
            .openSession(sessionId: "sess-42", agentId: "agy", hostId: "host-a"),
            .openSession(sessionId: "sess-99", agentId: nil, hostId: nil),
            .openAttentionInbox,
            .openVirtualBrowser,
            .openPrivateShell,
        ]
        for route in routes {
            XCTAssertEqual(NotificationRoute.parse(userInfo: route.userInfo), route)
        }
        XCTAssertNil(NotificationRoute.parse(userInfo: ["redstart_route": "unknown"]))
        XCTAssertNil(NotificationRoute.parse(userInfo: ["redstart_route": "session"]))
    }

    @MainActor
    func testLocalNotificationManagerBuffersColdLaunchRouteUntilInstalled() {
        let suiteName = "cc.westness.redstart.tests.notif.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let manager = LocalNotificationManager(defaults: defaults)
        let coldRoute = NotificationRoute.openSession(sessionId: "cold-1", agentId: "agy", hostId: "host-1")
        manager.receiveRoute(coldRoute)

        var delivered: [NotificationRoute] = []
        manager.install { route in
            delivered.append(route)
        }
        XCTAssertEqual(delivered, [coldRoute])

        // Subsequent routes deliver immediately without replaying the cold route.
        manager.receiveRoute(.openPrivateShell)
        XCTAssertEqual(delivered, [coldRoute, .openPrivateShell])
    }

    @MainActor
    func testStoreRawNotificationRoutingRespectsSessionCorrelationEpochAndCommandSanitization() {
        let suiteName = "cc.westness.redstart.tests.m4.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let store = RedstartAppStore(
            profileStore: HostProfileStore(defaults: defaults, tokenStore: Milestone4NoopTokenStore())
        )
        store.connectionEpoch = 7
        store.activeSessionId = "s-active"

        // Stale epoch is ignored completely.
        let takeoverJson = """
        {"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"virtual_display_takeover","displayId":"vd-1","title":"Login needed","body":"Please sign in"}}
        """
        store.handleRawNotification(takeoverJson, epoch: 6)
        XCTAssertNil(store.phoneActionBanner)

        // Matching epoch surfaces takeover banner.
        store.handleRawNotification(takeoverJson, epoch: 7)
        XCTAssertEqual(store.phoneActionBanner?.kind, .openVirtualBrowser)

        // Unsafe multiline / ESC / bidi suggested terminal commands are rejected from raw JSON.
        store.phoneActionBanner = nil
        let unsafeCmdJson = """
        {"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"suggest_terminal_command","command":"echo hi\\nrm -rf /","sessionId":"s-active"}}
        """
        XCTAssertEqual(
            PhoneBridgeParser.extractRawSuggestedCommand(fromRawNotificationJson: unsafeCmdJson),
            "echo hi\nrm -rf /"
        )
        store.handleRawNotification(unsafeCmdJson, epoch: 7)
        XCTAssertNil(store.phoneActionBanner)

        let escCmdJson = """
        {"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"suggest_terminal_command","command":"echo \\u001b[31mhi","sessionId":"s-active"}}
        """
        store.handleRawNotification(escCmdJson, epoch: 7)
        XCTAssertNil(store.phoneActionBanner)

        // Safe suggested terminal command for another session is ignored.
        let otherSessionCmdJson = """
        {"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"suggest_terminal_command","command":"cargo test","sessionId":"s-other"}}
        """
        store.handleRawNotification(otherSessionCmdJson, epoch: 7)
        XCTAssertNil(store.phoneActionBanner)

        // Safe suggested terminal command for active session surfaces banner.
        let validCmdJson = """
        {"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"suggest_terminal_command","command":"cargo test","reason":"Verify build","sessionId":"s-active"}}
        """
        store.handleRawNotification(validCmdJson, epoch: 7)
        XCTAssertEqual(store.phoneActionBanner?.kind, .openPrivateShell(suggestedCommand: "cargo test"))
        XCTAssertEqual(store.phoneActionBanner?.subtitle, "Verify build — cargo test")

        // Sensitive copy_clipboard masks secret in banner subtitle and preserves sensitive flag.
        let sensitiveClipboardJson = """
        {"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"copy_clipboard","text":"super-secret-token","label":"Token","sensitive":true,"sessionId":"s-active"}}
        """
        store.handleRawNotification(sensitiveClipboardJson, epoch: 7)
        XCTAssertEqual(store.phoneActionBanner?.subtitle, "•••••••••••• (sensitive)")
        XCTAssertEqual(store.phoneActionBanner?.kind, .copyText("super-secret-token", sensitive: true))

        // Server send_file_to_phone ("receive_file") surfaces banner and propagates payload cwd.
        let receiveFileJson = """
        {"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"receive_file","cwd":"/work/subrepo","path":"docs/spec.md","filename":"spec.md","label":"Spec Doc","sessionId":"s-active"}}
        """
        store.handleRawNotification(receiveFileJson, epoch: 7)
        XCTAssertEqual(store.phoneActionBanner?.title, "Spec Doc")
        XCTAssertEqual(
            store.phoneActionBanner?.kind,
            .previewWorkspaceFile(path: "docs/spec.md", cwd: "/work/subrepo")
        )
        if let banner = store.phoneActionBanner {
            store.executePhoneActionBanner(banner)
        }
        XCTAssertEqual(
            store.pendingWorkspacePreview,
            PendingWorkspacePreview(target: .file(path: "docs/spec.md"), cwd: "/work/subrepo")
        )

        // CoreRawNotification.turnFinished clears isGenerating and finishes streaming for active session only.
        store.isGenerating = true
        store.timeline = [
            .assistant(text: "Working on it", isStreaming: true)
        ]
        let otherTurnDoneJson = """
        {"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"turn_finished","sessionId":"s-other","stopReason":"end_turn"}}
        """
        store.handleRawNotification(otherTurnDoneJson, epoch: 7)
        XCTAssertTrue(store.isGenerating)
        XCTAssertTrue(store.timeline.first?.isStreaming ?? false)

        let activeTurnDoneJson = """
        {"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"turn_finished","sessionId":"s-active","stopReason":"end_turn"}}
        """
        store.handleRawNotification(activeTurnDoneJson, epoch: 7)
        XCTAssertFalse(store.isGenerating)
        XCTAssertFalse(store.timeline.first?.isStreaming ?? true)

        // Attachment cap is enforced cleanly.
        for i in 0..<AttachmentEncoder.maxAttachmentsPerPrompt {
            let att = PendingComposerAttachment(
                displayName: "f\(i).txt",
                byteCount: 4,
                kind: .resource(PromptResourceAttachment(uri: "attachment://f\(i).txt", name: "f\(i).txt", mimeType: "text/plain", text: "test"))
            )
            XCTAssertNil(store.addComposerAttachment(att))
        }
        let overflow = PendingComposerAttachment(
            displayName: "overflow.txt",
            byteCount: 4,
            kind: .resource(PromptResourceAttachment(uri: "attachment://overflow.txt", name: "overflow.txt", mimeType: "text/plain", text: "test"))
        )
        XCTAssertNotNil(store.addComposerAttachment(overflow))
        XCTAssertEqual(store.pendingAttachments.count, AttachmentEncoder.maxAttachmentsPerPrompt)
    }

    @MainActor
    func testNotificationRoutingHandlesSheetCollisionsAndMultiHostTargets() {
        let suiteName = "cc.westness.redstart.tests.route.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let profileStore = HostProfileStore(defaults: defaults, tokenStore: Milestone4NoopTokenStore())
        let store = RedstartAppStore(profileStore: profileStore)
        _ = store.saveHost(
            name: "Host A",
            rawUrl: "wss://host-a.example.ts.net/acp",
            token: "",
            keepExistingTokenIfEmpty: false,
            defaultCwd: "/srv/a",
            connectImmediately: false
        )
        _ = store.saveHost(
            name: "Host B",
            rawUrl: "wss://host-b.example.ts.net/acp",
            token: "",
            keepExistingTokenIfEmpty: false,
            defaultCwd: "/srv/b",
            connectImmediately: false
        )
        let hostA = store.savedHosts.first { $0.name == "Host A" }!
        let hostB = store.savedHosts.first { $0.name == "Host B" }!
        store.activeHostId = hostB.id

        // Blocking sheet defers utility sheet until dismissal finishes.
        store.showHostSetupSheet = true
        store.handleNotificationRoute(.openPrivateShell)
        XCTAssertFalse(store.showHostSetupSheet)
        XCTAssertNil(store.activeUtilitySheet)
        store.promoteQueuedPairingIfReady()
        XCTAssertEqual(store.activeUtilitySheet, .privateShell)

        // Session notification for Host A switches away from Host B, clears open sheets, and connects.
        store.showNewSessionSheet = true
        store.handleNotificationRoute(.openSession(sessionId: "sess-from-a", agentId: "agy", hostId: hostA.id))
        XCTAssertFalse(store.showNewSessionSheet)
        XCTAssertNil(store.activeUtilitySheet)
        XCTAssertEqual(store.activeHostId, hostA.id)
        XCTAssertEqual(store.activeSessionId, "sess-from-a")
        XCTAssertNotNil(store.client)

        // Subsequent bootstrapIfNeeded() must not clobber the tapped cold-launch session.
        let epochAfterRoute = store.connectionEpoch
        store.bootstrapIfNeeded()
        XCTAssertEqual(store.connectionEpoch, epochAfterRoute)
        XCTAssertEqual(store.activeSessionId, "sess-from-a")

        // When client != nil but not yet connected (connecting or error), tapping a notification
        // for a session on the active host must reconnect directly with preferredSessionId.
        store.connectionState = .connecting
        store.handleNotificationRoute(.openSession(sessionId: "sess-connecting", agentId: "agy", hostId: hostA.id))
        XCTAssertGreaterThan(store.connectionEpoch, epochAfterRoute)
        XCTAssertEqual(store.activeSessionId, "sess-connecting")

        let epochBeforeErrorTap = store.connectionEpoch
        store.connectionState = .error(message: "Socket dropped")
        store.handleNotificationRoute(.openSession(sessionId: "sess-after-drop", agentId: "agy", hostId: hostA.id))
        XCTAssertGreaterThan(store.connectionEpoch, epochBeforeErrorTap)
        XCTAssertEqual(store.activeSessionId, "sess-after-drop")
        store.disconnect(manual: true)
    }

    @MainActor
    func testQueuedDispatchedUpdatesLiveTimelineAndSilentRefreshRespectsMutationGen() {
        let suiteName = "cc.westness.redstart.tests.queue.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let store = RedstartAppStore(
            profileStore: HostProfileStore(defaults: defaults, tokenStore: Milestone4NoopTokenStore())
        )
        let hostId = "host-test"
        store.activeHostId = hostId
        store.connectionEpoch = 3
        store.activeSessionId = "s-live"
        store.planSteps = [PlanStep(content: "Old step", status: "in_progress")]
        store.timeline = [.assistant(text: "Turn 1 reply", isStreaming: true)]

        // Other-session queued_dispatched is ignored.
        let otherQueuedJson = """
        {"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"queued_dispatched","sessionId":"s-other","text":"Ignore me"}}
        """
        store.handleRawNotification(otherQueuedJson, epoch: 3)
        XCTAssertEqual(store.timeline.count, 1)

        // Active-session queued_dispatched finishes prior stream, appends user bubble, clears plan, sets generating.
        let queuedJson = """
        {"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"queued_dispatched","sessionId":"s-live","text":"Run cargo test"}}
        """
        store.handleRawNotification(queuedJson, epoch: 3)
        XCTAssertTrue(store.isGenerating)
        XCTAssertTrue(store.planSteps.isEmpty)
        XCTAssertFalse(store.timeline[0].isStreaming)
        XCTAssertEqual(store.timeline.count, 2)
        XCTAssertEqual(store.timeline.last?.kind, .userMessage)
        XCTAssertEqual(store.timeline.last?.text, "Run cargo test")

        // Duplicate identical trailing queued_dispatched is deduped, while attachment-only fallback appends summary.
        store.handleRawNotification(queuedJson, epoch: 3)
        XCTAssertEqual(store.timeline.count, 2)
        let attachOnlyJson = """
        {"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"queued_dispatched","sessionId":"s-live","text":"","attachments":[{"kind":"image"},{"kind":"file"}]}}
        """
        store.handleRawNotification(attachOnlyJson, epoch: 3)
        XCTAssertEqual(store.timeline.count, 3)
        XCTAssertEqual(store.timeline.last?.text, "[Attached 2 items]")

        // In-flight silent refresh started before a concurrent streaming turn must not clobber the newer turn.
        let staleMutationGen = store.timelineMutationGen
        let selectGen = store.sessionSelectGen
        store.handleEvent(.textDelta(sessionId: "s-live", text: "Turn 2 streaming..."), epoch: 3)
        XCTAssertNotEqual(store.timelineMutationGen, staleMutationGen)

        let staleSnap = CoreSessionSnapshot(
            sessionId: "s-live",
            cwd: "/srv/repo",
            loadedFromAgent: true,
            shortCircuited: false,
            replaySeq: 1,
            items: [CoreSnapshotItem(kind: "assistant", id: "old-1", body: "Turn 1 reply", thought: "", toolCallId: nil, title: nil, toolKind: nil, status: nil, detail: nil, rawJson: nil, attachmentsJson: nil)],
            pendingPermissionsJson: [],
            pendingElicitationsJson: [],
            plan: [],
            configOptions: [],
            availableCommands: [],
            activeTurn: nil,
            usage: nil,
            catalogRev: 1
        )
        let appliedStale = store.applySilentSessionSnapshotIfCurrent(
            sessionId: "s-live",
            hostId: hostId,
            epoch: 3,
            selectGen: selectGen,
            mutationGen: staleMutationGen,
            snapshot: staleSnap
        )
        XCTAssertFalse(appliedStale)
        XCTAssertTrue(store.isGenerating)
        XCTAssertEqual(store.timeline.last?.text, "Turn 2 streaming...")

        // Snapshot with current mutationGen applies cleanly.
        let appliedFresh = store.applySilentSessionSnapshotIfCurrent(
            sessionId: "s-live",
            hostId: hostId,
            epoch: 3,
            selectGen: selectGen,
            mutationGen: store.timelineMutationGen,
            snapshot: staleSnap
        )
        XCTAssertTrue(appliedFresh)
        XCTAssertFalse(store.isGenerating)
        XCTAssertEqual(store.timeline.count, 1)
    }
}
