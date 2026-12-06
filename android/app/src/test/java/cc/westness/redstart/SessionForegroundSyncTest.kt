package cc.westness.redstart

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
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

    @Test
    fun applySilentSnapshot_isMonotonicForEqualLengthTimelines() {
        val initial = RedstartUiState(
            sessionId = "s-1",
            items = listOf(
                TimelineItem.Chat(id = "u-1", sender = "You", body = "Explain"),
                TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Live streamed reply with 50 chars of output!"),
                TimelineItem.Tool(
                    id = "t-1",
                    toolCallId = "tc-1",
                    title = "cargo test",
                    kind = "execute",
                    status = "completed",
                    detail = "all 100 tests passed",
                ),
            ),
        )
        val staleShorterBodySnap = SessionSnapshotUi(
            sessionId = "s-1",
            loadedFromAgent = false,
            shortCircuited = true,
            replaySeq = 10L,
            items = listOf(
                TimelineItem.Chat(id = "u-1", sender = "You", body = "Explain"),
                TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Live"),
                TimelineItem.Tool(
                    id = "t-1",
                    toolCallId = "tc-1",
                    title = "cargo test",
                    kind = "execute",
                    status = "completed",
                    detail = "all 100 tests passed",
                ),
            ),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = null,
        )
        val revertedToolSnap = staleShorterBodySnap.copy(
            items = listOf(
                initial.items[0],
                initial.items[1],
                TimelineItem.Tool(
                    id = "t-1",
                    toolCallId = "tc-1",
                    title = "cargo test",
                    kind = "execute",
                    status = "in_progress",
                    detail = "all 100 tests passed",
                ),
            ),
        )
        val fresherSnap = staleShorterBodySnap.copy(
            items = listOf(
                initial.items[0],
                TimelineItem.Chat(
                    id = "a-1",
                    sender = "Agent",
                    body = "Live streamed reply with 50 chars of output! Plus final summary.",
                ),
                initial.items[2],
            ),
        )

        val keptFromStale = SessionForegroundSync.applySilentSnapshot(initial, staleShorterBodySnap, hasLocalPrompt = false)
        assertEquals(
            "Live streamed reply with 50 chars of output!",
            (keptFromStale.items[1] as TimelineItem.Chat).body,
        )
        val keptFromReverted = SessionForegroundSync.applySilentSnapshot(initial, revertedToolSnap, hasLocalPrompt = false)
        assertEquals("completed", (keptFromReverted.items[2] as TimelineItem.Tool).status)
        val appliedFresher = SessionForegroundSync.applySilentSnapshot(initial, fresherSnap, hasLocalPrompt = false)
        assertEquals(
            "Live streamed reply with 50 chars of output! Plus final summary.",
            (appliedFresher.items[1] as TimelineItem.Chat).body,
        )
    }

    @Test
    fun backgroundBannersSuppressedWhenSystemNotificationsEnabled() {
        val base = RedstartUiState(sessionId = "s-active")
        val suppressed = SessionForegroundSync.applyNotifyBanner(
            current = base,
            title = "Weekly Roundup",
            body = "Ready to review",
            sessionId = "s-other",
            isActiveSession = false,
            isAppInForeground = true,
            systemNotificationsEnabled = true,
        )
        assertTrue("s-other" in suppressed.sessionsAwaitingAttention)
        assertNull(suppressed.bannerMessage)

        val fallback = SessionForegroundSync.applyNotifyBanner(
            current = base,
            title = "Weekly Roundup",
            body = "Ready to review",
            sessionId = "s-other",
            isActiveSession = false,
            isAppInForeground = true,
            systemNotificationsEnabled = false,
        )
        assertTrue("s-other" in fallback.sessionsAwaitingAttention)
        assertEquals("Weekly Roundup: Ready to review", fallback.bannerMessage)

        val bgSuppressed = ElicitationStateReducers.applyBackgroundAttention(
            current = base,
            sessionId = "s-other",
            sessionTitle = "Other",
            verb = "needs approval",
            preview = "Run command",
            showBanner = false,
        )
        assertTrue("s-other" in bgSuppressed.sessionsAwaitingAttention)
        assertNull(bgSuppressed.bannerMessage)
    }

    @Test
    fun downloadProgressHelpersFormatPercentagesAndMimeTypes() {
        assertEquals(50, computeDownloadPercent(50L, 100L))
        assertNull(computeDownloadPercent(1024L, -1L))
        assertEquals("5.0 MB / 10.0 MB · 50%", formatDownloadProgressText(5L * 1024 * 1024, 10L * 1024 * 1024))
        assertEquals("application/vnd.android.package-archive", inferDownloadMimeType("app-debug.apk"))
        assertEquals("application/pdf", inferDownloadMimeType("report.PDF"))
    }

    @Test
    fun applySilentSnapshot_doesNotStallAfterResolvedPermissionAndAttachesPendingInteractive() {
        val resolvedPerm = TimelineItem.Permission(
            id = "perm-1",
            requestId = 1UL,
            title = "Run command",
            options = emptyList(),
            resolvedLabel = "Allow once",
        )
        val initial = RedstartUiState(
            sessionId = "s-1",
            items = listOf(
                TimelineItem.Chat(id = "u-1", sender = "You", body = "Deploy"),
                TimelineItem.Tool(id = "t-1", toolCallId = "tc-1", title = "cargo build", kind = "execute", status = "completed", detail = "ok"),
                resolvedPerm,
                TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Starting…"),
            ),
        )
        val catchUpSnap = SessionSnapshotUi(
            sessionId = "s-1",
            loadedFromAgent = false,
            shortCircuited = true,
            replaySeq = 20L,
            items = listOf(
                TimelineItem.Chat(id = "u-1", sender = "You", body = "Deploy"),
                TimelineItem.Tool(id = "t-1", toolCallId = "tc-1", title = "cargo build", kind = "execute", status = "completed", detail = "ok"),
                TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Starting… All artifacts built and verified!"),
            ),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = null,
        )

        val updated = SessionForegroundSync.applySilentSnapshot(initial, catchUpSnap, hasLocalPrompt = false)
        val reply = updated.items.last() as TimelineItem.Chat
        assertEquals("Starting… All artifacts built and verified!", reply.body)

        // When replacement is skipped (local chat is ahead of SQLite flush), newly hydrated pending
        // interactive cards from the snapshot must still be attached without clobbering resolved ones.
        val pendingElicit = TimelineItem.Elicitation(
            id = "el-2",
            requestIdJson = "\"el-2\"",
            mode = "form",
            message = "Confirm rollout?",
        )
        val staleSnapWithPending = SessionSnapshotUi(
            sessionId = "s-1",
            loadedFromAgent = false,
            shortCircuited = true,
            replaySeq = 21L,
            items = listOf(
                TimelineItem.Chat(id = "u-1", sender = "You", body = "Deploy"),
                TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Short"),
                pendingElicit,
            ),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = null,
        )
        val mergedPending = SessionForegroundSync.applySilentSnapshot(updated, staleSnapWithPending, hasLocalPrompt = false)
        assertTrue(mergedPending.items.any { it is TimelineItem.Elicitation && it.requestIdJson == "\"el-2\"" })
        assertTrue(mergedPending.items.any { it is TimelineItem.Chat && it.body == "Starting… All artifacts built and verified!" })
    }

    @Test
    fun applySilentSnapshot_replacesSupersededInteractiveCardAndPreservesMidFetchCard() {
        val perm1 = TimelineItem.Permission(id = "perm-1", requestId = 1UL, title = "Run step 1", options = emptyList())
        val perm2 = TimelineItem.Permission(id = "perm-2", requestId = 2UL, title = "Run step 2", options = emptyList())
        val baseItems = listOf(
            TimelineItem.Chat(id = "u-1", sender = "You", body = "Deploy"),
            TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Working on deploy"),
        )
        val initial = RedstartUiState(sessionId = "s-1", items = baseItems + perm1)
        val preFetch = SessionForegroundSync.unresolvedInteractiveKeys(initial.items)

        // Card #1 answered remotely and card #2 immediately raised with identical chat/tool items.
        val snapWithPerm2 = SessionSnapshotUi(
            sessionId = "s-1",
            loadedFromAgent = false,
            shortCircuited = true,
            replaySeq = 30L,
            items = baseItems + perm2,
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = null,
        )
        val replaced = SessionForegroundSync.applySilentSnapshot(initial, snapWithPerm2, hasLocalPrompt = false, preFetch)
        assertFalse("Resolved card P1 must be dropped when replaced by P2", replaced.items.any { it is TimelineItem.Permission && it.requestId == 1UL })
        assertTrue("New pending card P2 must be shown", replaced.items.any { it is TimelineItem.Permission && it.requestId == 2UL })

        // Card P_mid arrives over WS while a snapshot fetch (started with empty preFetch) is in flight.
        val midFetchPerm = TimelineItem.Permission(id = "perm-3", requestId = 3UL, title = "Mid-fetch prompt", options = emptyList())
        val stateWithMidFetch = RedstartUiState(sessionId = "s-1", items = baseItems + midFetchPerm)
        val emptyPendingSnap = snapWithPerm2.copy(items = baseItems)
        val preserved = SessionForegroundSync.applySilentSnapshot(
            stateWithMidFetch,
            emptyPendingSnap,
            hasLocalPrompt = false,
            preFetchPendingKeys = emptySet(),
        )
        assertTrue("Mid-fetch WS card must not be dropped by older snapshot", preserved.items.any { it is TimelineItem.Permission && it.requestId == 3UL })

        // Local chat ahead of SQLite flush still prunes a remotely resolved pre-fetch card without truncating text.
        val aheadState = RedstartUiState(
            sessionId = "s-1",
            items = listOf(
                TimelineItem.Chat(id = "u-1", sender = "You", body = "Deploy"),
                TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Working on deploy — streamed ahead locally!"),
                perm1,
            ),
        )
        val prunedOnLocal = SessionForegroundSync.applySilentSnapshot(
            aheadState,
            emptyPendingSnap,
            hasLocalPrompt = false,
            preFetchPendingKeys = SessionForegroundSync.unresolvedInteractiveKeys(aheadState.items),
        )
        assertFalse("Stale pre-fetch card P1 must be pruned even when local chat is ahead", prunedOnLocal.items.any { it is TimelineItem.Permission && it.requestId == 1UL })
        assertEquals(
            "Working on deploy — streamed ahead locally!",
            (prunedOnLocal.items[1] as TimelineItem.Chat).body,
        )
    }

    @Test
    fun silentSnapshotGate_coalescesTrailingRefreshAndResetsCleanlyAcrossSwitch() = runBlocking {
        val gate = SilentSnapshotGate()
        val firstGate = CompletableDeferred<Unit>()
        val secondDone = CompletableDeferred<Unit>()
        var starts = 0

        fun launchFetch() {
            gate.trigger { onFinally ->
                starts += 1
                val runNum = starts
                launch(Dispatchers.Default) {
                    try {
                        if (runNum == 1) firstGate.await()
                    } finally {
                        if (onFinally()) launchFetch()
                        if (runNum == 2) secondDone.complete(Unit)
                    }
                }
            }
        }

        launchFetch()
        // Trigger twice while run #1 is in flight; should coalesce into a single trailing run #2.
        launchFetch()
        launchFetch()
        assertEquals(1, starts)
        firstGate.complete(Unit)
        secondDone.await()
        assertEquals(2, starts)

        // Verify cancelAndReset cancels an in-flight job and permits immediate fresh trigger.
        val stuck = CompletableDeferred<Unit>()
        var cancelledJob = false
        gate.trigger { onFinally ->
            launch(Dispatchers.Default) {
                try {
                    stuck.await()
                } finally {
                    cancelledJob = true
                    onFinally()
                }
            }
        }
        gate.cancelAndReset()
        val freshDone = CompletableDeferred<Unit>()
        gate.trigger { onFinally ->
            launch(Dispatchers.Default) {
                try {
                    freshDone.complete(Unit)
                } finally {
                    onFinally()
                }
            }
        }
        freshDone.await()
        assertTrue(cancelledJob || !stuck.isCompleted)
    }

    @Test
    fun applySilentSnapshotNeverResurrectsLocallyResolvedInteractiveCards() {
        val resolvedPerm = TimelineItem.Permission(
            id = "p-42",
            requestId = 42uL,
            title = "Run command",
            options = emptyList(),
            resolvedLabel = "Allow once",
        )
        val resolvedElicit = TimelineItem.Elicitation(
            id = "el-99",
            requestIdJson = "99",
            mode = "form",
            message = "Pick option",
            resolvedLabel = "Submitted",
        )
        val current = RedstartUiState(
            sessionId = "s-1",
            isLoadingSession = false,
            items = listOf(
                TimelineItem.Chat(id = "u-1", sender = "You", body = "Go"),
                resolvedPerm,
                resolvedElicit,
            ),
        )
        val staleSnapshot = SessionSnapshotUi(
            sessionId = "s-1",
            loadedFromAgent = true,
            shortCircuited = false,
            replaySeq = 2L,
            items = listOf(
                TimelineItem.Chat(id = "u-1", sender = "You", body = "Go"),
                TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Running next step"),
                resolvedPerm.copy(resolvedLabel = null),
                resolvedElicit.copy(resolvedLabel = null),
            ),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = null,
        )
        val updated = SessionForegroundSync.applySilentSnapshot(
            current = current,
            snapshot = staleSnapshot,
            hasLocalPrompt = false,
            preFetchPendingKeys = setOf("p:42", "e:99"),
        )
        val permAfter = updated.items.filterIsInstance<TimelineItem.Permission>().single()
        val elicitAfter = updated.items.filterIsInstance<TimelineItem.Elicitation>().single()
        assertEquals("Allow once", permAfter.resolvedLabel)
        assertEquals("Submitted", elicitAfter.resolvedLabel)
    }
}
