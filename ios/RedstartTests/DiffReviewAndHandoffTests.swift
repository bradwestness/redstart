import Foundation
import RedstartCore
import XCTest
@testable import Redstart

final class DiffReviewAndHandoffTests: XCTestCase {
    func testInlineDiffReviewFormatterFormatsAnchoredCommentsAndAppendsToDraft() {
        let comments = [
            InlineDiffComment(
                filePath: "src/main.rs",
                lineNumber: 42,
                side: "new",
                linePreview: "let x = foo().unwrap();",
                comment: "Avoid unwrap on production path"
            ),
            InlineDiffComment(
                filePath: "src/lib.rs",
                lineNumber: nil,
                side: "old",
                linePreview: "",
                comment: "Keep this export public"
            ),
        ]
        let formatted = InlineDiffReviewFormatter.formatCommentsForComposer(
            comments,
            existingDraft: "Quick check:"
        )
        XCTAssertTrue(formatted.hasPrefix("Quick check:\n\nPlease address these inline diff review comments:"))
        XCTAssertTrue(formatted.contains("- `src/main.rs:42`: Avoid unwrap on production path"))
        XCTAssertTrue(formatted.contains("> `let x = foo().unwrap();`"))
        XCTAssertTrue(formatted.contains("- `src/lib.rs`: Keep this export public"))
    }

    func testTranscriptMarkdownExporterRendersCleanConversationSections() {
        let items: [TimelineItem] = [
            TimelineItem.user(id: "1", text: "Check cargo test"),
            TimelineItem(
                id: "2",
                kind: .toolCall(
                    toolCallId: "t-1",
                    title: "run_command",
                    kind: "execute",
                    status: "completed",
                    detail: "cargo test"
                ),
                text: ""
            ),
            TimelineItem.assistant(id: "3", text: "All 42 tests passed."),
        ]
        let md = TranscriptMarkdownExporter.renderMarkdown(
            title: "CI Check",
            hostName: "bazzite",
            agentName: "Antigravity",
            cwd: "/home/brad/source/repos/redstart",
            items: items
        )
        XCTAssertTrue(md.contains("# CI Check"))
        XCTAssertTrue(md.contains("Host: `bazzite`"))
        XCTAssertTrue(md.contains("## User\n\nCheck cargo test"))
        XCTAssertTrue(md.contains("> **Tool:** run_command (completed)"))
        XCTAssertTrue(md.contains("## Assistant\n\nAll 42 tests passed."))
    }

    func testSessionHandoffClientDecodesSuccessAndHandlesActiveTurnConflict() async {
        let okClient = SessionHandoffClient { req in
            let url = req.url ?? URL(string: "https://bazzite.tail.ts.net/api/sessions/s-1/handoff")!
            let resp = HTTPURLResponse(url: url, statusCode: 200, httpVersion: nil, headerFields: nil)!
            let body = Data("""
            {
              "session_id": "s-2",
              "agent_id": "claude",
              "agent_label": "Claude Code",
              "cwd": "/home/brad/repo",
              "title": "Handoff: CI Check",
              "handoff_parent_id": "s-1",
              "seeded": true,
              "seed_prompt": "Continue working..."
            }
            """.utf8)
            return (body, resp)
        }
        let payload = SessionHandoffRequestPayload(
            targetAgentId: "claude",
            sourceAgentId: "agy",
            cwd: "/home/brad/repo",
            note: "Finish tests",
            maxTurns: 12,
            autoSend: true
        )
        let res = await okClient.handoffSession(
            wsUrl: "wss://bazzite.tail.ts.net/acp",
            token: "tok",
            sourceSessionId: "s-1",
            payload: payload
        )
        switch res {
        case .success(let handoff):
            XCTAssertEqual(handoff.sessionId, "s-2")
            XCTAssertEqual(handoff.agentId, "claude")
            XCTAssertTrue(handoff.seeded)
        case .failure(let err):
            XCTFail("Unexpected failure: \(err)")
        }

        let conflictClient = SessionHandoffClient { req in
            let url = req.url ?? URL(string: "https://bazzite.tail.ts.net/api/sessions/s-1/handoff")!
            let resp = HTTPURLResponse(url: url, statusCode: 409, httpVersion: nil, headerFields: nil)!
            return (Data("{\"error\":\"source session has an active turn\"}".utf8), resp)
        }
        let conflictRes = await conflictClient.handoffSession(
            wsUrl: "wss://bazzite.tail.ts.net/acp",
            token: "tok",
            sourceSessionId: "s-1",
            payload: payload
        )
        switch conflictRes {
        case .failure(let err):
            XCTAssertEqual(err, .serverError("source session has an active turn"))
        case .success:
            XCTFail("Expected conflict error")
        }
    }
}
