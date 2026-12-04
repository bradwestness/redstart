package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ToolGroupTest {

    @Test
    fun groupsConsecutiveToolsAndActiveToolIntoSingleStableGroup() {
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
        assertEquals(2, grouped.size)
        assertTrue(grouped[0] is TimelineDisplayEntry.Single)
        val group = grouped[1] as TimelineDisplayEntry.ActivityGroup
        assertEquals("grp:t1", group.stableKey)
        assertEquals(5, group.toolCount)
        assertEquals(ActivityGroupStatus.ACTIVE, group.status)
        assertEquals("Read 2 files · Edited 1 file · Ran 1 command · cargo test", group.summary)
    }

    @Test
    fun singleThoughtStartsGroupedAndNeverFlickersWhenToolsOrBodyArrive() {
        val step1 = listOf(
            TimelineItem.Chat(id = "a1", sender = "Agent", body = "", thought = "Thinking about plan"),
        )
        val g1 = groupTimelineItems(step1, isGenerating = true, lastUserIdx = -1)
        assertEquals(1, g1.size)
        val grp1 = g1[0] as TimelineDisplayEntry.ActivityGroup
        assertEquals("grp:a1", grp1.stableKey)
        assertEquals(ActivityGroupStatus.ACTIVE, grp1.status)
        assertEquals("Thinking…", grp1.summary)
        assertEquals(0, grp1.toolCount)

        // When a tool starts after the thought, it joins the exact same group key.
        val step2 = step1 + TimelineItem.Tool(
            id = "t1",
            toolCallId = "c1",
            title = "File crates/redstart-server/src/web.rs",
            kind = "read",
            status = "in_progress",
        )
        val g2 = groupTimelineItems(step2, isGenerating = true, lastUserIdx = -1)
        assertEquals(1, g2.size)
        val grp2 = g2[0] as TimelineDisplayEntry.ActivityGroup
        assertEquals("grp:a1", grp2.stableKey)
        assertEquals(ActivityGroupStatus.ACTIVE, grp2.status)
        assertEquals("File web.rs · …/src", grp2.summary)
        assertEquals(1, grp2.toolCount)

        // When a thought-only item begins streaming reply body (no tools), the thought keeps its group key.
        val stepWithBody = listOf(
            TimelineItem.Chat(id = "a1", sender = "Agent", body = "Here is the answer.", thought = "Thinking about plan"),
        )
        val gBody = groupTimelineItems(stepWithBody, isGenerating = false, lastUserIdx = -1)
        assertEquals(2, gBody.size)
        val thoughtGrp = gBody[0] as TimelineDisplayEntry.ActivityGroup
        assertEquals("grp:a1", thoughtGrp.stableKey)
        assertEquals(ActivityGroupStatus.DONE, thoughtGrp.status)
        assertEquals("Thought", thoughtGrp.summary)
        val reply = gBody[1] as TimelineDisplayEntry.Single
        assertEquals("Here is the answer.", (reply.entry.item as TimelineItem.Chat).body)
        assertEquals("", (reply.entry.item as TimelineItem.Chat).thought)
    }

    @Test
    fun failedToolStaysInGroupWithErrorStatus() {
        val items = listOf(
            TimelineItem.Tool(id = "t1", toolCallId = "c1", title = "Read a.rs", kind = "read", status = "completed"),
            TimelineItem.Tool(id = "t2", toolCallId = "c2", title = "cargo test", kind = "execute", status = "failed"),
        )
        val grouped = groupTimelineItems(items, isGenerating = false, lastUserIdx = -1)
        assertEquals(1, grouped.size)
        val grp = grouped[0] as TimelineDisplayEntry.ActivityGroup
        assertEquals(ActivityGroupStatus.ERROR, grp.status)
        assertEquals("Read 1 file · Ran 1 command · 1 failed", grp.summary)
        assertEquals(2, grp.toolCount)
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
        )
        val expanded = initial + TimelineItem.Tool(
            id = "t2",
            toolCallId = "c2",
            title = "Edit b.rs",
            kind = "edit",
            status = "completed",
        )
        val g1 = groupTimelineItems(initial, isGenerating = true, lastUserIdx = -1).single() as TimelineDisplayEntry.ActivityGroup
        val g2 = groupTimelineItems(expanded, isGenerating = true, lastUserIdx = -1).single() as TimelineDisplayEntry.ActivityGroup
        assertEquals("grp:t1", g1.stableKey)
        assertEquals(g1.stableKey, g2.stableKey)
        assertEquals(1, g1.toolCount)
        assertEquals(2, g2.toolCount)
    }

    @Test
    fun expansionStateTracksTopLevelSeparatelyAndNotifiesOnExpandOnly() {
        var expandCount = 0
        val state = TimelineExpansionState(onUserExpand = { expandCount += 1 })
        state.toggle("t1", isTopLevel = true)
        assertTrue(state.isExpanded("t1"))
        assertEquals(setOf("t1"), state.expandedTopLevelKeys)
        assertEquals(1, expandCount)

        // Expanding a child inside an already-open group should not add to top-level keys.
        state.toggle("t2", isTopLevel = false)
        assertTrue(state.isExpanded("t2"))
        assertEquals(setOf("t1"), state.expandedTopLevelKeys)
        assertEquals(2, expandCount)

        // Collapsing does not trigger onUserExpand.
        state.toggle("t1", isTopLevel = true)
        assertEquals(emptySet<String>(), state.expandedTopLevelKeys)
        assertEquals(2, expandCount)
    }
}
