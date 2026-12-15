package cc.westness.redstart

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.text.AnnotatedString
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.redstart_core.CoreStreamPacer

@RunWith(RobolectricTestRunner::class)
class TurnTelemetryAndStreamingTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun streamingSmootherAdvancesOnWordBoundariesAndAppliesTailFade() {
        val text = "Smooth word-paced streaming reveal across Android and Web UI."
        val next = advanceStreamingLength(0, text, 1.0 / 60.0)
        assertTrue("expected positive reveal", next > 0)
        assertTrue(
            "expected clean word boundary",
            next == text.length || text[next - 1] == ' ',
        )
        val bigBacklog = "token ".repeat(400)
        val fastStep = advanceStreamingLength(0, bigBacklog, 1.0 / 60.0)
        assertTrue("adaptive catch-up must accelerate on larger backlog", fastStep > next)

        val faded = applyStreamingTailFade(AnnotatedString(text), Color.White)
        assertEquals(text, faded.text)
        assertTrue("expected trailing alpha span styles", faded.spanStyles.isNotEmpty())
    }

    @Test
    fun streamPacerKeeps60HzAnd120HzConsistentAndDrainsGentlyOnTurnEnd() {
        val sample = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu ".repeat(4)
        val p60 = CoreStreamPacer(initialTarget = "", isStreaming = true, nowMs = 1000uL)
        val p120 = CoreStreamPacer(initialTarget = "", isStreaming = true, nowMs = 1000uL)
        try {
            p60.syncTarget(sample, everStreamed = true, isStreaming = true, nowMs = 1050uL)
            p120.syncTarget(sample, everStreamed = true, isStreaming = true, nowMs = 1050uL)
            for (i in 1..18) {
                p60.stepFrame(1.0 / 60.0, (1050L + (i * 1000L) / 60L).toULong(), isStreaming = true)
            }
            for (i in 1..36) {
                p120.stepFrame(1.0 / 120.0, (1050L + (i * 1000L) / 120L).toULong(), isStreaming = true)
            }
            val d60 = p60.displayedLen().toInt()
            val d120 = p120.displayedLen().toInt()
            val diff = kotlin.math.abs(d60 - d120)
            assertTrue(
                "expected 60Hz ($d60) and 120Hz ($d120) pace parity, diff=$diff",
                diff <= 28,
            )
        } finally {
            p60.close()
            p120.close()
        }

        // When streaming stops with backlog remaining, drain gently across multiple frames and complete within 260ms.
        val drainPacer = CoreStreamPacer(initialTarget = sample, isStreaming = true, nowMs = 1000uL)
        try {
            val initialDisplayed = drainPacer.displayedLen().toInt()
            val firstDrain = drainPacer.stepFrame(1.0 / 60.0, 1016uL, isStreaming = false).toInt()
            assertTrue(
                "first drain step should advance smoothly without dumping everything",
                firstDrain in (initialDisplayed + 1) until sample.length,
            )
            var t = 1032L
            var steps = 1
            while (drainPacer.displayedLen().toInt() < sample.length && steps < 30) {
                drainPacer.stepFrame(1.0 / 60.0, t.toULong(), isStreaming = false)
                t += 16L
                steps += 1
            }
            assertEquals(sample.length, drainPacer.displayedLen().toInt())
            assertTrue("drain should take multiple frames", steps >= 3)
        } finally {
            drainPacer.close()
        }
    }

    @Test
    fun rememberSmoothedStreamingStateNeverStallsWhenNewChunkArrivesAfterCatchUp() {
        var rawText by mutableStateOf("Intro:\n```rust\nfn ")
        var streaming by mutableStateOf(true)
        var latestRendered = ""

        composeRule.mainClock.autoAdvance = false
        composeRule.setContent {
            MaterialTheme {
                val snap = rememberSmoothedStreamingState(text = rawText, isStreaming = streaming)
                latestRendered = snap.text
                Text(text = snap.text)
            }
        }

        // Let the smoother catch up completely to the first chunk ending at `fn `.
        repeat(25) { composeRule.mainClock.advanceTimeByFrame() }
        composeRule.waitForIdle()
        assertEquals(rawText, latestRendered)

        // Now append the rest of the code block and trailing prose in bursts, then end streaming.
        composeRule.runOnIdle {
            rawText += "smooth_scroll_step(remaining_px: f32) -> f32 {\n    remaining_px\n}\n```\n\nAll done!"
        }
        repeat(15) { composeRule.mainClock.advanceTimeByFrame() }
        composeRule.runOnIdle {
            streaming = false
        }
        repeat(35) { composeRule.mainClock.advanceTimeByFrame() }
        composeRule.waitForIdle()

        assertEquals(
            "smoother must resume after catching up and reveal the full code block and trailing text",
            rawText,
            latestRendered,
        )
    }

    @Test
    fun streamingCaretTrimsTrailingWhitespaceAndUsesNonBreakingJoiner() {
        val withCaret = AnnotatedString("Running tests now. \n").withStreamingCaret(Color.Red, 0.8f)
        assertEquals("Running tests now.\u202F\u2060▎", withCaret.text)
    }

    @Test
    fun parseTelemetryAndMergeIntoTimelineAttachesToFinalAssistantMessagePerTurn() {
        val raw = JSONObject(
            """
            {
              "session_id": "sess-1",
              "turns": [
                {
                  "id": 11,
                  "session_id": "sess-1",
                  "turn_index": 1,
                  "agent_id": "claude",
                  "model_id": "claude-sonnet-4",
                  "stop_reason": "end_turn",
                  "started_at_ms": 1000,
                  "completed_at_ms": 7200,
                  "ttft_ms": 420,
                  "duration_ms": 6200,
                  "thinking_ms": 1200,
                  "streaming_ms": 3800,
                  "tool_ms": 780,
                  "tool_count": 2,
                  "input_tokens": 4000,
                  "output_tokens": 412,
                  "thought_tokens": 90,
                  "cached_read_tokens": 3000,
                  "cost_amount": 0.0185,
                  "cost_currency": "USD",
                  "is_estimated": false,
                  "active_tps_x10": 684,
                  "e2e_tps_x10": 510,
                  "sparkline_tps_x10": [420, 610, 740, 684]
                }
              ]
            }
            """.trimIndent(),
        )
        val turns = TurnTelemetryApi.parseSessionTelemetryJson(raw)
        assertEquals(1, turns.size)
        val t = turns[0]
        assertEquals(75, TurnTelemetryApi.computeCacheHitPct(t))
        assertEquals(
            "412 out · 68.4 tok/s",
            TurnTelemetryApi.formatTurnPillSummary(TurnStats(outputTokens = 412, telemetry = t)),
        )

        val items = listOf(
            TimelineItem.Chat(id = "u1", sender = "You", body = "Hi"),
            TimelineItem.Chat(id = "a1", sender = "Agent", body = "Done!"),
        )
        val merged = TurnTelemetryApi.mergeTurnTelemetryIntoTimeline(items, turns)
        val agent = merged[1] as TimelineItem.Chat
        assertNotNull(agent.stats?.telemetry)
        assertEquals("claude-sonnet-4", agent.stats?.telemetry?.modelId)
    }

    @Test
    fun composeTelemetrySheetRendersKpisPhaseBreakdownAndTokenRows() {
        val rec = TurnTelemetryUi(
            id = 1,
            sessionId = "sess-1",
            turnIndex = 1,
            agentId = "claude",
            modelId = "claude-sonnet-4",
            stopReason = "end_turn",
            ttftMs = 420L,
            durationMs = 6200L,
            thinkingMs = 1200L,
            streamingMs = 3800L,
            toolMs = 780L,
            toolCount = 2,
            inputTokens = 4000L,
            outputTokens = 412L,
            thoughtTokens = 90L,
            cachedReadTokens = 3000L,
            costAmount = 0.0185,
            costCurrency = "USD",
            isEstimated = false,
            activeTpsX10 = 684L,
            e2eTpsX10 = 510L,
            sparklineTpsX10 = listOf(420L, 610L, 740L, 684L),
        )

        composeRule.setContent {
            MaterialTheme {
                TurnTelemetrySheetContent(rec = rec, onDismiss = {})
            }
        }

        composeRule.onNodeWithText("claude-sonnet-4").assertIsDisplayed()
        composeRule.onNodeWithText("Exact ACP").assertIsDisplayed()
        composeRule.onNodeWithText("68.4 tok/s").assertIsDisplayed()
        composeRule.onNodeWithText("420ms").assertIsDisplayed()
        composeRule.onNodeWithText("6.2s").assertIsDisplayed()
        composeRule.onNodeWithText("75%").assertIsDisplayed()
        composeRule.onNodeWithText("PHASE BREAKDOWN").assertIsDisplayed()
        composeRule.onNodeWithText("THROUGHPUT").assertIsDisplayed()
    }

    @Test
    fun tailAlignmentAndLiveBoundsPreventMisbindingAcrossLegacyStreamingAndToolOnlyTurns() {
        val t1 = TurnTelemetryUi(
            id = 10L,
            sessionId = "s-1",
            turnIndex = 1,
            modelId = "model-1",
            durationMs = 1500L,
            outputTokens = 100L,
            isEstimated = false,
        )
        val t2 = TurnTelemetryUi(
            id = 20L,
            sessionId = "s-1",
            turnIndex = 2,
            modelId = "model-2",
            durationMs = 900L,
            outputTokens = 200L,
            isEstimated = false,
        )
        // Legacy turn 0 has no telemetry row; Turn 1 is multi-bubble; Turn 2 is normal.
        val items = listOf(
            TimelineItem.Chat(id = "u0", sender = "You", body = "Old prompt"),
            TimelineItem.Chat(id = "a0", sender = "Agent", body = "Old reply"),
            TimelineItem.Chat(id = "u1", sender = "You", body = "Fix"),
            TimelineItem.Chat(id = "a1a", sender = "Agent", body = "Checking..."),
            TimelineItem.Tool(id = "tool1", toolCallId = "tc1", title = "Read", kind = "read", status = "completed", detail = null),
            TimelineItem.Chat(id = "a1b", sender = "Agent", body = "Fixed."),
            TimelineItem.Chat(id = "u2", sender = "You", body = "Verify"),
            TimelineItem.Chat(id = "a2", sender = "Agent", body = "Passed."),
        )
        val merged = TurnTelemetryApi.mergeTurnTelemetryIntoTimeline(items, listOf(t1, t2))
        assertNull((merged[1] as TimelineItem.Chat).stats?.telemetry)
        assertNull((merged[3] as TimelineItem.Chat).stats?.telemetry)
        assertEquals("model-1", (merged[5] as TimelineItem.Chat).stats?.telemetry?.modelId)
        assertEquals("model-2", (merged[7] as TimelineItem.Chat).stats?.telemetry?.modelId)

        // Tool-only Turn 3 after Turn 2: applyLiveTurnTelemetry must NOT clobber Turn 2.
        val withToolOnlyTurn = merged + listOf(
            TimelineItem.Chat(id = "u3", sender = "You", body = "Run silent tool"),
            TimelineItem.Tool(id = "tool3", toolCallId = "tc3", title = "Check", kind = "execute", status = "completed", detail = null),
        )
        val t3 = t2.copy(id = 30L, turnIndex = 3, modelId = "model-3")
        val afterLive = TurnTelemetryApi.applyLiveTurnTelemetry(withToolOnlyTurn, t3)
        assertEquals("model-2", (afterLive[7] as TimelineItem.Chat).stats?.telemetry?.modelId)

        // Stale HTTP fetch [t1] must preserve newer live t2 already attached to Turn 2.
        val afterStaleHttp = TurnTelemetryApi.mergeTurnTelemetryIntoTimeline(merged, listOf(t1))
        assertEquals("model-1", (afterStaleHttp[5] as TimelineItem.Chat).stats?.telemetry?.modelId)
        assertEquals("model-2", (afterStaleHttp[7] as TimelineItem.Chat).stats?.telemetry?.modelId)
    }

    @Test
    fun applyCompletedStatsAndSilentSnapshotPreserveAttachedTurnTelemetry() {
        val liveTelem = TurnTelemetryUi(
            id = 55L,
            sessionId = "s-1",
            turnIndex = 1,
            modelId = "claude-sonnet-4",
            durationMs = 2400L,
            outputTokens = 180L,
            isEstimated = false,
            activeTpsX10 = 750L,
        )
        val initial = RedstartUiState(
            sessionId = "s-1",
            isGenerating = true,
            items = listOf(
                TimelineItem.Chat(id = "u1", sender = "You", body = "Summarize"),
                TimelineItem.Chat(
                    id = "a1",
                    sender = "Agent",
                    thought = "Thinking",
                    body = "Initial reply",
                    thoughtDurationMs = 900L,
                    stats = TurnStats(outputTokens = 180, telemetry = liveTelem),
                ),
            ),
        )

        // Local onTurnFinished applyCompletedStats must keep live telemetry intact.
        val afterLocal = SessionHistoryReconciler.applyCompletedStats(
            current = initial,
            completedStats = TurnStats(durationMs = 2500L, outputTokens = 10, telemetry = null),
            computedThoughtMs = 800L,
        )
        val localAgent = afterLocal.items[1] as TimelineItem.Chat
        assertEquals(liveTelem, localAgent.stats?.telemetry)
        assertEquals(180, localAgent.stats?.outputTokens)

        // Silent snapshot replacing items with fuller server text must preserve stats + telemetry.
        val snap = SessionSnapshotUi(
            sessionId = "s-1",
            loadedFromAgent = false,
            shortCircuited = true,
            replaySeq = 9L,
            items = listOf(
                TimelineItem.Chat(id = "db-u1", sender = "You", body = "Summarize"),
                TimelineItem.Chat(
                    id = "db-a1",
                    sender = "Agent",
                    thought = "Thinking",
                    body = "Initial reply with final trailing sentence.",
                    stats = null,
                ),
            ),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = null,
        )
        val afterSnap = SessionForegroundSync.applySilentSnapshot(
            current = afterLocal,
            snapshot = snap,
            hasLocalPrompt = false,
        )
        val snapAgent = afterSnap.items[1] as TimelineItem.Chat
        assertEquals("Initial reply with final trailing sentence.", snapAgent.body)
        assertEquals(liveTelem, snapAgent.stats?.telemetry)
        assertEquals(900L, snapAgent.thoughtDurationMs)
    }

    @Test
    fun refreshQueueForSessionDropsStaleOutOfOrderTelemetryResponses() = runBlocking {
        val state = MutableStateFlow(
            RedstartUiState(
                url = "wss://host.ts.net/acp",
                activeHostId = "h1",
                sessionId = "s-1",
                items = listOf(
                    TimelineItem.Chat(id = "u1", sender = "You", body = "Hi"),
                    TimelineItem.Chat(id = "a1", sender = "Agent", body = "Hello"),
                ),
            ),
        )
        val firstFetchEntered = CompletableDeferred<Unit>()
        val releaseFirstFetch = CompletableDeferred<Unit>()
        val firstFetchReturned = CompletableDeferred<Unit>()
        val callCount = java.util.concurrent.atomic.AtomicInteger(0)
        val staleRec = TurnTelemetryUi(
            id = 1L,
            sessionId = "s-1",
            turnIndex = 1,
            modelId = "stale-model",
            durationMs = 1000L,
            outputTokens = 10L,
            isEstimated = false,
        )
        val freshRec = staleRec.copy(id = 2L, modelId = "fresh-model", outputTokens = 20L)

        val coord = SessionRefreshCoordinator(
            scope = this,
            state = state,
            clientProvider = { null },
            listSessionsFromClient = { emptyList() },
            promptQueueStore = PromptQueueStore(),
            searchIndex = SessionSearchIndex(ApplicationProvider.getApplicationContext()),
            silentSnapshotGate = SilentSnapshotGate(),
            callbacks = SessionRefreshCallbacks(
                currentEpoch = { 1L },
                hasActiveLocalPromptFor = { false },
                onTurnStateSynced = { _, _ -> },
            ),
            api = SessionRefreshApi(
                fetchQueue = { _, _, _ -> emptyList() },
                fetchTelemetry = { _, _, _ ->
                    val n = callCount.incrementAndGet()
                    if (n == 1) {
                        firstFetchEntered.complete(Unit)
                        runBlocking { releaseFirstFetch.await() }
                        firstFetchReturned.complete(Unit)
                        listOf(staleRec)
                    } else {
                        listOf(freshRec)
                    }
                },
            ),
        )

        coord.refreshQueueForSession("s-1", expectedEpoch = 1L)
        firstFetchEntered.await()
        coord.refreshQueueForSession("s-1", expectedEpoch = 1L)

        // Wait until the newer fetch applies freshRec.
        val deadline = System.currentTimeMillis() + 3000L
        while (
            (state.value.items[1] as TimelineItem.Chat).stats?.telemetry?.modelId != "fresh-model" &&
            System.currentTimeMillis() < deadline
        ) {
            kotlinx.coroutines.delay(15L)
        }
        assertEquals("fresh-model", (state.value.items[1] as TimelineItem.Chat).stats?.telemetry?.modelId)

        // Now release the older fetch; sequence guard must discard staleRec.
        releaseFirstFetch.complete(Unit)
        firstFetchReturned.await()
        // Trigger a third fetch with identical freshRec to ensure all prior IO continuations have drained.
        coord.refreshQueueForSession("s-1", expectedEpoch = 1L)
        val drainDeadline = System.currentTimeMillis() + 3000L
        while (callCount.get() < 3 && System.currentTimeMillis() < drainDeadline) {
            kotlinx.coroutines.delay(15L)
        }
        assertEquals("fresh-model", (state.value.items[1] as TimelineItem.Chat).stats?.telemetry?.modelId)
    }

    @Test
    fun concurrentLiveTelemetryAndFetchBeforeSilentSnapshotAlignsBothTurnsCleanly() = runBlocking {
        val rec1 = TurnTelemetryUi(
            id = 10L,
            sessionId = "s-race",
            turnIndex = 1,
            modelId = "model-turn-1",
            durationMs = 1200L,
            outputTokens = 80L,
            isEstimated = false,
            activeTpsX10 = 400L,
        )
        val rec2 = TurnTelemetryUi(
            id = 20L,
            sessionId = "s-race",
            turnIndex = 2,
            modelId = "model-turn-2",
            durationMs = 2400L,
            outputTokens = 320L,
            isEstimated = false,
            activeTpsX10 = 720L,
        )
        val state = MutableStateFlow(
            RedstartUiState(
                url = "wss://host.ts.net/acp",
                activeHostId = "h1",
                sessionId = "s-race",
                items = listOf(
                    TimelineItem.Chat(id = "u1", sender = "You", body = "Q1"),
                    TimelineItem.Chat(
                        id = "a1",
                        sender = "Agent",
                        body = "A1",
                        stats = TurnStats(durationMs = 1200L, outputTokens = 80, telemetry = rec1),
                    ),
                ),
            ),
        )
        val snapshotEntered = CompletableDeferred<Unit>()
        val releaseSnapshot = CompletableDeferred<Unit>()
        val telemetryFetchCount = java.util.concurrent.atomic.AtomicInteger(0)

        val coord = SessionRefreshCoordinator(
            scope = this,
            state = state,
            clientProvider = { null },
            listSessionsFromClient = { emptyList() },
            promptQueueStore = PromptQueueStore(),
            searchIndex = SessionSearchIndex(ApplicationProvider.getApplicationContext()),
            silentSnapshotGate = SilentSnapshotGate(),
            callbacks = SessionRefreshCallbacks(
                currentEpoch = { 1L },
                hasActiveLocalPromptFor = { false },
                onTurnStateSynced = { _, _ -> },
            ),
            api = SessionRefreshApi(
                fetchQueue = { _, _, _ -> emptyList() },
                fetchTelemetry = { _, _, _ ->
                    telemetryFetchCount.incrementAndGet()
                    listOf(rec1, rec2)
                },
                fetchSnapshot = { _, _, _, _ ->
                    snapshotEntered.complete(Unit)
                    runBlocking { releaseSnapshot.await() }
                    SessionSnapshotUi(
                        sessionId = "s-race",
                        loadedFromAgent = false,
                        shortCircuited = true,
                        replaySeq = 2L,
                        items = listOf(
                            TimelineItem.Chat(id = "db-u1", sender = "You", body = "Q1"),
                            TimelineItem.Chat(id = "db-a1", sender = "Agent", body = "A1"),
                            TimelineItem.Chat(id = "db-u2", sender = "You", body = "Q2"),
                            TimelineItem.Chat(id = "db-a2", sender = "Agent", body = "A2"),
                        ),
                        plan = emptyList(),
                        configOptions = emptyList(),
                        activeTurn = null,
                    )
                },
            ),
        )

        // Start silent snapshot fetch (blocked until released), simulating remote Turn 2 finish.
        coord.refreshCurrentSessionSnapshotSilently(expectedEpoch = 1L)
        snapshotEntered.await()

        // Live WS turn_telemetry for Turn 2 arrives BEFORE snapshot returns [Q1, A1, Q2, A2].
        coord.applyLiveTurnTelemetry(
            epoch = 1L,
            params = JSONObject(
                """
                {
                  "sessionId": "s-race",
                  "telemetry": {
                    "id": 20,
                    "session_id": "s-race",
                    "turn_index": 2,
                    "model_id": "model-turn-2",
                    "duration_ms": 2400,
                    "output_tokens": 320,
                    "is_estimated": false,
                    "active_tps_x10": 720
                  }
                }
                """.trimIndent(),
            ),
        )
        // A1 must NOT be clobbered with Turn 2's telemetry.
        assertEquals("model-turn-1", (state.value.items[1] as TimelineItem.Chat).stats?.telemetry?.modelId)

        // Concurrent GET /telemetry returns [rec1, rec2] while timeline still only has [Q1, A1].
        coord.refreshQueueForSession("s-race", expectedEpoch = 1L)
        val fetchDeadline = System.currentTimeMillis() + 3000L
        while (telemetryFetchCount.get() < 1 && System.currentTimeMillis() < fetchDeadline) {
            kotlinx.coroutines.delay(15L)
        }
        assertEquals("model-turn-1", (state.value.items[1] as TimelineItem.Chat).stats?.telemetry?.modelId)

        // Now release GET /snapshot with [Q1, A1, Q2, A2]; cached [rec1, rec2] must align 1:1.
        releaseSnapshot.complete(Unit)
        val snapDeadline = System.currentTimeMillis() + 3000L
        while (
            (state.value.items.size < 4 ||
                (state.value.items[3] as? TimelineItem.Chat)?.stats?.telemetry?.modelId != "model-turn-2") &&
            System.currentTimeMillis() < snapDeadline
        ) {
            kotlinx.coroutines.delay(15L)
        }
        assertEquals(4, state.value.items.size)
        val a1 = state.value.items[1] as TimelineItem.Chat
        val a2 = state.value.items[3] as TimelineItem.Chat
        assertEquals("model-turn-1", a1.stats?.telemetry?.modelId)
        assertEquals(80, a1.stats?.outputTokens)
        assertEquals("model-turn-2", a2.stats?.telemetry?.modelId)
        assertEquals(320, a2.stats?.outputTokens)
    }

    @Test
    fun silentSnapshotAddingNewTurnWithoutCachedTelemetryTriggersRefreshInsteadOfTailShifting() = runBlocking {
        val rec1 = TurnTelemetryUi(
            id = 10L,
            sessionId = "s-snap-first",
            turnIndex = 1,
            modelId = "model-turn-1",
            durationMs = 1100L,
            outputTokens = 55L,
            isEstimated = false,
        )
        val rec2 = TurnTelemetryUi(
            id = 20L,
            sessionId = "s-snap-first",
            turnIndex = 2,
            modelId = "model-turn-2",
            durationMs = 1900L,
            outputTokens = 210L,
            isEstimated = false,
        )
        val state = MutableStateFlow(
            RedstartUiState(
                url = "wss://host.ts.net/acp",
                activeHostId = "h1",
                sessionId = "s-snap-first",
                items = listOf(
                    TimelineItem.Chat(id = "u1", sender = "You", body = "Q1"),
                    TimelineItem.Chat(id = "a1", sender = "Agent", body = "A1"),
                ),
            ),
        )
        val fetchCall = java.util.concurrent.atomic.AtomicInteger(0)
        val releaseSecondTelemetry = CompletableDeferred<Unit>()
        val secondTelemetryEntered = CompletableDeferred<Unit>()

        val coord = SessionRefreshCoordinator(
            scope = this,
            state = state,
            clientProvider = { null },
            listSessionsFromClient = { emptyList() },
            promptQueueStore = PromptQueueStore(),
            searchIndex = SessionSearchIndex(ApplicationProvider.getApplicationContext()),
            silentSnapshotGate = SilentSnapshotGate(),
            callbacks = SessionRefreshCallbacks(
                currentEpoch = { 1L },
                hasActiveLocalPromptFor = { false },
                onTurnStateSynced = { _, _ -> },
            ),
            api = SessionRefreshApi(
                fetchQueue = { _, _, _ -> emptyList() },
                fetchTelemetry = { _, _, _ ->
                    if (fetchCall.incrementAndGet() == 1) {
                        listOf(rec1)
                    } else {
                        secondTelemetryEntered.complete(Unit)
                        runBlocking { releaseSecondTelemetry.await() }
                        listOf(rec1, rec2)
                    }
                },
                fetchSnapshot = { _, _, _, _ ->
                    SessionSnapshotUi(
                        sessionId = "s-snap-first",
                        loadedFromAgent = false,
                        shortCircuited = true,
                        replaySeq = 3L,
                        items = listOf(
                            TimelineItem.Chat(id = "db-u1", sender = "You", body = "Q1"),
                            TimelineItem.Chat(id = "db-a1", sender = "Agent", body = "A1"),
                            TimelineItem.Chat(id = "db-u2", sender = "You", body = "Q2"),
                            TimelineItem.Chat(id = "db-a2", sender = "Agent", body = "A2"),
                        ),
                        plan = emptyList(),
                        configOptions = emptyList(),
                        activeTurn = null,
                    )
                },
            ),
        )

        // Seed Turn 1 telemetry in cache.
        coord.refreshQueueForSession("s-snap-first", expectedEpoch = 1L)
        val seedDeadline = System.currentTimeMillis() + 3000L
        while (
            (state.value.items[1] as TimelineItem.Chat).stats?.telemetry?.modelId != "model-turn-1" &&
            System.currentTimeMillis() < seedDeadline
        ) {
            kotlinx.coroutines.delay(15L)
        }
        assertEquals("model-turn-1", (state.value.items[1] as TimelineItem.Chat).stats?.telemetry?.modelId)

        // Snapshot delivers Turn 2 before rec2 arrives: A1 must keep rec1 (NOT shift to A2),
        // and coordinator must trigger a fresh telemetry fetch for Turn 2.
        coord.refreshCurrentSessionSnapshotSilently(expectedEpoch = 1L)
        secondTelemetryEntered.await()
        assertEquals(4, state.value.items.size)
        assertEquals("model-turn-1", (state.value.items[1] as TimelineItem.Chat).stats?.telemetry?.modelId)
        assertNull((state.value.items[3] as TimelineItem.Chat).stats?.telemetry)

        // Once the triggered telemetry fetch returns [rec1, rec2], both turns align cleanly.
        releaseSecondTelemetry.complete(Unit)
        val finalDeadline = System.currentTimeMillis() + 3000L
        while (
            (state.value.items[3] as TimelineItem.Chat).stats?.telemetry?.modelId != "model-turn-2" &&
            System.currentTimeMillis() < finalDeadline
        ) {
            kotlinx.coroutines.delay(15L)
        }
        assertEquals("model-turn-1", (state.value.items[1] as TimelineItem.Chat).stats?.telemetry?.modelId)
        assertEquals("model-turn-2", (state.value.items[3] as TimelineItem.Chat).stats?.telemetry?.modelId)
    }

    @Test
    fun mergeTurnTelemetryAnchorsOnEarlierSlotPreventingDuplicationAndAheadClobber() {
        val rec1 = TurnTelemetryUi(
            id = 10L,
            sessionId = "s-anchor",
            turnIndex = 1,
            modelId = "model-1",
            durationMs = 1000L,
            outputTokens = 100L,
            isEstimated = false,
        )
        val rec2 = rec1.copy(id = 20L, turnIndex = 2, modelId = "model-2", outputTokens = 200L)
        val rec3 = rec1.copy(id = 30L, turnIndex = 3, modelId = "model-3", outputTokens = 300L)

        val twoTurnItems = listOf(
            TimelineItem.Chat(id = "u1", sender = "You", body = "Q1"),
            TimelineItem.Chat(
                id = "a1",
                sender = "Agent",
                body = "A1",
                stats = TurnStats(durationMs = 1000L, outputTokens = 100, telemetry = rec1),
            ),
            TimelineItem.Chat(id = "u2", sender = "You", body = "Q2"),
            TimelineItem.Chat(id = "a2", sender = "Agent", body = "A2"),
        )

        // R4-1 (1): stale [rec1] must keep A1 -> rec1 and leave A2 null (never duplicate rec1 onto A2).
        val afterPartial = TurnTelemetryApi.mergeTurnTelemetryIntoTimeline(twoTurnItems, listOf(rec1))
        assertEquals("model-1", (afterPartial[1] as TimelineItem.Chat).stats?.telemetry?.modelId)
        assertNull((afterPartial[3] as TimelineItem.Chat).stats?.telemetry)

        // R4-1 (2): ahead-of-snapshot [rec1, rec2, rec3] must anchor on A1 and bind A2 -> rec2 (not rec3).
        val afterAhead = TurnTelemetryApi.mergeTurnTelemetryIntoTimeline(
            twoTurnItems,
            listOf(rec1, rec2, rec3),
        )
        assertEquals("model-1", (afterAhead[1] as TimelineItem.Chat).stats?.telemetry?.modelId)
        assertEquals("model-2", (afterAhead[3] as TimelineItem.Chat).stats?.telemetry?.modelId)

        // Sparse turnIndex gap after anchor: [rec1, rec3] binds A3 -> rec3 while leaving A2 null.
        val threeTurnItems = twoTurnItems + listOf(
            TimelineItem.Chat(id = "u3", sender = "You", body = "Q3"),
            TimelineItem.Chat(id = "a3", sender = "Agent", body = "A3"),
        )
        val afterGap = TurnTelemetryApi.mergeTurnTelemetryIntoTimeline(
            threeTurnItems,
            listOf(rec1, rec3),
        )
        assertEquals("model-1", (afterGap[1] as TimelineItem.Chat).stats?.telemetry?.modelId)
        assertNull((afterGap[3] as TimelineItem.Chat).stats?.telemetry)
        assertEquals("model-3", (afterGap[5] as TimelineItem.Chat).stats?.telemetry?.modelId)
    }

    @Test
    fun syncActiveTurnsActiveToIdleCatchUpFetchesTelemetryWithoutDuplicatingTurn1() = runBlocking {
        val rec1 = TurnTelemetryUi(
            id = 10L,
            sessionId = "s-active-idle",
            turnIndex = 1,
            modelId = "model-turn-1",
            durationMs = 1100L,
            outputTokens = 55L,
            isEstimated = false,
        )
        val rec2 = TurnTelemetryUi(
            id = 20L,
            sessionId = "s-active-idle",
            turnIndex = 2,
            modelId = "model-turn-2",
            durationMs = 1800L,
            outputTokens = 240L,
            isEstimated = false,
        )
        val state = MutableStateFlow(
            RedstartUiState(
                url = "wss://host.ts.net/acp",
                activeHostId = "h1",
                sessionId = "s-active-idle",
                isGenerating = true,
                activityLabel = "Responding…",
                items = listOf(
                    TimelineItem.Chat(id = "u1", sender = "You", body = "Q1"),
                    TimelineItem.Chat(
                        id = "a1",
                        sender = "Agent",
                        body = "A1",
                        stats = TurnStats(durationMs = 1100L, outputTokens = 55, telemetry = rec1),
                    ),
                    TimelineItem.Chat(id = "u2", sender = "You", body = "Q2"),
                    TimelineItem.Chat(id = "a2", sender = "Agent", body = "A2 partial"),
                ),
            ),
        )
        val secondTelemetryEntered = CompletableDeferred<Unit>()
        val releaseSecondTelemetry = CompletableDeferred<Unit>()
        val fetchCall = java.util.concurrent.atomic.AtomicInteger(0)

        val coord = SessionRefreshCoordinator(
            scope = this,
            state = state,
            clientProvider = { null },
            listSessionsFromClient = { emptyList() },
            promptQueueStore = PromptQueueStore(),
            searchIndex = SessionSearchIndex(ApplicationProvider.getApplicationContext()),
            silentSnapshotGate = SilentSnapshotGate(),
            callbacks = SessionRefreshCallbacks(
                currentEpoch = { 1L },
                hasActiveLocalPromptFor = { false },
                onTurnStateSynced = { _, _ -> },
            ),
            api = SessionRefreshApi(
                fetchQueue = { _, _, _ -> emptyList() },
                fetchActiveTurns = { _, _ -> emptyList() },
                fetchTelemetry = { _, _, _ ->
                    if (fetchCall.incrementAndGet() == 1) {
                        listOf(rec1)
                    } else {
                        secondTelemetryEntered.complete(Unit)
                        runBlocking { releaseSecondTelemetry.await() }
                        listOf(rec1, rec2)
                    }
                },
                fetchSnapshot = { _, _, _, _ ->
                    SessionSnapshotUi(
                        sessionId = "s-active-idle",
                        loadedFromAgent = false,
                        shortCircuited = true,
                        replaySeq = 5L,
                        items = listOf(
                            TimelineItem.Chat(id = "db-u1", sender = "You", body = "Q1"),
                            TimelineItem.Chat(id = "db-a1", sender = "Agent", body = "A1"),
                            TimelineItem.Chat(id = "db-u2", sender = "You", body = "Q2"),
                            TimelineItem.Chat(id = "db-a2", sender = "Agent", body = "A2 complete"),
                        ),
                        plan = emptyList(),
                        configOptions = emptyList(),
                        activeTurn = null,
                    )
                },
            ),
        )

        // Seed telemetryCache with [rec1].
        coord.refreshQueueForSession("s-active-idle", expectedEpoch = 1L)
        val seedDeadline = System.currentTimeMillis() + 3000L
        while (fetchCall.get() < 1 && System.currentTimeMillis() < seedDeadline) {
            kotlinx.coroutines.delay(15L)
        }

        // R4-AND-SYNC-02: syncActiveTurns transitions isGenerating true -> false before silent snapshot.
        coord.syncActiveTurns(expectedEpoch = 1L)
        secondTelemetryEntered.await()

        // While telemetry refresh is in flight, A1 keeps rec1 and A2 must remain null (not duplicated!).
        assertEquals("A2 complete", (state.value.items[3] as TimelineItem.Chat).body)
        assertEquals("model-turn-1", (state.value.items[1] as TimelineItem.Chat).stats?.telemetry?.modelId)
        assertNull((state.value.items[3] as TimelineItem.Chat).stats?.telemetry)

        // Once triggered /telemetry resolves with [rec1, rec2], both turns align cleanly.
        releaseSecondTelemetry.complete(Unit)
        val finalDeadline = System.currentTimeMillis() + 3000L
        while (
            (state.value.items[3] as TimelineItem.Chat).stats?.telemetry?.modelId != "model-turn-2" &&
            System.currentTimeMillis() < finalDeadline
        ) {
            kotlinx.coroutines.delay(15L)
        }
        assertEquals("model-turn-1", (state.value.items[1] as TimelineItem.Chat).stats?.telemetry?.modelId)
        assertEquals("model-turn-2", (state.value.items[3] as TimelineItem.Chat).stats?.telemetry?.modelId)
    }

    @Test
    fun silentSnapshotWithUnmatchedLocalTurn1AndPartialCacheRefreshesInsteadOfTailShifting() = runBlocking {
        val rec1 = TurnTelemetryUi(
            id = 10L,
            sessionId = "s-partial-cache",
            turnIndex = 1,
            modelId = "model-turn-1",
            durationMs = 1000L,
            outputTokens = 70L,
            isEstimated = false,
        )
        val rec2 = rec1.copy(id = 20L, turnIndex = 2, modelId = "model-turn-2", outputTokens = 190L)
        val state = MutableStateFlow(
            RedstartUiState(
                url = "wss://host.ts.net/acp",
                activeHostId = "h1",
                sessionId = "s-other",
                items = emptyList(),
            ),
        )
        val refreshEntered = CompletableDeferred<Unit>()
        val releaseRefresh = CompletableDeferred<Unit>()
        val fetchCall = java.util.concurrent.atomic.AtomicInteger(0)

        val coord = SessionRefreshCoordinator(
            scope = this,
            state = state,
            clientProvider = { null },
            listSessionsFromClient = { emptyList() },
            promptQueueStore = PromptQueueStore(),
            searchIndex = SessionSearchIndex(ApplicationProvider.getApplicationContext()),
            silentSnapshotGate = SilentSnapshotGate(),
            callbacks = SessionRefreshCallbacks(
                currentEpoch = { 1L },
                hasActiveLocalPromptFor = { false },
                onTurnStateSynced = { _, _ -> },
            ),
            api = SessionRefreshApi(
                fetchQueue = { _, _, _ -> emptyList() },
                fetchTelemetry = { _, _, _ ->
                    fetchCall.incrementAndGet()
                    refreshEntered.complete(Unit)
                    runBlocking { releaseRefresh.await() }
                    listOf(rec1, rec2)
                },
                fetchSnapshot = { _, _, _, _ ->
                    SessionSnapshotUi(
                        sessionId = "s-partial-cache",
                        loadedFromAgent = false,
                        shortCircuited = true,
                        replaySeq = 7L,
                        items = listOf(
                            TimelineItem.Chat(id = "db-u1", sender = "You", body = "Q1"),
                            TimelineItem.Chat(id = "db-a1", sender = "Agent", body = "A1"),
                            TimelineItem.Chat(id = "db-u2", sender = "You", body = "Q2"),
                            TimelineItem.Chat(id = "db-a2", sender = "Agent", body = "A2"),
                        ),
                        plan = emptyList(),
                        configOptions = emptyList(),
                        activeTurn = null,
                    )
                },
            ),
        )

        // Seed telemetryCache[s-partial-cache] = [rec1] while viewing s-other.
        coord.applyLiveTurnTelemetry(
            epoch = 1L,
            params = JSONObject(
                """
                {
                  "sessionId": "s-partial-cache",
                  "telemetry": {
                    "id": 10,
                    "session_id": "s-partial-cache",
                    "turn_index": 1,
                    "model_id": "model-turn-1",
                    "duration_ms": 1000,
                    "output_tokens": 70,
                    "is_estimated": false
                  }
                }
                """.trimIndent(),
            ),
        )

        // Switch to s-partial-cache whose cur.items loaded [Q1, A1(null)] (prevMatched == 0).
        state.value = state.value.copy(
            sessionId = "s-partial-cache",
            items = listOf(
                TimelineItem.Chat(id = "u1", sender = "You", body = "Q1"),
                TimelineItem.Chat(id = "a1", sender = "Agent", body = "A1"),
            ),
        )

        // R4-1 (3): silent snapshot adds Turn 2 -> must NOT tail-shift rec1 onto A2 and MUST fetch telemetry.
        coord.refreshCurrentSessionSnapshotSilently(expectedEpoch = 1L)
        refreshEntered.await()
        assertEquals(4, state.value.items.size)
        assertNull((state.value.items[3] as TimelineItem.Chat).stats?.telemetry)

        releaseRefresh.complete(Unit)
        val deadline = System.currentTimeMillis() + 3000L
        while (
            (state.value.items[3] as TimelineItem.Chat).stats?.telemetry?.modelId != "model-turn-2" &&
            System.currentTimeMillis() < deadline
        ) {
            kotlinx.coroutines.delay(15L)
        }
        assertEquals("model-turn-1", (state.value.items[1] as TimelineItem.Chat).stats?.telemetry?.modelId)
        assertEquals("model-turn-2", (state.value.items[3] as TimelineItem.Chat).stats?.telemetry?.modelId)
    }
}
