package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class SessionHistoryReconcilerTest {
    @Test
    fun fallsBackToPersistedHistoryWhenReplayIsEmpty() {
        val persisted = SessionHistoryUi(
            sessionId = "s-1",
            items = listOf(
                PersistedEventUi("user:1", "user", null, null, null, null, "", "Hi", null),
                PersistedEventUi("agent:2", "agent", null, null, null, null, "Thinking", "Hello!", null),
                PersistedEventUi("tool:tc-1", "tool", "tc-1", "cargo test", "execute", "in_progress", "", "running", null),
            ),
            planJson = """{"steps":[{"title":"Step 1","status":"done"},{"title":"Step 2","status":"in_progress"}]}""",
            activeTurn = null,
        )

        val merged = SessionHistoryReconciler.reconcile(emptyList(), persisted)
        assertEquals(3, merged.size)
        assertEquals("Hi", (merged[0] as TimelineItem.Chat).body)
        assertEquals("Hello!", (merged[1] as TimelineItem.Chat).body)
        assertEquals("Thinking", (merged[1] as TimelineItem.Chat).thought)
        // Stale in_progress tool reconciled to cancelled when no active turn exists.
        assertEquals("cancelled", (merged[2] as TimelineItem.Tool).status)

        val plan = SessionHistoryReconciler.parsePlanJson(persisted.planJson)
        assertEquals(2, plan.size)
        assertEquals("completed", plan[0].status)
        assertEquals("in_progress", plan[1].status)
    }

    @Test
    fun keepsInProgressToolWhenActiveTurnIsRunning() {
        val replayed = listOf(
            TimelineItem.Tool("t-tc-9", "tc-9", "cargo build", "execute", "in_progress", null),
        )
        val persisted = SessionHistoryUi(
            sessionId = "s-2",
            items = emptyList(),
            planJson = null,
            activeTurn = ActiveTurnUi("agy", "s-2", "Running cargo build…", 100L),
        )
        val merged = SessionHistoryReconciler.reconcile(replayed, persisted)
        assertEquals("in_progress", (merged[0] as TimelineItem.Tool).status)
    }

    @Test
    fun mergesTerminalToolStatusAndMissingTailFromPersistedHistory() {
        val replayed = listOf(
            TimelineItem.Chat("u-1", "You", "Run tests"),
            TimelineItem.Tool("t-tc-1", "tc-1", "cargo test", "execute", "in_progress", null),
        )
        val persisted = SessionHistoryUi(
            sessionId = "s-3",
            items = listOf(
                PersistedEventUi("user:1", "user", null, null, null, null, "", "Run tests", null),
                PersistedEventUi("tool:tc-1", "tool", "tc-1", "cargo test", "execute", "completed", "", "ok 40 passed", null),
                PersistedEventUi("agent:3", "agent", null, null, null, null, "", "All 40 tests passed.", null),
            ),
            planJson = null,
            activeTurn = null,
        )
        val merged = SessionHistoryReconciler.reconcile(replayed, persisted)
        assertEquals(3, merged.size)
        val tool = merged[1] as TimelineItem.Tool
        assertEquals("completed", tool.status)
        assertEquals("ok 40 passed", tool.detail)
        assertEquals("All 40 tests passed.", (merged[2] as TimelineItem.Chat).body)
    }
}
