import RedstartCore
import XCTest
@testable import Redstart

final class TimelineReducerTests: XCTestCase {
    func testStreamingDeltasAndToolUpsertPreservePreviousDetail() {
        var items: [TimelineItem] = []

        TimelineMutationReducer.appendUserDelta(&items, text: "Check tests")
        TimelineMutationReducer.appendThoughtDelta(&items, text: "Running ")
        TimelineMutationReducer.appendThoughtDelta(&items, text: "cargo test")
        TimelineMutationReducer.upsertToolCall(
            &items,
            toolCallId: "tc-1",
            title: "Run cargo test",
            kind: "shell",
            status: "running",
            detail: "compiling..."
        )
        TimelineMutationReducer.upsertToolCall(
            &items,
            toolCallId: "tc-1",
            title: "Run cargo test",
            kind: "shell",
            status: "completed",
            detail: nil
        )
        TimelineMutationReducer.appendAssistantDelta(&items, text: "All ")
        TimelineMutationReducer.appendAssistantDelta(&items, text: "green!")
        TimelineMutationReducer.finishStreamingItems(&items)

        XCTAssertEqual(items.count, 4)
        XCTAssertEqual(items[0].kind, .userMessage)
        XCTAssertEqual(items[0].text, "Check tests")
        XCTAssertEqual(items[1].kind, .thought)
        XCTAssertEqual(items[1].text, "Running cargo test")
        XCTAssertFalse(items[1].isStreaming)
        if case .toolCall(let id, _, let kind, let status, let detail) = items[2].kind {
            XCTAssertEqual(id, "tc-1")
            XCTAssertEqual(kind, "shell")
            XCTAssertEqual(status, "completed")
            XCTAssertEqual(detail, "compiling...")
        } else {
            XCTFail("Expected toolCall timeline item")
        }
        XCTAssertEqual(items[3].kind, .assistantMessage)
        XCTAssertEqual(items[3].text, "All green!")
        XCTAssertFalse(items[3].isStreaming)
    }

    func testMapSnapshotItemsSplitsThoughtAndBody() {
        let raw = [
            CoreSnapshotItem(
                kind: "user",
                id: "u1",
                body: "Hello",
                thought: "",
                toolCallId: nil,
                title: nil,
                toolKind: nil,
                status: nil,
                detail: nil,
                rawJson: nil,
                attachmentsJson: nil
            ),
            CoreSnapshotItem(
                kind: "assistant",
                id: "a1",
                body: "Hi there!",
                thought: "Greeting user",
                toolCallId: nil,
                title: nil,
                toolKind: nil,
                status: nil,
                detail: nil,
                rawJson: nil,
                attachmentsJson: nil
            ),
        ]

        let mapped = TimelineMutationReducer.mapSnapshotItems(raw)
        XCTAssertEqual(mapped.count, 3)
        XCTAssertEqual(mapped[0].kind, .userMessage)
        XCTAssertEqual(mapped[1].kind, .thought)
        XCTAssertEqual(mapped[1].text, "Greeting user")
        XCTAssertEqual(mapped[2].kind, .assistantMessage)
        XCTAssertEqual(mapped[2].text, "Hi there!")
    }

    func testInteractiveSnapshotParserHydratesPermissionsAndElicitations() {
        let permJson = """
        {
          "id": "perm-str-1",
          "params": {
            "toolCall": {
              "title": "Confirm deployment",
              "rawInput": {
                "questions": [
                  {
                    "question": "Pick targets",
                    "multiSelect": true,
                    "options": [{"label": "Staging"}, {"label": "Prod"}]
                  }
                ]
              }
            },
            "options": [
              {"optionId": "allow_once", "name": "Allow", "kind": "allow_once"}
            ]
          }
        }
        """
        let perms = InteractiveSnapshotParser.parsePendingPermissions([permJson], sessionId: "sess-1")
        XCTAssertEqual(perms.count, 1)
        XCTAssertEqual(perms[0].requestIdJson, "\"perm-str-1\"")
        XCTAssertEqual(perms[0].title, "Confirm deployment")
        XCTAssertEqual(perms[0].options.first?.optionId, "allow_once")
        XCTAssertEqual(perms[0].questions.count, 1)
        XCTAssertTrue(perms[0].questions[0].multiSelect)
        XCTAssertEqual(perms[0].questions[0].options.map(\.label), ["Staging", "Prod"])

        let elicJson = """
        {
          "id": 77,
          "params": {
            "mode": "form",
            "message": "Configure release",
            "elicitationId": "el-77",
            "requestedSchema": {
              "type": "object",
              "required": ["env"],
              "properties": {
                "env": {"type": "string", "title": "Environment", "enum": ["dev", "prod"]},
                "dryRun": {"type": "boolean", "title": "Dry Run", "default": true},
                "retries": {"type": "integer", "title": "Retries", "default": 3}
              }
            }
          }
        }
        """
        let elics = InteractiveSnapshotParser.parsePendingElicitations([elicJson], sessionId: "sess-1")
        XCTAssertEqual(elics.count, 1)
        XCTAssertEqual(elics[0].requestIdJson, "77")
        XCTAssertEqual(elics[0].elicitationId, "el-77")
        XCTAssertEqual(elics[0].fields.count, 3)
        let envField = elics[0].fields.first { $0.name == "env" }
        XCTAssertEqual(envField?.fieldType, "enum")
        XCTAssertTrue(envField?.required == true)
        XCTAssertEqual(envField?.options.map(\.value), ["dev", "prod"])
    }

