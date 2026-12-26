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
}
