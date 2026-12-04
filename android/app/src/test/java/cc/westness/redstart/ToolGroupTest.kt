package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ToolGroupTest {

    @Test
    fun groupsConsecutiveCompletedToolsAndThoughtsWithCounts() {
        val items = listOf(
            TimelineItem.Chat(id = "u1", sender = "You", body = "Check code"),
            TimelineItem.Tool(id = "t1", toolCallId = "c1", title = "File redstart/src/a.rs", kind = "read", status = "completed"),
            TimelineItem.Tool(id = "t2", toolCallId = "c2", title = "File redstart/src/b.rs", kind = "read", status = "completed"),
            TimelineItem.Chat(id = "a1", sender = "Agent", body = "", thought = "Checking grep next"),
            TimelineItem.Tool(id = "t3", toolCallId = "c3", title = "grep -rn foo src/", kind = "execute", status = "completed"),
            TimelineItem.Tool(id = "t4", toolCallId = "c4", title = "Edit redstart/src/b.rs", kind = "edit", status = "completed"),
            TimelineItem.Tool(id = "t5", toolCallId = "c5", title = "cargo test", kind = "execute", status = "in_progress"),
        )

        val grouped = groupTimelineItems(items, isGenerating = true, lastUserIdx = 0)
        assertEquals(3, grouped.size)
        assertTrue(grouped[0] is TimelineDisplayEntry.Single)
        val group = grouped[1] as TimelineDisplayEntry.ActivityGroup
        assertEquals(4, group.toolCount)
        assertEquals("Read 2 files · Edited 1 file · Ran 1 command", group.summary)
        val active = grouped[2] as TimelineDisplayEntry.Single
        assertEquals("t5", active.entry.item.id)
    }

    @Test
    fun leavesFailedToolsAndSingleToolsUngrouped() {
        val items = listOf(
            TimelineItem.Tool(id = "t1", toolCallId = "c1", title = "Read a.rs", kind = "read", status = "completed"),
            TimelineItem.Tool(id = "t2", toolCallId = "c2", title = "cargo test", kind = "execute", status = "failed"),
        )
        val grouped = groupTimelineItems(items, isGenerating = false, lastUserIdx = -1)
        assertEquals(2, grouped.size)
        assertTrue(grouped.all { it is TimelineDisplayEntry.Single })
    }

    @Test
    fun formatsLongFilePathsWithBasenameFirst() {
        assertEquals(
            "File RedstartViewModel.kt · …/redstart",
            formatCompactToolTitle("File redstart/android/app/src/main/java/cc/westness/redstart/RedstartViewModel.kt"),
        )
        assertEquals(
            "Edit web.rs · …/src",
            formatCompactToolTitle("Edit crates/redstart-server/src/web.rs"),
        )
        assertEquals("cargo test", formatCompactToolTitle("cargo test"))
    }
}