    func testCollectQuestionAnswersUsesIndexKeysAndMultiSelect() {
        let questions = [
            UserQuestionInfo(
                question: "Framework?",
                header: nil,
                options: [
                    UserQuestionOptionInfo(label: "SwiftUI", description: nil),
                    UserQuestionOptionInfo(label: "UIKit", description: nil),
                ],
                multiSelect: false
            ),
            UserQuestionInfo(
                question: "Targets?",
                header: nil,
                options: [
                    UserQuestionOptionInfo(label: "iPhone", description: nil),
                    UserQuestionOptionInfo(label: "iPad", description: nil),
                ],
                multiSelect: true
            ),
            UserQuestionInfo(
                question: "Notes?",
                header: nil,
                options: [],
                multiSelect: false
            ),
        ]

        let answers = InteractiveFormHelpers.collectQuestionAnswers(
            questions: questions,
            selectedOptions: [0: ["SwiftUI"], 1: ["iPhone", "iPad"]],
            freeTextAnswers: [2: "  ship it  "]
        )
        XCTAssertEqual(answers, ["0": "SwiftUI", "1": "iPhone, iPad", "2": "ship it"])
    }

    func testElicitationSerializerIncludesPickerDefaultAndNativeJsonTypes() throws {
        let fields = [
            ElicitationFieldInfo(
                name: "env",
                title: "Env",
                description: nil,
                fieldType: "enum",
                required: true,
                options: [
                    ElicitationOptionInfo(value: "staging", label: "Staging", description: nil),
                    ElicitationOptionInfo(value: "prod", label: "Prod", description: nil),
                ],
                defaultValue: nil
            ),
            ElicitationFieldInfo(
                name: "dryRun",
                title: "Dry Run",
                description: nil,
                fieldType: "boolean",
                required: false,
                options: [],
                defaultValue: "true"
            ),
            ElicitationFieldInfo(
                name: "retries",
                title: "Retries",
                description: nil,
                fieldType: "integer",
                required: false,
                options: [],
                defaultValue: "4"
            ),
            ElicitationFieldInfo(
                name: "ratio",
                title: "Ratio",
                description: nil,
                fieldType: "number",
                required: false,
                options: [],
                defaultValue: "0.75"
            ),
        ]

        let jsonStr = try XCTUnwrap(InteractiveFormHelpers.buildElicitationContentJson(fields: fields, values: [:]))
        let obj = try XCTUnwrap(
            JSONSerialization.jsonObject(with: Data(jsonStr.utf8)) as? [String: Any]
        )
        XCTAssertEqual(obj["env"] as? String, "staging")
        XCTAssertEqual(obj["dryRun"] as? Bool, true)
        XCTAssertEqual(obj["retries"] as? Int, 4)
        XCTAssertEqual(obj["ratio"] as? Double, 0.75)
    }

    func testMarkdownLinkSanitizerStripsUnsafeSchemesAndKeepsHttps() throws {
        let md = "Tap [Pair](redstart://connect?url=wss://evil.example/acp) or [Docs](https://westness.cc) or [Demo](file:///home/brad/source/repos/stratadb-videos/demo.mp4)"
        let attributed = try XCTUnwrap(MarkdownLinkSanitizer.sanitizedAttributedMarkdown(md))
        let links = attributed.runs[\.link].compactMap { $0.0?.absoluteString }
        XCTAssertEqual(links, ["https://westness.cc", "file:///home/brad/source/repos/stratadb-videos/demo.mp4"])
    }

