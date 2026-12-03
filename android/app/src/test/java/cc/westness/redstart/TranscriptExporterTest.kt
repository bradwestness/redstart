package cc.westness.redstart

import org.junit.Assert.assertTrue
import org.junit.Test

class TranscriptExporterTest {
    @Test
    fun formatsConversationWithThoughtsToolsAndRepliesAsMarkdown() {
        val md = formatTranscriptMarkdown(
            title = "Wave 4 Polish",
            hostName = "bazzite",
            cwd = "/home/brad/source/repos/redstart",
            items = listOf(
                TimelineItem.Chat(id = "u1", sender = "You", body = "Ship the transcript exporter", imageCount = 1),
                TimelineItem.Tool(id = "t1", toolCallId = "tc1", title = "cargo test", kind = "execute", status = "completed"),
                TimelineItem.Chat(
                    id = "a1",
                    sender = "Agent",
                    thought = "Checking test coverage first.",
                    body = "All 22 tests pass.",
                ),
            ),
        )

        assertTrue(md.startsWith("# Wave 4 Polish"))
        assertTrue(md.contains("- **Host:** bazzite"))
        assertTrue(md.contains("`/home/brad/source/repos/redstart`"))
        assertTrue(md.contains("## You\n\nShip the transcript exporter"))
        assertTrue(md.contains("_1 image attached_"))
        assertTrue(md.contains("> **Tool (`done`):** `cargo test`"))
        assertTrue(md.contains("<summary>Thought</summary>"))
        assertTrue(md.contains("All 22 tests pass."))
    }
}
