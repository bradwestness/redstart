package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.redstart_core.PlanStep

class SessionForegroundSyncTest {

    @Test
    fun applyActiveTurnsResult_triggersSilentCatchUpOnRemoteStartAndFinish() {
        val base = RedstartUiState(sessionId = "s-1", isGenerating = false, isLoadingSession = false)
        val turn = ActiveTurnUi(agentId = "agy", sessionId = "s-1", label = "Running workflow…", startedAt = 100L)

        val started = SessionForegroundSync.applyActiveTurnsResult(
            current = base,
            turnMap = mapOf("s-1" to turn),
            hasLocalPrompt = false,
        )
        assertTrue(started.shouldSilentCatchUp)
        assertTrue(started.state.isGenerating)
        assertEquals("Running workflow…", started.state.activityLabel)

        val stillRunning = SessionForegroundSync.applyActiveTurnsResult(
            current = started.state,
            turnMap = mapOf("s-1" to turn.copy(label = "Running subagent…")),
            hasLocalPrompt = false,
        )
        assertFalse(stillRunning.shouldSilentCatchUp)
        assertEquals("Running subagent…", stillRunning.state.activityLabel)

        val finished = SessionForegroundSync.applyActiveTurnsResult(
            current = stillRunning.state,
            turnMap = emptyMap(),
            hasLocalPrompt = false,
        )
        assertTrue(finished.shouldSilentCatchUp)
        assertFalse(finished.state.isGenerating)
        assertNull(finished.state.activityLabel)
    }

    @Test
    fun applySilentSnapshot_updatesItemsAndActiveTurnWithoutClobberingDraftOrLoadingState() {
        val initial = RedstartUiState(
            sessionId = "s-1",
            composerDraft = "keep my draft",
            items = listOf(
                TimelineItem.Chat(id = "u-1", sender = "You", body = "Run review loop"),
                TimelineItem.SystemDivider(id = "div-1", label = "Context compacted"),
            ),
            isLoadingSession = false,
            sessionRenderRevision = 3,
        )
        val snap = SessionSnapshotUi(
            sessionId = "s-1",
            loadedFromAgent = false,
            shortCircuited = true,
            replaySeq = 42L,
            items = listOf(
                TimelineItem.Chat(id = "u-1", sender = "You", body = "Run review loop"),
                TimelineItem.Tool(
                    id = "t-1",
                    toolCallId = "tc-wf",
                    title = "run_workflow",
                    kind = "other",
                    status = "in_progress",
                    detail = null,
                ),
            ),
            plan = listOf(PlanStep(content = "Audit server", status = "in_progress")),
            configOptions = emptyList(),
            availableCommands = emptyList(),
            activeTurn = ActiveTurnUi(agentId = "agy", sessionId = "s-1", label = "Running workflow…", startedAt = 123L),
            usage = null,
        )

        val updated = SessionForegroundSync.applySilentSnapshot(initial, snap, hasLocalPrompt = false)
        assertEquals("keep my draft", updated.composerDraft)
        assertFalse(updated.isLoadingSession)
        assertEquals(3, updated.sessionRenderRevision)
        assertEquals(3, updated.items.size)
        assertTrue(updated.items.any { it is TimelineItem.SystemDivider && it.label == "Context compacted" })
        assertTrue(updated.isGenerating)
        assertEquals("Running workflow…", updated.activityLabel)
        assertEquals(1, updated.planSteps.size)
    }

    @Test
    fun applySilentSnapshot_neverTruncatesFullerLocalTimeline() {
        val initial = RedstartUiState(
            sessionId = "s-1",
            items = listOf(
                TimelineItem.Chat(id = "u-1", sender = "You", body = "Old turn 1"),
                TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Old reply 1"),
                TimelineItem.Chat(id = "u-2", sender = "You", body = "Turn 2"),
            ),
        )
        val shorterSnap = SessionSnapshotUi(
            sessionId = "s-1",
            loadedFromAgent = false,
            shortCircuited = true,
            replaySeq = 10L,
            items = listOf(TimelineItem.Chat(id = "u-2", sender = "You", body = "Turn 2")),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = null,
        )

        val updated = SessionForegroundSync.applySilentSnapshot(initial, shorterSnap, hasLocalPrompt = false)
        assertEquals(3, updated.items.size)
    }
}