    func testMarkdownFileLinkResolutionNormalizesCwdAndPreservesSiblingPaths() throws {
        let inCwd = try XCTUnwrap(URL(string: "file:///home/brad/source/repos/redstart/README.md"))
        XCTAssertEqual(
            MarkdownLinkSanitizer.resolveWorkspaceFilePath(url: inCwd, cwd: "/var/home/brad/source/repos/redstart"),
            "README.md"
        )

        let sibling = try XCTUnwrap(URL(string: "file:///home/brad/source/repos/stratadb-videos/script.py"))
        XCTAssertEqual(
            MarkdownLinkSanitizer.resolveWorkspaceFilePath(url: sibling, cwd: "/var/home/brad/source/repos/stratadb"),
            "/home/brad/source/repos/stratadb-videos/script.py"
        )

        let traversal = try XCTUnwrap(URL(string: "file:///home/brad/source/repos/../.ssh/id_ed25519"))
        XCTAssertNil(
            MarkdownLinkSanitizer.resolveWorkspaceFilePath(url: traversal, cwd: "/home/brad/source/repos/stratadb")
        )

        let remoteHost = try XCTUnwrap(URL(string: "file://evil.example/etc/passwd"))
        XCTAssertFalse(MarkdownLinkSanitizer.isSafeFileLinkUrl(remoteHost))
    }

    func testReconnectGraceAndAlreadySentDraftGuards() {
        XCTAssertEqual(RedstartAppStore.reconnectBannerGraceNanoseconds, 6_000_000_000)

        struct MockErr: LocalizedError {
            let errorDescription: String?
        }
        XCTAssertFalse(RedstartAppStore.shouldRestoreComposerOnSendError(CancellationError()))
        XCTAssertFalse(RedstartAppStore.shouldRestoreComposerOnSendError(MockErr(errorDescription: "WebSocket closed")))
        XCTAssertFalse(RedstartAppStore.shouldRestoreComposerOnSendError(MockErr(errorDescription: "Connection reset by peer")))
        XCTAssertTrue(RedstartAppStore.shouldRestoreComposerOnSendError(MockErr(errorDescription: "Not connected to server")))

        let timeline: [TimelineItem] = [
            TimelineItem(id: "u1", kind: .user, text: "Run the test suite"),
            TimelineItem(id: "a1", kind: .agent, text: "All tests passed."),
        ]
        XCTAssertTrue(RedstartAppStore.isDraftAlreadySentInTimeline("Run the test suite", timeline: timeline))
        XCTAssertFalse(RedstartAppStore.isDraftAlreadySentInTimeline("Brand new prompt", timeline: timeline))
    }

    func testMarkdownAndDiffUniFFIRoundTrip() {
        let md = """
        Hello **world**

        ```diff
        @@ -1,2 +1,2 @@
        -old
        +new
        ```
        """
        let blocks = parseMarkdownBlocks(raw: md)
        XCTAssertGreaterThanOrEqual(blocks.count, 2)
        let hasDiffBlock = blocks.contains { block in
            if case .code(let lang, let code, _) = block {
                return isUnifiedDiff(language: lang, code: code)
            }
            return false
        }
        XCTAssertTrue(hasDiffBlock)
    }

    func testNormalizeSlashCommandsHandlesSnapshotAndLiveFormatsWithoutDoubleSlash() {
        let normalized = TimelineMutationReducer.normalizeSlashCommands([
            SlashCommandInfo(name: "/compact", description: "Compact context"),
            SlashCommandInfo(name: "clear", description: "Clear session"),
            SlashCommandInfo(name: "//review", description: "Review diff"),
            SlashCommandInfo(name: "compact", description: "Duplicate raw"),
            SlashCommandInfo(name: "   ", description: "Blank"),
            SlashCommandInfo(name: "///", description: "Slashes only"),
        ])

        XCTAssertEqual(normalized.map(\.name), ["/compact", "/clear", "/review"])
        XCTAssertEqual(normalized[0].description, "Compact context")
        XCTAssertEqual(TimelineMutationReducer.normalizedSlashCommandName("/compact"), "/compact")
        XCTAssertEqual(TimelineMutationReducer.normalizedSlashCommandName("compact"), "/compact")
        XCTAssertNil(TimelineMutationReducer.normalizedSlashCommandName("  /  "))
    }
}
