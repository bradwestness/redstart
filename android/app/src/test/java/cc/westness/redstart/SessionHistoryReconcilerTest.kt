package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.redstart_core.PlanStep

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

    @Test
    fun reconcilesAndFinalizesPlanStepsAcrossResumeAndCancellation() {
        val staleReplay = listOf(
            PlanStep("Build", "completed"),
            PlanStep("Verify", "in_progress"),
        )
        val persistedDone = """{"steps":[{"title":"Build","status":"completed"},{"title":"Verify","status":"completed"}]}"""
        val merged = SessionHistoryReconciler.reconcilePlanSteps(
            replayedPlan = staleReplay,
            persistedPlanJson = persistedDone,
            hasActiveTurn = false,
        )
        assertEquals(listOf("completed", "completed"), merged.map { it.status })

        // Final in_progress step resolves to completed on idle turn when zero pending remain.
        val finalizedIdle = SessionHistoryReconciler.finalizePlanSteps(staleReplay, "end_turn")
        assertEquals(listOf("completed", "completed"), finalizedIdle.map { it.status })

        // Cancelled turn marks both in_progress and pending steps cancelled.
        val midPlan = listOf(
            PlanStep("Step 1", "completed"),
            PlanStep("Step 2", "in_progress"),
            PlanStep("Step 3", "pending"),
        )
        val cancelled = SessionHistoryReconciler.finalizePlanSteps(midPlan, "cancelled")
        assertEquals(listOf("completed", "cancelled", "cancelled"), cancelled.map { it.status })
        assertTrue(cancelled.all { SessionHistoryReconciler.isTerminalPlanStatus(it.status) })
        assertTrue(SessionHistoryReconciler.isTerminalPlanStatus("skipped"))
        assertFalse(SessionHistoryReconciler.isTerminalPlanStatus("in_progress"))
    }

    @Test
    fun applyResumedHistoryCatchesUpMissedReplyAndClearsGeneratingState() {
        val current = RedstartUiState(
            sessionId = "s-4",
            isGenerating = true,
            activityLabel = "Working…",
            items = listOf(TimelineItem.Chat("u-1", "You", "Deploy")),
            planSteps = listOf(PlanStep("Build", "completed"), PlanStep("Deploy", "in_progress")),
        )
        val persisted = SessionHistoryUi(
            sessionId = "s-4",
            items = listOf(
                PersistedEventUi("user:1", "user", null, null, null, null, "", "Deploy", null),
                PersistedEventUi("agent:2", "agent", null, null, null, null, "", "Deployed!", null),
            ),
            planJson = """{"steps":[{"title":"Build","status":"completed"},{"title":"Deploy","status":"completed"}]}""",
            activeTurn = null,
        )
        val updated = SessionHistoryReconciler.applyResumedHistory(current, persisted)
        assertFalse(updated.isGenerating)
        assertEquals(2, updated.items.size)
        assertEquals(listOf("completed", "completed"), updated.planSteps.map { it.status })
    }

    @Test
    fun clearSessionAttentionDismissesMatchingBannerAndPreservesOtherSessions() {
        val state = RedstartUiState(
            sessionId = "s-active",
            sessionsAwaitingAttention = setOf("s-other", "s-third"),
            bannerMessage = "Other session is waiting for your response",
            bannerSessionId = "s-other",
        )
        // Switching to a different session keeps s-other's banner intact.
        val untouched = SessionHistoryReconciler.clearSessionAttention(state, "s-third")
        assertEquals("Other session is waiting for your response", untouched.bannerMessage)
        assertEquals("s-other", untouched.bannerSessionId)
        assertEquals(setOf("s-other"), untouched.sessionsAwaitingAttention)

        // Switching to s-other clears both its banner and attention dot.
        val cleared = SessionHistoryReconciler.clearSessionAttention(untouched, "s-other")
        assertEquals(null, cleared.bannerMessage)
        assertEquals(null, cleared.bannerSessionId)
        assertTrue(cleared.sessionsAwaitingAttention.isEmpty())
    }

    @Test
    fun updatesStreamingChatInPlaceWithoutDuplicateKeysOrDroppingRepeatedShortTurns() {
        val current = listOf(
            TimelineItem.Chat("db-u1", "You", "continue"),
            TimelineItem.Chat("db-a1", "Agent", "Done."),
            TimelineItem.Chat("db-u2", "You", "continue"),
            TimelineItem.Chat("db-a2", "Agent", "Working on step 1"),
        )
        val persisted = SessionHistoryUi(
            sessionId = "s-stream",
            items = listOf(
                PersistedEventUi("u1", "user", null, null, null, null, "", "continue", null),
                PersistedEventUi("a1", "agent", null, null, null, null, "", "Done.", null),
                PersistedEventUi("u2", "user", null, null, null, null, "", "continue", null),
                PersistedEventUi("a2", "agent", null, null, null, null, "", "Working on step 1 and finished step 2.", null),
                PersistedEventUi("u3", "user", null, null, null, null, "", "continue", null),
                PersistedEventUi("a3", "agent", null, null, null, null, "", "Done.", null),
            ),
            planJson = null,
            activeTurn = null,
        )
        val merged = SessionHistoryReconciler.reconcile(current, persisted)
        assertEquals(6, merged.size)
        assertEquals("Working on step 1 and finished step 2.", (merged[3] as TimelineItem.Chat).body)
        assertEquals("continue", (merged[4] as TimelineItem.Chat).body)
        assertEquals("Done.", (merged[5] as TimelineItem.Chat).body)
        // Every timeline item ID must remain unique so Compose LazyColumn never crashes on duplicate keys.
        assertEquals(merged.size, merged.map { it.id }.toSet().size)
    }

    @Test
    fun parseSessionHistoryJsonIgnoresLiteralJsonNullFields() {
        val json = org.json.JSONObject(
            """
            {
              "session_id": "s-null",
              "plan_json": null,
              "active_turn": null,
              "items": [
                {
                  "item_key": "tool:1",
                  "kind": "tool",
                  "tool_call_id": null,
                  "title": null,
                  "tool_kind": null,
                  "status": null,
                  "thought": null,
                  "body": null,
                  "raw_json": null
                }
              ]
            }
            """.trimIndent(),
        )
        val parsed = SessionHistoryReconciler.parseSessionHistoryJson(json, "s-null")
        assertEquals(null, parsed.planJson)
        assertEquals(1, parsed.items.size)
        val ev = parsed.items[0]
        assertEquals(null, ev.toolCallId)
        assertEquals(null, ev.title)
        assertEquals(null, ev.status)
        assertEquals("", ev.body)
        assertEquals(null, ev.rawJson)
    }

    @Test
    fun reconcileEnrichesEarlierUserAttachmentsAndSeparatesAttachmentOnlyKinds() {
        val replayed = buildList<TimelineItem> {
            for (i in 0 until 10) {
                add(TimelineItem.Chat("rep-u-$i", "You", "Prompt #$i"))
                add(TimelineItem.Chat("rep-a-$i", "Agent", "Reply #$i"))
            }
        }
        val persistedEvents = buildList {
            for (i in 0 until 10) {
                val raw = if (i == 0 || i == 2) {
                    """{"attachments":[{"kind":"image","mime_type":"image/png"}]}"""
                } else {
                    null
                }
                add(PersistedEventUi("u-$i", "user", null, null, null, null, "", "Prompt #$i", raw))
                add(PersistedEventUi("a-$i", "agent", null, null, null, null, "", "Reply #$i", null))
            }
        }
        val merged = SessionHistoryReconciler.reconcile(
            replayed,
            SessionHistoryUi("s-att", persistedEvents, null, null),
        )
        val users = merged.filterIsInstance<TimelineItem.Chat>().filter { it.sender == "You" }
        assertEquals(10, users.size)
        assertEquals(1, users[0].attachments.size)
        assertEquals("image", users[0].attachments[0].kind)
        assertEquals(1, users[2].attachments.size)
        assertEquals(0, users[5].attachments.size)

        // Attachment-only turns of different kinds must not collide on anchor match.
        val imgOnlyReplay = listOf<TimelineItem>(
            TimelineItem.Chat(
                id = "rep-img",
                sender = "You",
                body = "[Image attached]",
                imageCount = 1,
                attachments = listOf(UserAttachmentUi(kind = "image")),
            ),
        )
        val fileOnlyPersisted = SessionHistoryUi(
            sessionId = "s-kind",
            items = listOf(
                PersistedEventUi(
                    itemKey = "u-file",
                    kind = "user",
                    toolCallId = null,
                    title = null,
                    toolKind = null,
                    status = null,
                    thought = "",
                    body = "[Attached attachment://a.rs]",
                    rawJson = """{"attachments":[{"kind":"file","label":"a.rs"}]}""",
                ),
            ),
            planJson = null,
            activeTurn = null,
        )
        val kindMerged = SessionHistoryReconciler.reconcile(imgOnlyReplay, fileOnlyPersisted)
        assertEquals(1, kindMerged.size)
        val first = kindMerged[0] as TimelineItem.Chat
        assertEquals(listOf("image"), first.attachments.map { it.kind })
    }

    @Test
    fun reconcileUpgradesSubagentInPlaceWithoutAppendingDuplicatesToTail() {
        val replayed = listOf<TimelineItem>(
            TimelineItem.Chat("u1", "You", "Migrate sites"),
            TimelineItem.Tool("t-sa-1", "sa-1", "invoke_subagent", "other", "completed", "Done"),
            TimelineItem.Chat("a1", "Agent", "Finished migration."),
            TimelineItem.Chat("u2", "You", "Next task"),
            TimelineItem.Chat("a2", "Agent", "Working on next task."),
        )
        val cached = listOf<TimelineItem>(
            TimelineItem.Chat("u1", "You", "Migrate sites"),
            TimelineItem.Subagent(
                id = "subagent-1",
                subagentId = "sa-1",
                role = "VerifiedMark Slipform Migrator",
                status = "completed",
            ),
            TimelineItem.Chat("a1", "Agent", "Finished migration."),
            TimelineItem.Chat("u2", "You", "Next task"),
            TimelineItem.Chat("a2", "Agent", "Working on next task."),
        )

        val merged = SessionHistoryReconciler.reconcile(replayed, null, cached)
        assertEquals(5, merged.size)
        assertEquals("VerifiedMark Slipform Migrator", (merged[1] as TimelineItem.Subagent).role)
        assertEquals("Working on next task.", (merged.last() as TimelineItem.Chat).body)
    }
}
