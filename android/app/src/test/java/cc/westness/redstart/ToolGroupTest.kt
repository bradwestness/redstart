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

    @Test
    fun activityGroupKeyStaysStableWhenMoreToolsStreamIn() {
        val initial = listOf(
            TimelineItem.Tool(id = "t1", toolCallId = "c1", title = "Read a.rs", kind = "read", status = "completed"),
            TimelineItem.Tool(id = "t2", toolCallId = "c2", title = "Read b.rs", kind = "read", status = "completed"),
        )
        val expanded = initial + TimelineItem.Tool(
            id = "t3",
            toolCallId = "c3",
            title = "Edit b.rs",
            kind = "edit",
            status = "completed",
        )
        val g1 = groupTimelineItems(initial, isGenerating = true, lastUserIdx = -1).single() as TimelineDisplayEntry.ActivityGroup
        val g2 = groupTimelineItems(expanded, isGenerating = true, lastUserIdx = -1).single() as TimelineDisplayEntry.ActivityGroup
        assertEquals("grp:t1", g1.stableKey)
        assertEquals(g1.stableKey, g2.stableKey)
        assertEquals(3, g2.toolCount)
    }

    @Test
    fun expandedTopLevelToolOrThoughtIsNeverSwallowedIntoCollapsedGroup() {
        val items = listOf(
            TimelineItem.Chat(id = "th1", sender = "Agent", body = "", thought = "Analyzing state"),
            TimelineItem.Tool(id = "t1", toolCallId = "c1", title = "Read a.rs", kind = "read", status = "completed"),
            TimelineItem.Tool(id = "t2", toolCallId = "c2", title = "Read b.rs", kind = "read", status = "completed"),
            TimelineItem.Tool(id = "t3", toolCallId = "c3", title = "Read c.rs", kind = "read", status = "completed"),
        )
        val grouped = groupTimelineItems(
            items = items,
            isGenerating = true,
            lastUserIdx = -1,
            expandedTopLevelIds = setOf("th1", "t3"),
        )
        assertEquals(3, grouped.size)
        assertEquals("th1", (grouped[0] as TimelineDisplayEntry.Single).entry.item.id)
        val middleGroup = grouped[1] as TimelineDisplayEntry.ActivityGroup
        assertEquals("grp:t1", middleGroup.stableKey)
        assertEquals(2, middleGroup.toolCount)
        assertEquals("t3", (grouped[2] as TimelineDisplayEntry.Single).entry.item.id)
    }

    @Test
    fun expansionStateTracksTopLevelSeparatelyAndNotifiesOnExpandOnly() {
        var expandCount = 0
        val state = TimelineExpansionState(onUserExpand = { expandCount += 1 })
        state.toggle("t1", isTopLevel = true)
        assertTrue(state.isExpanded("t1"))
        assertEquals(setOf("t1"), state.expandedTopLevelKeys)
        assertEquals(1, expandCount)

        // Expanding a child inside an already-open group should not split the group.
        state.toggle("t2", isTopLevel = false)
        assertTrue(state.isExpanded("t2"))
        assertEquals(setOf("t1"), state.expandedTopLevelKeys)
        assertEquals(2, expandCount)

        // Collapsing does not trigger onUserExpand and lets the item rejoin groups.
        state.toggle("t1", isTopLevel = true)
        assertEquals(emptySet<String>(), state.expandedTopLevelKeys)
        assertEquals(2, expandCount)
    }
}
