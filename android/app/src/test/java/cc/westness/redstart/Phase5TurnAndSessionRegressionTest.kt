package cc.westness.redstart

import android.app.Application
import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.PlanStep
import uniffi.redstart_core.PromptResourceAttachment
import uniffi.redstart_core.RedstartEvent
import java.math.BigInteger
import java.util.Base64
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Phase5TurnAndSessionRegressionTest {

    // --- P5-1: Raw JSON-RPC permission IDs on snapshot hydration & silent refresh ---

    @Test
    fun parsePendingPermissionJsonAcceptsStringNegativeLargeIntAndRejectsFloat() {
        val strPerm = ElicitationReplyHelper.parsePendingPermissionJson(
            JSONObject(
                """{"id":"perm-str-1","params":{"toolCall":{"title":"Run tests"},"options":[{"optionId":"allow_once","name":"Allow","kind":"allow_once"}]}}""",
            ),
        )
        assertNotNull(strPerm)
        assertEquals("\"perm-str-1\"", strPerm!!.rawRequestIdJson)
        assertNotEquals(0uL, strPerm.requestId)
        assertEquals(
            strPerm.requestId,
            ElicitationReplyHelper.parsePendingPermissionJson(
                JSONObject("""{"id":"perm-str-1","params":{"toolCall":{"title":"Run tests"},"options":[]}}"""),
            )?.requestId,
        )

        val negPerm = ElicitationReplyHelper.parsePendingPermissionJson(
            JSONObject("""{"id":-7,"params":{"toolCall":{"title":"Delete?"},"options":[]}}"""),
        )
        assertNotNull(negPerm)
        assertEquals("-7", negPerm!!.rawRequestIdJson)
        assertNotEquals(0uL, negPerm.requestId)

        val bigObj = JSONObject().apply {
            put("id", BigInteger("18446744073709551615"))
            put("params", JSONObject().put("toolCall", JSONObject().put("title", "Big ID")))
        }
        val bigPerm = ElicitationReplyHelper.parsePendingPermissionJson(bigObj)
        assertNotNull(bigPerm)
        assertEquals("18446744073709551615", bigPerm!!.rawRequestIdJson)
        assertNotEquals(0uL, bigPerm.requestId)

        val floatPerm = ElicitationReplyHelper.parsePendingPermissionJson(
            JSONObject("""{"id":1.5,"params":{"toolCall":{"title":"Float"},"options":[]}}"""),
        )
        assertNull(floatPerm)
    }

    @Test
    fun interactiveResolutionAndForegroundSyncKeyPermissionsOnCanonicalRawIdJson() {
        val numeric42 = TimelineItem.Permission(
            id = "p-42",
            requestId = 42uL,
            title = "Numeric 42",
            options = emptyList(),
            rawRequestIdJson = "42",
        )
        val string42 = TimelineItem.Permission(
            id = "p-str-42",
            requestId = 0x8000_0000_0000_0042uL,
            title = "String 42",
            options = emptyList(),
            rawRequestIdJson = "\"42\"",
        )
        val list = mutableListOf<TimelineItem>(numeric42, string42)

        // Resolving string "\"42\"" MUST NOT resolve numeric 42!
        assertTrue(ElicitationReplyHelper.markInteractiveResolvedInList(list, "permission", "\"42\""))
        assertNull((list[0] as TimelineItem.Permission).resolvedLabel)
        assertEquals("Answered", (list[1] as TimelineItem.Permission).resolvedLabel)

        // Silent refresh preserves locally resolved label across differing synthetic requestIds via rawRequestIdJson.
        val liveResolved = TimelineItem.Permission(
            id = "p-live",
            requestId = 0x4000_0000_0000_0001uL,
            title = "Run cargo",
            options = emptyList(),
            resolvedLabel = "Approved",
            rawRequestIdJson = "\"perm-abc\"",
        )
        val snapSameRawId = TimelineItem.Permission(
            id = "p-snap",
            requestId = 0x8000_0000_0000_0099uL,
            title = "Run cargo",
            options = emptyList(),
            resolvedLabel = null,
            rawRequestIdJson = "\"perm-abc\"",
        )
        val cur = RedstartUiState(
            sessionId = "s-1",
            items = listOf(TimelineItem.Chat("u-1", "You", "go"), liveResolved),
        )
        val snap = SessionSnapshotUi(
            sessionId = "s-1",
            loadedFromAgent = false,
            shortCircuited = true,
            replaySeq = 2L,
            items = listOf(
                TimelineItem.Chat("u-1", "You", "go"),
                TimelineItem.Chat("a-1", "Agent", "running"),
                snapSameRawId,
            ),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = ActiveTurnUi("agy", "s-1", "Working…", 1L),
        )
        val merged = SessionForegroundSync.applySilentSnapshot(cur, snap, hasLocalPrompt = false)
        val perm = merged.items.filterIsInstance<TimelineItem.Permission>().single()
        assertEquals("Approved", perm.resolvedLabel)
        assertEquals("\"perm-abc\"", perm.rawRequestIdJson)
    }

    // --- P5-2 & P5-3: Open interactive cancellation & active local prompt turn-finish guards ---

    @Test
    fun turnFinishCompletedStatsAndReconcileCancelOpenInteractiveItems() {
        val openPerm = TimelineItem.Permission("p-1", 1uL, "Approve?", emptyList())
        val resolvedPerm = TimelineItem.Permission("p-2", 2uL, "Already?", emptyList(), resolvedLabel = "Approved")
        val openElicit = TimelineItem.Elicitation("el-1", "\"e-1\"", "form", "Input?")
        val state = RedstartUiState(
            sessionId = "s-1",
            isGenerating = true,
            activityLabel = "Waiting for input…",
            activeTurns = mapOf("s-1" to ActiveTurnUi("agy", "s-1", "Working…", 1L)),
            planSteps = listOf(PlanStep("Step 1", "in_progress")),
            items = listOf(
                TimelineItem.Chat("u-1", "You", "go"),
                TimelineItem.Chat("a-1", "Agent", "working"),
                openPerm,
                resolvedPerm,
                openElicit,
            ),
        )

        val finished = SessionHistoryReconciler.applyTurnFinished(state, "cancelled")
        assertFalse(finished.isGenerating)
        assertNull(finished.activityLabel)
        assertFalse(finished.activeTurns.containsKey("s-1"))
        assertEquals("Cancelled", (finished.items[2] as TimelineItem.Permission).resolvedLabel)
        assertEquals("Approved", (finished.items[3] as TimelineItem.Permission).resolvedLabel)
        assertEquals("Cancelled", (finished.items[4] as TimelineItem.Elicitation).resolvedLabel)
        assertEquals("cancelled", finished.planSteps[0].status)

        val completed = SessionHistoryReconciler.applyCompletedStats(
            state,
            TurnStats(durationMs = 500L, outputTokens = 20),
            computedThoughtMs = null,
            stopReason = "end_turn",
        )
        assertFalse(completed.isGenerating)
        assertEquals("Cancelled", (completed.items[2] as TimelineItem.Permission).resolvedLabel)
        assertEquals("Approved", (completed.items[3] as TimelineItem.Permission).resolvedLabel)
        assertEquals("Cancelled", (completed.items[4] as TimelineItem.Elicitation).resolvedLabel)
        assertEquals("completed", completed.planSteps[0].status)
        assertEquals(state.hapticEventSeq + 1, completed.hapticEventSeq)

        val reconciled = SessionHistoryReconciler.reconcile(
            replayed = listOf(openPerm, resolvedPerm, openElicit),
            persisted = SessionHistoryUi("s-1", emptyList(), null, activeTurn = null),
        )
        assertEquals("Cancelled", (reconciled[0] as TimelineItem.Permission).resolvedLabel)
        assertEquals("Approved", (reconciled[1] as TimelineItem.Permission).resolvedLabel)
        assertEquals("Cancelled", (reconciled[2] as TimelineItem.Elicitation).resolvedLabel)
    }

    @Test
    fun handleTurnFinishedAndRemoteTurnFinishedSkipTeardownWhenLocalPromptActive() {
        val context = ApplicationProvider.getApplicationContext<Application>()
        val vm = RedstartViewModel(context)
        try {
            val epoch = vm.rt.connectionEpoch.get()
            val liveJob = Job()
            vm.rt.activePromptJob = liveJob
            vm.rt.activePromptOwner.set(ActivePromptOwner(turnGen = vm.rt.turnGeneration.get(), sessionId = "sess-local"))
            vm.rt.state.value = RedstartUiState(
                sessionId = "sess-local",
                isConnected = true,
                isGenerating = true,
                activityLabel = "Thinking…",
                items = listOf(TimelineItem.Chat("u-1", "You", "Hi")),
            )

            // Both RedstartEvent.TurnFinished and raw redstart/phone_action turn_finished must skip teardown.
            vm.eventCoordinator.handleEvent(epoch, RedstartEvent.TurnFinished("sess-local", "end_turn"))
            vm.eventCoordinator.handleEvent(
                epoch,
                RedstartEvent.RawNotification(
                    """{"jsonrpc":"2.0","method":"redstart/phone_action","params":{"action":"turn_finished","sessionId":"sess-local","stopReason":"end_turn"}}""",
                ),
            )
            shadowOf(Looper.getMainLooper()).idle()

            assertTrue(vm.state.value.isGenerating)
            assertEquals("Thinking…", vm.state.value.activityLabel)
            liveJob.cancel()
        } finally {
            vm.rt.state.value = RedstartUiState()
        }
    }

    // --- P5-4: Live turn telemetry must not misbind onto streaming Turn N+1 ---

    @Test
    fun applyLiveTurnTelemetryRespectsIsGeneratingAndDoesNotMisbindToStreamingTurn() = runBlocking {
        val t1 = TurnTelemetryUi(
            id = 10L,
            sessionId = "s-stream",
            turnIndex = 1,
            modelId = "model-turn-1",
            durationMs = 1100L,
            outputTokens = 120L,
            isEstimated = false,
        )
        val itemsWithStreamingTurn2 = listOf(
            TimelineItem.Chat(id = "u1", sender = "You", body = "Q1"),
            TimelineItem.Chat(id = "a1", sender = "Agent", body = "A1 complete"),
            TimelineItem.Chat(id = "u2", sender = "You", body = "Q2"),
            TimelineItem.Chat(id = "a2", sender = "Agent", body = "Streaming partial..."),
        )

        // Direct TurnTelemetryApi.applyLiveTurnTelemetry with isGenerating = true targets Turn 1, not streaming Turn 2.
        val direct = TurnTelemetryApi.applyLiveTurnTelemetry(itemsWithStreamingTurn2, t1, isGenerating = true)
        assertEquals("model-turn-1", (direct[1] as TimelineItem.Chat).stats?.telemetry?.modelId)
        assertNull((direct[3] as TimelineItem.Chat).stats?.telemetry)

        // SessionRefreshCoordinator.applyLiveTurnTelemetry while cur.isGenerating == true binds Turn 1, not Turn 2.
        val state = MutableStateFlow(
            RedstartUiState(
                url = "wss://host.ts.net/acp",
                activeHostId = "h1",
                sessionId = "s-stream",
                isGenerating = true,
                items = itemsWithStreamingTurn2,
            ),
        )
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
        )
        coord.applyLiveTurnTelemetry(
            epoch = 1L,
            params = JSONObject(
                """{"sessionId":"s-stream","telemetry":{"id":10,"session_id":"s-stream","turn_index":1,"model_id":"model-turn-1","duration_ms":1100,"output_tokens":120,"is_estimated":false}}""",
            ),
        )
        assertEquals("model-turn-1", (state.value.items[1] as TimelineItem.Chat).stats?.telemetry?.modelId)
        assertNull((state.value.items[3] as TimelineItem.Chat).stats?.telemetry)
    }

    // --- P5-5: SessionHostApi.parseSnapshotUsage handles raw ACP usage_update & _meta.usage ---

    @Test
    fun parseSnapshotUsageHandlesRawAcpUsageUpdateAndMetaUsage() {
        val usageUpdateSnap = SessionHostApi.parseSnapshotJson(
            JSONObject(
                """
                {
                  "session_id": "s-u1",
                  "loaded_from_agent": true,
                  "short_circuited": false,
                  "replay_seq": 3,
                  "items": [],
                  "usage": {
                    "sessionUpdate": "usage_update",
                    "used": 53000,
                    "size": 1048576,
                    "cost": { "amount": 0.042, "currency": "USD" },
                    "_meta": {
                      "_claude/rateLimit": {
                        "rateLimitType": "five_hour",
                        "status": "allowed",
                        "usedPercent": 42,
                        "resetsAt": "2026-12-04T19:00:00Z"
                      }
                    }
                  }
                }
                """.trimIndent(),
            ),
            "s-u1",
        )
        val u1 = usageUpdateSnap.usage
        assertNotNull(u1)
        assertEquals(53_000uL, u1!!.usedTokens)
        assertEquals(1_048_576uL, u1.maxTokens)
        assertEquals(0.042, u1.costAmount!!, 1e-9)
        assertEquals("USD", u1.costCurrency)
        assertEquals("five_hour", u1.rateLimitLabel)
        assertEquals("allowed", u1.rateLimitStatus)
        assertEquals(0.42, u1.rateLimitUtilization!!, 1e-9)
        assertEquals("2026-12-04T19:00:00Z", u1.rateLimitResetsAt)

        val metaUsageSnap = SessionHostApi.parseSnapshotJson(
            JSONObject(
                """
                {
                  "session_id": "s-u2",
                  "items": [],
                  "usage": {
                    "inputTokens": 1200,
                    "outputTokens": 350,
                    "totalTokens": 1550,
                    "contextWindow": 200000,
                    "reasoningTokens": 80,
                    "cachedReadTokens": 900
                  }
                }
                """.trimIndent(),
            ),
            "s-u2",
        )
        val u2 = metaUsageSnap.usage
        assertNotNull(u2)
        assertEquals(1_550uL, u2!!.usedTokens)
        assertEquals(200_000uL, u2.maxTokens)
        assertEquals(1_200uL, u2.inputTokens)
        assertEquals(350uL, u2.outputTokens)
        assertEquals(80uL, u2.thoughtTokens)
        assertEquals(900uL, u2.cachedReadTokens)
    }

    // --- P5-6: PromptQueueApi resource_link encoding & full DELETE restore ---

    @Test
    fun promptQueueApiEncodesResourceLinksAndParsesFullTakenPrompt() {
        val req = EnqueuePromptPayload(
            sessionId = "s-1",
            agentId = "claude",
            cwd = "/repo",
            text = "Inspect both files",
            images = emptyList(),
            resources = listOf(
                PromptResourceAttachment(uri = "file:///a.kt", name = "a.kt", mimeType = "text/plain", text = "fun a() {}"),
                PromptResourceAttachment(uri = "file:///b.kt", name = "b.kt", mimeType = "text/plain", text = null),
            ),
            audioClip = null,
        )
        val blocks = PromptQueueApi.buildPromptBlocksJson(req)
        assertEquals(3, blocks.length())
        assertEquals("resource", blocks.getJSONObject(0).getString("type"))
        assertEquals("fun a() {}", blocks.getJSONObject(0).getJSONObject("resource").getString("text"))
        assertEquals("resource_link", blocks.getJSONObject(1).getString("type"))
        assertEquals("file:///b.kt", blocks.getJSONObject(1).getString("uri"))
        assertEquals("b.kt", blocks.getJSONObject(1).getString("name"))
        assertFalse(blocks.getJSONObject(1).has("resource"))

        val imgB64 = Base64.getEncoder().encodeToString(byteArrayOf(1, 2, 3, 4))
        val deleteResp = JSONObject().apply {
            put("id", "q-1")
            put("text", "Full untruncated prompt body")
            put(
                "blocks_json",
                """[{"type":"image","mimeType":"image/png","data":"$imgB64"},{"type":"resource_link","uri":"file:///b.kt","name":"b.kt"},{"type":"resource","resource":{"uri":"file:///a.kt","text":"fun a() {}"}}]""",
            )
        }.toString()
        val parsed = PromptQueueApi.parseTakenQueuedPromptJson(deleteResp)
        assertNotNull(parsed)
        assertEquals("Full untruncated prompt body", parsed!!.text)
        assertEquals(1, parsed.images.size)
        assertEquals("image/png", parsed.images[0].mimeType)
        assertEquals(4, parsed.images[0].previewBytes.size)
        assertEquals(2, parsed.resources.size)
        assertNull(parsed.resources[0].text)
        assertEquals("b.kt", parsed.resources[0].name)
        assertEquals("fun a() {}", parsed.resources[1].text)
    }

    // --- P5-7: Draft preservation across non-transient prompt errors, off-session queue failure & connect-in-flight ---

    @Test
    fun draftRestoreReducersPreserveNewerEditsAndAttachmentsOnErrorsAndQueueFailure() {
        val imgOld = PendingImageAttachment("img-old", "image/jpeg", "YQ==", byteArrayOf(1), "old.jpg")
        val imgNew = PendingImageAttachment("img-new", "image/jpeg", "Yg==", byteArrayOf(2), "new.jpg")
        val resOld = PromptResourceAttachment("file:///old.kt", "old.kt", null, null)
        val resNew = PromptResourceAttachment("file:///new.kt", "new.kt", null, null)

        val active = RedstartUiState(
            sessionId = "s-1",
            composerDraft = "new typing",
            pendingImages = listOf(imgNew),
            pendingResources = listOf(resNew),
        )
        val afterNonTransient = DraftRestoreReducers.applyPromptErrorToState(
            current = active,
            sessionId = "s-1",
            msgId = "u-1",
            errId = "e-1",
            errorMessage = "Not connected to server",
            isTransientBusy = false,
            restoreDraft = true,
            trimmed = "failed prompt",
            imagesToSend = listOf(imgOld),
            resourcesToSend = listOf(resOld),
        )
        assertEquals("failed prompt\n\nnew typing", afterNonTransient.composerDraft)
        assertEquals(listOf("img-old", "img-new"), afterNonTransient.pendingImages.map { it.id })
        assertEquals(listOf("file:///old.kt", "file:///new.kt"), afterNonTransient.pendingResources.map { it.uri })
        assertTrue(afterNonTransient.items.any { it is TimelineItem.Chat && it.sender == "Error" })

        // Off-session queue failure surfaces a banner instead of silently dropping!
        val switched = RedstartUiState(sessionId = "s-2", composerDraft = "session 2 draft")
        val offSessionFail = SessionLifecycleReducers.applyEnqueuePromptFailed(
            current = switched,
            sessionId = "s-1",
            remainingQueue = emptyList(),
            trimmed = "lost followup",
            imagesToSend = listOf(imgOld),
            resourcesToSend = listOf(resOld),
        )
        assertEquals("session 2 draft", offSessionFail.composerDraft)
        assertTrue(offSessionFail.bannerMessage?.contains("draft saved") == true)

        // SessionDraftStore.mergeDraft saves off-session attachments & merges text.
        val store = SessionDraftStore()
        store.mergeDraft("h-1", "s-1", "lost followup", listOf(imgOld), listOf(resOld))
        val saved = store.get("h-1", "s-1")
        assertEquals("lost followup", saved.text)
        assertEquals(1, saved.images.size)
        assertEquals(1, saved.resources.size)
    }

    @Test
    fun composerElicitationReplyDoesNotClearDraftWhenConnectInFlight() {
        val context = ApplicationProvider.getApplicationContext<Application>()
        val vm = RedstartViewModel(context)
        try {
            val epoch = vm.rt.connectionEpoch.get()
            vm.rt.pendingConnectActions.markConnectStarted(epoch, clearPending = false)
            vm.rt.state.value = RedstartUiState(
                sessionId = "s-1",
                isConnected = true,
                composerDraft = "my detailed answer",
            )
            val handled = vm.promptTurns.interactive.handleComposerElicitationReply(
                sessionId = "s-1",
                reply = ComposerQuestionReply.ElicitationAnswer("\"el-1\"", """{"answer":"my detailed answer"}"""),
                clearComposerDraft = true,
            )
            assertFalse(handled)
            assertEquals("my detailed answer", vm.state.value.composerDraft)
            vm.rt.pendingConnectActions.finishConnectWithoutDrain(epoch)
        } finally {
            vm.rt.state.value = RedstartUiState()
        }
    }

    // --- P5-8: Fresh session reset clears leaked usage/plan/draft/queue state ---

    @Test
    fun resetForFreshSessionClearsAllPriorSessionState() {
        val dirty = RedstartUiState(
            sessionId = "s-old",
            cwd = "/old",
            items = listOf(TimelineItem.Chat("u-1", "You", "old")),
            isLoadingSession = true,
            isGenerating = true,
            activityLabel = "Working…",
            composerDraft = "old draft",
            pendingImages = listOf(PendingImageAttachment("i1", "image/jpeg", "AA==", byteArrayOf(0), "a.jpg")),
            pendingResources = listOf(PromptResourceAttachment("file:///x", null, null, null)),
            queuedPrompts = listOf(QueuedFollowUp("q-1", "queued")),
            planSteps = listOf(PlanStep("Step", "in_progress")),
            usedTokens = 5000uL,
            maxTokens = 100000uL,
            sessionCostAmount = 0.5,
            sessionCostCurrency = "USD",
            sessionUsage = SessionUsageUi(usedTokens = 5000uL, maxTokens = 100000uL),
        )
        val fresh = SessionHistoryReconciler.resetForFreshSession(dirty, "s-new", "/new", dirty.sessions, "Started a fresh session here")
        assertEquals("s-new", fresh.sessionId)
        assertEquals("/new", fresh.cwd)
        assertTrue(fresh.items.isEmpty())
        assertFalse(fresh.isLoadingSession)
        assertFalse(fresh.isGenerating)
        assertNull(fresh.activityLabel)
        assertEquals("", fresh.composerDraft)
        assertTrue(fresh.pendingImages.isEmpty())
        assertTrue(fresh.pendingResources.isEmpty())
        assertTrue(fresh.queuedPrompts.isEmpty())
        assertTrue(fresh.planSteps.isEmpty())
        assertNull(fresh.usedTokens)
        assertNull(fresh.maxTokens)
        assertNull(fresh.sessionUsage)
        assertEquals("Started a fresh session here", fresh.bannerMessage)
    }

    // --- P5-9: Session handoff parses seed_prompt when seeded=false ---

    @Test
    fun parseHandoffResponseExtractsSeedPromptWhenUnseeded() {
        val res = SessionHandoffApi.parseHandoffResponse(
            """
            {
              "session_id": "sess-new",
              "agent_id": "claude",
              "agent_label": "Claude Code",
              "cwd": "/repos/redstart",
              "title": "Continue work",
              "handoff_parent_id": "sess-old",
              "seeded": false,
              "seed_prompt": "Please continue fixing the failing parser test."
            }
            """.trimIndent(),
        )
        assertNotNull(res)
        assertFalse(res!!.seeded)
        assertEquals("Please continue fixing the failing parser test.", res.seedPrompt)
    }

    // --- P5R2-2: HandsFreeVoiceElicitation.classifyPermission matches interactiveItemKey for non-u64 IDs ---

    @Test
    fun handsFreeVoiceClassifyPermissionUsesRawRequestIdJsonForStringNegativeAndLargeIds() {
        val opts = listOf(
            PermissionOption("allow_once", "Allow once", "allow_once"),
            PermissionOption("reject_once", "Deny", "reject_once"),
        )
        val stringPerm = TimelineItem.Permission(
            id = "p-str",
            requestId = 0x8000_0000_0000_0042uL,
            title = "Run unit tests",
            options = opts,
            rawRequestIdJson = "\"perm-str-1\"",
        )
        val negPerm = TimelineItem.Permission(
            id = "p-neg",
            requestId = 0x8000_0000_0000_0007uL,
            title = "Format source files",
            options = opts,
            rawRequestIdJson = "-7",
        )
        val bigPerm = TimelineItem.Permission(
            id = "p-big",
            requestId = 18446744073709551615uL,
            title = "Check status",
            options = opts,
            rawRequestIdJson = "18446744073709551615",
        )
        val sensitiveStringPerm = stringPerm.copy(id = "p-secret", title = "Read API secret token")

        for (perm in listOf(stringPerm, negPerm, bigPerm, sensitiveStringPerm)) {
            val expectedKey = HandsFreeVoiceElicitation.interactiveItemKey(perm)
            val plan = HandsFreeVoiceElicitation.classify(perm)
            assertNotNull(plan)
            assertEquals(expectedKey, plan!!.itemKey)
            assertEquals("p:${perm.rawRequestIdJson}", plan.itemKey)
        }
    }

    // --- P5R2-3: Long in-app handoff prefillDraft is never truncated to 4000 chars ---

    @Test
    fun sessionSwitchPreservesLongHandoffSeedPromptPastQuickReplyCap() {
        val context = ApplicationProvider.getApplicationContext<Application>()
        val vm = RedstartViewModel(context)
        try {
            val tail = "\n### Handoff Instruction\nContinue fixing the parser edge cases and add tests."
            val longSeedPrompt = "# Session Handoff\n" + "Context detail line for the next agent.\n".repeat(140) + tail
            assertTrue("Test seed prompt must exceed 5000 chars", longSeedPrompt.length > 5000)

            // External quick-reply sanitizer still enforces the 4000-char cap.
            val sanitizedQuickReply = NotificationQuickReply.sanitizeReplyText(longSeedPrompt)
            assertNotNull(sanitizedQuickReply)
            assertTrue(sanitizedQuickReply!!.length <= 4000)
            assertFalse(sanitizedQuickReply.contains("### Handoff Instruction"))

            // 1) Same-agent handoff via selectSessionById (switching sessions).
            vm.rt.state.value = RedstartUiState(
                url = "ws://127.0.0.1:9/acp/claude",
                activeHostId = "h-handoff",
                activeAgentId = "claude",
                sessionId = "sess-old",
                isConnected = true,
            )
            vm.selectSessionById("sess-same-agent", prefillDraft = longSeedPrompt, fallbackCwd = "/repo")
            val sameAgentDraft = vm.rt.draftStore.get("h-handoff", "sess-same-agent").text
            assertEquals(longSeedPrompt, sameAgentDraft)
            assertTrue(sameAgentDraft.endsWith(tail))
            assertTrue(sameAgentDraft.contains("### Handoff Instruction"))

            // 2) Already-active session via selectSessionById updates active composerDraft untruncated.
            vm.rt.state.value = RedstartUiState(
                url = "ws://127.0.0.1:9/acp/claude",
                activeHostId = "h-handoff",
                activeAgentId = "claude",
                sessionId = "sess-active",
                isConnected = true,
            )
            vm.selectSessionById("sess-active", prefillDraft = longSeedPrompt, fallbackCwd = "/repo")
            assertEquals(longSeedPrompt, vm.state.value.composerDraft)
            assertTrue(vm.state.value.composerDraft.contains("### Handoff Instruction"))

            // 3) Cross-agent handoff via selectAgent preserves full >5000-char seed_prompt.
            vm.rt.state.value = RedstartUiState(
                url = "ws://127.0.0.1:9/acp/claude",
                activeHostId = "h-handoff",
                activeAgentId = "claude",
                sessionId = "sess-old",
                isConnected = true,
            )
            val targetAgent = ServerAgentInfo(
                id = "codex",
                label = "Codex",
                command = "",
                running = true,
                wsPath = "/acp/codex",
            )
            vm.selectAgent(targetAgent, targetSessionId = "sess-cross-agent", targetCwd = "/repo", prefillDraft = longSeedPrompt)
            val crossAgentDraft = vm.rt.draftStore.get("h-handoff", "sess-cross-agent").text
            assertEquals(longSeedPrompt, crossAgentDraft)
            assertTrue(crossAgentDraft.endsWith(tail))
            assertTrue(crossAgentDraft.contains("### Handoff Instruction"))
        } finally {
            vm.rt.state.value = RedstartUiState()
            RedstartViewModel::class.java.getDeclaredMethod("onCleared").apply { isAccessible = true }.invoke(vm)
        }
    }

    // --- P5R2-4: Epoch bump during destructive queue edit or failed enqueue preserves draft & attachments ---

    @Test
    fun editQueuedPromptAndFailedEnqueuePreserveDraftAcrossConnectionEpochBump() {
        val context = ApplicationProvider.getApplicationContext<Application>()
        val imgB64 = Base64.getEncoder().encodeToString(byteArrayOf(7, 8, 9))
        val img = PendingImageAttachment("img-ep", "image/png", imgB64, byteArrayOf(7, 8, 9), "shot.png")
        val res = PromptResourceAttachment("file:///spec.md", "spec.md", "text/markdown", null)

        // Part A: Destructive DELETE /api/queue/{id} succeeds after connectionEpoch bumps.
        val editServer = ServerSocket(0, 4, InetAddress.getByName("127.0.0.1"))
        val editReqReceived = CountDownLatch(1)
        val editRelease = CountDownLatch(1)
        val deleteBody = JSONObject().apply {
            put("id", "q-epoch")
            put("text", "Recovered edited queued prompt")
            put(
                "blocks_json",
                """[{"type":"image","mimeType":"image/png","data":"$imgB64"},{"type":"resource_link","uri":"file:///spec.md","name":"spec.md"}]""",
            )
        }.toString()
        val editThread = Thread {
            runCatching {
                editServer.accept().use { sock ->
                    val reader = BufferedReader(InputStreamReader(sock.getInputStream()))
                    while (true) {
                        val line = reader.readLine() ?: break
                        if (line.isEmpty()) break
                    }
                    editReqReceived.countDown()
                    editRelease.await(5, TimeUnit.SECONDS)
                    val bodyBytes = deleteBody.toByteArray(Charsets.UTF_8)
                    val resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: ${bodyBytes.size}\r\nConnection: close\r\n\r\n"
                    sock.getOutputStream().write(resp.toByteArray(Charsets.UTF_8))
                    sock.getOutputStream().write(bodyBytes)
                    sock.getOutputStream().flush()
                }
            }
        }.apply { start() }

        // Part B: Enqueue POST /api/queue fails with 500 after connectionEpoch bumps.
        val enqServer = ServerSocket(0, 4, InetAddress.getByName("127.0.0.1"))
        val enqReqReceived = CountDownLatch(1)
        val enqRelease = CountDownLatch(1)
        val enqThread = Thread {
            runCatching {
                enqServer.accept().use { sock ->
                    val reader = BufferedReader(InputStreamReader(sock.getInputStream()))
                    while (true) {
                        val line = reader.readLine() ?: break
                        if (line.isEmpty()) break
                    }
                    enqReqReceived.countDown()
                    enqRelease.await(5, TimeUnit.SECONDS)
                    sock.getOutputStream().write(
                        "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".toByteArray(),
                    )
                    sock.getOutputStream().flush()
                }
            }
        }.apply { start() }

        val vm = RedstartViewModel(context)
        try {
            // Run Part A: editQueuedPrompt
            vm.rt.state.value = RedstartUiState(
                url = "ws://127.0.0.1:${editServer.localPort}/ws",
                activeHostId = "h-edit",
                sessionId = "sess-edit",
                isConnected = true,
            )
            vm.promptTurns.editQueuedPrompt("q-epoch")
            assertTrue("DELETE /api/queue/q-epoch must reach test server", editReqReceived.await(3, TimeUnit.SECONDS))
            vm.rt.connectionEpoch.incrementAndGet()
            editRelease.countDown()

            val editDeadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
            while (vm.rt.draftStore.get("h-edit", "sess-edit").text.isEmpty() && System.nanoTime() < editDeadline) {
                Thread.sleep(15)
            }
            val savedEdit = vm.rt.draftStore.get("h-edit", "sess-edit")
            assertEquals("Recovered edited queued prompt", savedEdit.text)
            assertEquals(1, savedEdit.images.size)
            assertEquals("image/png", savedEdit.images[0].mimeType)
            assertEquals(1, savedEdit.resources.size)
            assertEquals("file:///spec.md", savedEdit.resources[0].uri)
            assertEquals("", vm.state.value.composerDraft)

            // Run Part B: persistEnqueuedPromptAsync
            val enqState = RedstartUiState(
                url = "ws://127.0.0.1:${enqServer.localPort}/ws",
                activeHostId = "h-enq",
                sessionId = "sess-enq",
                isConnected = true,
                isGenerating = true,
            )
            vm.promptTurns.persistEnqueuedPromptAsync(
                s = enqState,
                sid = "sess-enq",
                entryId = "pending-epoch-fail",
                trimmed = "Queued prompt saved on stale reconnect failure",
                imagesToSend = listOf(img),
                resourcesToSend = listOf(res),
                audioClip = null,
                quickReply = null,
            )
            assertTrue("POST /api/queue must reach test server", enqReqReceived.await(3, TimeUnit.SECONDS))
            vm.rt.connectionEpoch.incrementAndGet()
            enqRelease.countDown()

            val enqDeadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
            while (vm.rt.draftStore.get("h-enq", "sess-enq").text.isEmpty() && System.nanoTime() < enqDeadline) {
                Thread.sleep(15)
            }
            val savedEnq = vm.rt.draftStore.get("h-enq", "sess-enq")
            assertEquals("Queued prompt saved on stale reconnect failure", savedEnq.text)
            assertEquals(listOf(img), savedEnq.images)
            assertEquals(listOf(res), savedEnq.resources)
        } finally {
            editRelease.countDown()
            enqRelease.countDown()
            runCatching { editServer.close() }
            runCatching { enqServer.close() }
            editThread.join(2_000)
            enqThread.join(2_000)
            vm.rt.state.value = RedstartUiState()
            RedstartViewModel::class.java.getDeclaredMethod("onCleared").apply { isAccessible = true }.invoke(vm)
        }
    }
}
