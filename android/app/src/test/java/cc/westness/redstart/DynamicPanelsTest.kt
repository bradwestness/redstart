package cc.westness.redstart

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import uniffi.redstart_core.CorePanelAction
import uniffi.redstart_core.CorePanelActionOutcome
import uniffi.redstart_core.CorePanelBlock
import uniffi.redstart_core.CorePanelChecklistItem
import uniffi.redstart_core.CoreRawNotification
import uniffi.redstart_core.CoreSessionPanel
import uniffi.redstart_core.coreClassifyRawNotification
import uniffi.redstart_core.coreNormalizeSparklinePoints
import uniffi.redstart_core.coreParseSessionPanelsJson
import java.io.File
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class DynamicPanelsTest {
    private fun loadFixture(name: String): JSONObject {
        val candidates = listOf(
            File("../../crates/redstart-protocol/tests/fixtures/$name"),
            File("../crates/redstart-protocol/tests/fixtures/$name"),
            File("crates/redstart-protocol/tests/fixtures/$name"),
        )
        val file = candidates.firstOrNull { it.isFile }
            ?: error("Could not locate fixture $name from ${File(".").absolutePath}")
        return JSONObject(file.readText())
    }

    @Test
    fun sparklineGoldenContractMatchesRustProtocol() {
        val fixture = loadFixture("dynamic_panels_golden.json")
        val cases = fixture.getJSONArray("sparkline_cases")
        for (i in 0 until cases.length()) {
            val c = cases.getJSONObject(i)
            val rawVals = c.getJSONArray("values")
            val values = (0 until rawVals.length()).map { rawVals.getDouble(it) }
            val expected = c.getJSONArray("expected")
            val actual = coreNormalizeSparklinePoints(values)
            assertEquals("case ${c.getString("name")}", expected.length(), actual.size)
            for (j in actual.indices) {
                val expPt = expected.getJSONObject(j)
                assertEquals(expPt.getDouble("x"), actual[j].x, 1e-9)
                assertEquals(expPt.getDouble("y"), actual[j].y, 1e-9)
            }
        }
    }

    @Test
    fun parsesSessionPanelsAndAppliesOptimisticChecklistToggle() {
        val raw = """
            {
              "session_id": "s-42",
              "count": 1,
              "panels": [
                {
                  "session_id": "s-42",
                  "panel_id": "review-board",
                  "title": "PR Review",
                  "icon": "check_square",
                  "placement": "side",
                  "sort_order": 0,
                  "revision": 2,
                  "updated_at": 1700000000,
                  "live_binding": { "source": "git_status", "refresh_secs": 20 },
                  "blocks": [
                    {
                      "type": "checklist",
                      "id": "checks",
                      "title": "Security",
                      "notify_on_toggle": true,
                      "items": [
                        { "id": "c1", "label": "Auth checked", "checked": false, "tone": "warn" }
                      ]
                    }
                  ],
                  "live_blocks": []
                }
              ]
            }
        """.trimIndent()

        val parsed = coreParseSessionPanelsJson(raw)
        assertEquals(1, parsed.size)
        assertEquals("review-board", parsed[0].panelId)
        assertEquals("git_status", parsed[0].liveSource)
        assertEquals(20u, parsed[0].liveRefreshSecs)

        val toggled = DynamicPanelsCoordinator.applyOptimisticChecklist(
            panels = parsed,
            panelId = "review-board",
            checklistId = "checks",
            itemId = "c1",
            checked = true,
        )
        val block = toggled[0].blocks[0] as CorePanelBlock.Checklist
        assertTrue(block.items[0].checked)
        assertFalse((parsed[0].blocks[0] as CorePanelBlock.Checklist).items[0].checked)
    }

    @Test
    fun classifiesPanelsChangedNotificationViaSharedCore() {
        val frame = """
            {
              "jsonrpc": "2.0",
              "method": "redstart/phone_action",
              "params": {
                "action": "panels_changed",
                "session_id": "sess-9",
                "panel_id": "bench",
                "reason": "upserted"
              }
            }
        """.trimIndent()
        val classified = coreClassifyRawNotification(frame)
        assertTrue(classified is CoreRawNotification.PanelsChanged)
        val ev = classified as CoreRawNotification.PanelsChanged
        assertEquals("sess-9", ev.sessionId)
        assertEquals("bench", ev.panelId)
        assertEquals("upserted", ev.reason)
    }

    private fun awaitPredicate(timeoutMs: Long = 3_000L, predicate: () -> Boolean) {
        val deadline = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeoutMs)
        while (System.nanoTime() < deadline) {
            if (predicate()) return
            Thread.sleep(10)
        }
        assertTrue("Predicate not satisfied within ${timeoutMs}ms", predicate())
    }

    private fun samplePanel(
        sessionId: String,
        panelId: String,
        blocks: List<CorePanelBlock> = emptyList(),
    ): CoreSessionPanel = CoreSessionPanel(
        sessionId = sessionId,
        panelId = panelId,
        title = panelId,
        subtitle = null,
        icon = "layout_grid",
        placement = "side",
        sortOrder = 0,
        revision = 1u,
        updatedAt = 1_700_000_000L,
        liveSource = null,
        liveRefreshSecs = null,
        blocks = blocks,
        liveBlocks = emptyList(),
        liveError = null,
    )

    @Test
    fun refreshPanelsClearsStaleSessionPanelsAndDropsSupersededFetch() {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val epoch = AtomicLong(1L)
            val panelA = samplePanel("sess-A", "pA")
            val panelBStale = samplePanel("sess-B", "pB-stale")
            val panelBFresh = samplePanel("sess-B", "pB-fresh")
            val state = MutableStateFlow(
                RedstartUiState(url = "ws://127.0.0.1:8765/ws", sessionId = "sess-B", sessionPanels = listOf(panelA)),
            )
            val callNum = AtomicInteger(0)
            val nullFetchStarted = CountDownLatch(1)
            val firstStarted = CountDownLatch(1)
            val releaseFirst = CountDownLatch(1)
            val client = object : DynamicPanelsClient {
                override fun fetchSessionPanels(
                    wsUrl: String,
                    token: String?,
                    sessionId: String,
                    cwd: String?,
                ): List<CoreSessionPanel>? = when (callNum.incrementAndGet()) {
                    1 -> {
                        nullFetchStarted.countDown()
                        null
                    }
                    2 -> {
                        firstStarted.countDown()
                        releaseFirst.await(3, TimeUnit.SECONDS)
                        listOf(panelBStale)
                    }
                    else -> listOf(panelBFresh)
                }

                override fun toggleChecklist(
                    wsUrl: String,
                    token: String?,
                    sessionId: String,
                    panelId: String,
                    checklistId: String,
                    itemId: String,
                    checked: Boolean,
                    agentId: String?,
                    cwd: String?,
                ): CorePanelActionOutcome? = null

                override fun invokeAction(
                    wsUrl: String,
                    token: String?,
                    sessionId: String,
                    panelId: String,
                    actionId: String,
                    value: String?,
                    agentId: String?,
                    cwd: String?,
                ): CorePanelActionOutcome? = null

                override fun dismissPanel(wsUrl: String, token: String?, sessionId: String, panelId: String): Boolean = true
            }
            val coord = DynamicPanelsCoordinator(scope, state, epoch::get, onRefreshQueue = {}, client = client)

            // Failed fetch on sess-B still clears stale sess-A panels immediately.
            coord.refreshPanels()
            assertTrue(nullFetchStarted.await(3, TimeUnit.SECONDS))
            awaitPredicate { state.value.sessionPanels.isEmpty() }

            // Start slow fetch #1, supersede with fast fetch #2, then release #1.
            coord.refreshPanels()
            assertTrue(firstStarted.await(3, TimeUnit.SECONDS))
            coord.refreshPanels()
            awaitPredicate { state.value.sessionPanels.map { it.panelId } == listOf("pB-fresh") }
            releaseFirst.countDown()
            assertEquals(listOf("pB-fresh"), state.value.sessionPanels.map { it.panelId })

            // Host change resets and clears panels.
            coord.resetForHostChange()
            assertTrue(state.value.sessionPanels.isEmpty())
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun checklistFailureRevertsOnlyTargetItemAndPreservesConcurrentMutations() {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val epoch = AtomicLong(1L)
            val checklist = CorePanelBlock.Checklist(
                id = "cl",
                title = "Checks",
                notifyOnToggle = true,
                items = listOf(
                    CorePanelChecklistItem("a", "Item A", null, false, "neutral"),
                    CorePanelChecklistItem("b", "Item B", null, false, "neutral"),
                ),
            )
            val initialPanel = samplePanel("sess-1", "p1", listOf(checklist))
            val authoritativeAfter = samplePanel(
                "sess-1",
                "p1",
                listOf(
                    checklist.copy(
                        items = listOf(
                            CorePanelChecklistItem("a", "Item A", null, false, "neutral"),
                            CorePanelChecklistItem("b", "Item B", null, true, "neutral"),
                        ),
                    ),
                ),
            )
            val panel2 = samplePanel("sess-1", "p2")
            val state = MutableStateFlow(
                RedstartUiState(url = "ws://127.0.0.1:8765/ws", sessionId = "sess-1", sessionPanels = listOf(initialPanel)),
            )
            val aStarted = CountDownLatch(1)
            val releaseA = CountDownLatch(1)
            val bDone = CountDownLatch(1)
            val client = object : DynamicPanelsClient {
                override fun fetchSessionPanels(
                    wsUrl: String,
                    token: String?,
                    sessionId: String,
                    cwd: String?,
                ): List<CoreSessionPanel> = listOf(authoritativeAfter, panel2)

                override fun toggleChecklist(
                    wsUrl: String,
                    token: String?,
                    sessionId: String,
                    panelId: String,
                    checklistId: String,
                    itemId: String,
                    checked: Boolean,
                    agentId: String?,
                    cwd: String?,
                ): CorePanelActionOutcome? = if (itemId == "a") {
                    aStarted.countDown()
                    releaseA.await(3, TimeUnit.SECONDS)
                    CorePanelActionOutcome(false, "error", panelId, null, null, null, "Queue full")
                } else {
                    bDone.countDown()
                    CorePanelActionOutcome(true, "updated", panelId, 2u, null, null, null)
                }

                override fun invokeAction(
                    wsUrl: String,
                    token: String?,
                    sessionId: String,
                    panelId: String,
                    actionId: String,
                    value: String?,
                    agentId: String?,
                    cwd: String?,
                ): CorePanelActionOutcome? = null

                override fun dismissPanel(wsUrl: String, token: String?, sessionId: String, panelId: String): Boolean = true
            }
            val coord = DynamicPanelsCoordinator(scope, state, epoch::get, onRefreshQueue = {}, client = client)

            coord.toggleChecklistItem("p1", "cl", "a", true)
            assertTrue(aStarted.await(3, TimeUnit.SECONDS))
            coord.toggleChecklistItem("p1", "cl", "b", true)
            assertTrue(bDone.await(3, TimeUnit.SECONDS))

            releaseA.countDown()
            awaitPredicate {
                val panels = state.value.sessionPanels
                val cl = panels.firstOrNull { it.panelId == "p1" }?.blocks?.firstOrNull() as? CorePanelBlock.Checklist
                panels.map { it.panelId } == listOf("p1", "p2") &&
                    cl?.items?.firstOrNull { it.id == "a" }?.checked == false &&
                    cl.items.firstOrNull { it.id == "b" }?.checked == true
            }
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun invokeActionIgnoresCompletionAfterSessionSwitch() {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val epoch = AtomicLong(1L)
            val state = MutableStateFlow(
                RedstartUiState(url = "ws://127.0.0.1:8765/ws", sessionId = "sess-A"),
            )
            val refreshedQueues = CopyOnWriteArrayList<String>()
            val actionStarted = CountDownLatch(1)
            val releaseAction = CountDownLatch(1)
            val actionFinished = CountDownLatch(1)
            val client = object : DynamicPanelsClient {
                override fun fetchSessionPanels(wsUrl: String, token: String?, sessionId: String, cwd: String?) = null
                override fun toggleChecklist(
                    wsUrl: String,
                    token: String?,
                    sessionId: String,
                    panelId: String,
                    checklistId: String,
                    itemId: String,
                    checked: Boolean,
                    agentId: String?,
                    cwd: String?,
                ) = null

                override fun invokeAction(
                    wsUrl: String,
                    token: String?,
                    sessionId: String,
                    panelId: String,
                    actionId: String,
                    value: String?,
                    agentId: String?,
                    cwd: String?,
                ): CorePanelActionOutcome {
                    actionStarted.countDown()
                    releaseAction.await(3, TimeUnit.SECONDS)
                    return CorePanelActionOutcome(true, "enqueued", panelId, null, "run", null, null).also {
                        actionFinished.countDown()
                    }
                }

                override fun dismissPanel(wsUrl: String, token: String?, sessionId: String, panelId: String) = true
            }
            val coord = DynamicPanelsCoordinator(
                scope = scope,
                state = state,
                currentEpoch = epoch::get,
                onRefreshQueue = { refreshedQueues.add(it) },
                client = client,
            )

            coord.invokeAction("p1", "rerun")
            assertTrue(actionStarted.await(3, TimeUnit.SECONDS))
            state.update { it.copy(sessionId = "sess-B") }
            releaseAction.countDown()
            assertTrue(actionFinished.await(3, TimeUnit.SECONDS))
            assertNull(state.value.bannerMessage)
            assertTrue(refreshedQueues.isEmpty())
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun pendingConfirmInvalidatesWhenPanelActionOrSessionDisappears() {
        val action = CorePanelAction(
            id = "deploy",
            label = "Deploy",
            kind = "button",
            tone = "warn",
            placeholder = null,
            defaultValue = null,
            submitLabel = null,
            confirmPrompt = "Deploy now?",
            suggestCommand = null,
            options = emptyList(),
        )
        val panel = samplePanel("sess-1", "ops", listOf(CorePanelBlock.Actions("Ops", listOf(action))))
        val pending = PendingPanelActionConfirm("sess-1", "ops", "deploy", "Deploy now?", null)

        assertTrue(isPendingConfirmValid(pending, listOf(panel)))
        assertFalse(isPendingConfirmValid(pending, emptyList()))
        assertFalse(isPendingConfirmValid(pending, listOf(panel.copy(sessionId = "sess-2"))))
        assertFalse(isPendingConfirmValid(pending, listOf(panel.copy(blocks = emptyList()))))
    }
}
