package cc.westness.redstart

import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import uniffi.redstart_core.SessionInfo
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

@RunWith(RobolectricTestRunner::class)
class SessionBadgesAndStripTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun parseCatalogJsonExtractsV2SessionMetaAndFormatsSubmeta() {
        val nowMs = 1_796_822_400_000L
        val raw = JSONObject(
            """
            {
              "agent_id": "omp",
              "sessions": [
                {
                  "session_id": "s-main",
                  "title": "SKILL: Backlog",
                  "cwd": "/repo",
                  "updated_at": ${(nowMs / 1000L) - 180L},
                  "pinned": false,
                  "archived": false,
                  "session_role": "main",
                  "live_state": "live_external",
                  "message_count": 22,
                  "revision_count": 3
                },
                {
                  "session_id": "s-fork",
                  "title": "Forked idea",
                  "cwd": "/repo",
                  "updated_at": ${(nowMs / 1000L) - 7200L},
                  "session_role": "fork",
                  "parent_session_id": "s-main"
                }
              ],
              "active_turns": []
            }
            """.trimIndent(),
        )
        val parsed = SessionHostApi.parseCatalogJson(raw)
        val mainMeta = parsed.sessionMeta["s-main"]!!
        assertEquals("main", mainMeta.sessionRole)
        assertEquals("live_external", mainMeta.liveState)
        assertEquals(22L, mainMeta.messageCount)
        assertEquals(3, mainMeta.revisionCount)
        assertEquals(
            listOf("3m ago", "3 rev", "22 msgs"),
            formatSessionSubmetaTokens(mainMeta, nowMs),
        )

        val forkMeta = parsed.sessionMeta["s-fork"]!!
        assertEquals("fork", forkMeta.sessionRole)
        assertEquals("s-main", forkMeta.parentSessionId)
        assertNull(forkMeta.liveState)
        assertEquals(
            listOf("2h ago", "fork"),
            formatSessionSubmetaTokens(forkMeta, nowMs),
        )
    }

    @Test
    fun sessionDrawerRowDisplaysLiveCliIndicatorAndSubmeta() {
        val nowSecs = (System.currentTimeMillis() / 1000L) - 120L
        composeRule.setContent {
            SessionDrawerRow(
                session = SessionInfo(id = "s-main", title = "SKILL: Backlog", cwd = "/repo"),
                isSelected = false,
                isPinned = false,
                isAwaitingAttention = false,
                activeTurn = null,
                catalogMeta = SessionCatalogMetaUi(
                    updatedAt = nowSecs,
                    sessionRole = "main",
                    liveState = "live_external",
                    revisionCount = 2,
                    messageCount = 15,
                ),
                snippet = null,
                worktrees = emptyList(),
                onSelect = {},
                onLongPress = {},
                onOpenActions = {},
                onCleanupWorktree = {},
            )
        }
        composeRule.onNodeWithText("SKILL: Backlog").assertIsDisplayed()
        composeRule.onNodeWithText("Live · CLI").assertIsDisplayed()
        composeRule.onNodeWithText("2m ago · 2 rev · 15 msgs").assertIsDisplayed()
    }

    @Test
    fun attentionStripBannerShowsOneTapDismissAndHidesRedundantOpenOnActiveSession() {
        val resolvedAction = AtomicReference<String?>(null)
        val inbox = AttentionInboxApi.parseInboxJson(
            JSONObject(
                """
                {
                  "counts": {
                    "total": 1,
                    "permissions": 0,
                    "elicitations": 0,
                    "interrupted_runs": 1,
                    "unread_turns": 0
                  },
                  "items": [
                    {
                      "id": "run:r-1",
                      "kind": "interrupted_run",
                      "priority": 2,
                      "agent_id": "agy",
                      "agent_label": "Antigravity",
                      "session_id": "s-current",
                      "session_title": "Product Roadmap",
                      "cwd": "/repo",
                      "summary": "Interrupted during deploy",
                      "status": "interrupted",
                      "created_at_ms": 1796600001000,
                      "interrupted_run": {
                        "run_id": "r-1",
                        "has_checkpoint": true
                      }
                    }
                  ]
                }
                """.trimIndent(),
            ),
        )
        composeRule.setContent {
            AttentionStripBanner(
                inbox = inbox,
                activeSessionId = "s-current",
                busyIds = emptySet(),
                onJump = {},
                onRespondPermission = { _, _, _ -> },
                onRespondElicitation = { _, _ -> },
                onDismissUnread = {},
                onOpenInbox = {},
                onResolveInterruptedRun = { _, action -> resolvedAction.set(action) },
            )
        }
        composeRule.onNodeWithText("Resume").assertIsDisplayed()
        composeRule.onNodeWithText("Rewind").assertIsDisplayed()
        composeRule.onNodeWithText("Dismiss").assertIsDisplayed()
        composeRule.onNodeWithText("Open").assertDoesNotExist()
        composeRule.onNodeWithText("Dismiss").performClick()
        assertEquals("cancel", resolvedAction.get())
    }

    @Test
    fun sameHostAgentSwitchClearsStaleSessionsAndCatalogMeta() {
        val initial = RedstartUiState(
            activeHostId = "host-1",
            url = "wss://host.ts.net/acp/agy",
            activeAgentId = "agy",
            sessions = listOf(SessionInfo(id = "s-agy", title = "Agy session", cwd = "/repo")),
            sessionCatalogMeta = mapOf(
                "s-agy" to SessionCatalogMetaUi(
                    updatedAt = 1_796_822_000L,
                    liveState = "live_external",
                    revisionCount = 2,
                ),
            ),
        )
        val switched = SessionLifecycleReducers.applyConnectStart(
            current = initial,
            trimmedUrl = "wss://host.ts.net/acp/omp",
            cwd = "/repo",
            token = null,
            hostName = "Host 1",
            isAutoReconnect = false,
            switchingTarget = true,
            switchingHost = false,
        )
        assertTrue(switched.sessions.isEmpty())
        assertTrue(switched.sessionCatalogMeta.isEmpty())
        assertEquals("omp", switched.activeAgentId)

        val reconnected = SessionLifecycleReducers.applyConnectStart(
            current = initial,
            trimmedUrl = "wss://host.ts.net/acp/agy",
            cwd = "/repo",
            token = null,
            hostName = "Host 1",
            isAutoReconnect = true,
            switchingTarget = false,
            switchingHost = false,
        )
        assertEquals(initial.sessions, reconnected.sessions)
        assertEquals(initial.sessionCatalogMeta, reconnected.sessionCatalogMeta)
    }

    @Test
    fun sessionRefreshFallbackToClientClearsStaleCatalogMeta() {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val state = MutableStateFlow(
                RedstartUiState(
                    activeHostId = "host-1",
                    url = "wss://host.ts.net/acp/omp",
                    activeAgentId = "omp",
                    sessions = listOf(SessionInfo(id = "s-old", title = "Old", cwd = "/repo")),
                    sessionCatalogMeta = mapOf(
                        "s-old" to SessionCatalogMetaUi(updatedAt = 1_796_822_000L, liveState = "live_external"),
                        "s-raw" to SessionCatalogMetaUi(updatedAt = 1_796_822_000L, liveState = "live_local"),
                    ),
                ),
            )
            val fallbackDone = CountDownLatch(1)
            val fakeClient = Any()
            val coordinator = SessionRefreshCoordinator(
                scope = scope,
                state = state,
                clientProvider = { fakeClient },
                listSessionsFromClient = {
                    val res = listOf(SessionInfo(id = "s-raw", title = "Raw WS", cwd = "/repo"))
                    fallbackDone.countDown()
                    res
                },
                promptQueueStore = PromptQueueStore(),
                searchIndex = SessionSearchIndex(RuntimeEnvironment.getApplication()),
                silentSnapshotGate = SilentSnapshotGate(),
                callbacks = SessionRefreshCallbacks(
                    currentEpoch = { 1L },
                    hasActiveLocalPromptFor = { false },
                    onTurnStateSynced = { _, _ -> },
                ),
                api = SessionRefreshApi(
                    fetchCatalog = { _, _, _ -> null },
                    fetchAgents = { _, _ -> null },
                ),
            )
            coordinator.refreshSessions(expectedEpoch = 1L)
            assertTrue(fallbackDone.await(5, TimeUnit.SECONDS))
            val deadline = System.currentTimeMillis() + 3_000L
            while (state.value.sessionCatalogMeta.isNotEmpty() && System.currentTimeMillis() < deadline) {
                Thread.sleep(10)
            }
            assertEquals(listOf("s-raw"), state.value.sessions.map { it.id })
            assertTrue(state.value.sessionCatalogMeta.isEmpty())
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun concurrentRefreshSessionsDropsStaleFallbackOverwritingEnrichedCatalog() {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val state = MutableStateFlow(
                RedstartUiState(
                    activeHostId = "host-1",
                    url = "wss://host.ts.net/acp/omp",
                    activeAgentId = "omp",
                    sessionId = "s-main",
                    cwd = "/repo",
                    sessions = listOf(SessionInfo(id = "s-main", title = "Main", cwd = "/repo")),
                ),
            )
            val catalogCallCount = AtomicInteger(0)
            val fallbackEntered = CountDownLatch(1)
            val releaseFallback = CountDownLatch(1)
            val fallbackDone = CountDownLatch(1)
            val fakeClient = Any()
            val enrichedCatalog = SessionCatalogUi(
                agentId = "omp",
                sessions = listOf(SessionInfo(id = "s-main", title = "Main (enriched)", cwd = "/repo")),
                pinnedIds = setOf("s-main"),
                archivedIds = emptySet(),
                activeTurns = emptyMap(),
                sessionMeta = mapOf(
                    "s-main" to SessionCatalogMetaUi(
                        updatedAt = 1_796_822_100L,
                        sessionRole = "main",
                        liveState = "live_external",
                        revisionCount = 3,
                        messageCount = 12,
                    ),
                ),
            )
            val coordinator = SessionRefreshCoordinator(
                scope = scope,
                state = state,
                clientProvider = { fakeClient },
                listSessionsFromClient = {
                    fallbackEntered.countDown()
                    releaseFallback.await(5, TimeUnit.SECONDS)
                    try {
                        // Raw unfiltered ACP list containing hidden subagent and folded revision sibling.
                        listOf(
                            SessionInfo(id = "s-main", title = "Main", cwd = "/repo"),
                            SessionInfo(id = "s-subagent", title = "Task subagent", cwd = "/repo"),
                            SessionInfo(id = "s-rev-old", title = "Old rewind", cwd = "/repo"),
                        )
                    } finally {
                        fallbackDone.countDown()
                    }
                },
                promptQueueStore = PromptQueueStore(),
                searchIndex = SessionSearchIndex(RuntimeEnvironment.getApplication()),
                silentSnapshotGate = SilentSnapshotGate(),
                callbacks = SessionRefreshCallbacks(
                    currentEpoch = { 1L },
                    hasActiveLocalPromptFor = { false },
                    onTurnStateSynced = { _, _ -> },
                ),
                api = SessionRefreshApi(
                    fetchCatalog = { _, _, _ ->
                        if (catalogCallCount.incrementAndGet() == 1) null else enrichedCatalog
                    },
                    fetchAgents = { _, _ -> null },
                ),
            )

            // First refresh hits null catalog and blocks in raw listSessionsFromClient fallback.
            coordinator.refreshSessions(expectedEpoch = 1L)
            assertTrue(fallbackEntered.await(5, TimeUnit.SECONDS))

            // Second refresh succeeds with the enriched /api/sessions catalog.
            coordinator.refreshSessions(expectedEpoch = 1L)
            val deadline = System.currentTimeMillis() + 3_000L
            while (state.value.sessionCatalogMeta["s-main"]?.revisionCount != 3 && System.currentTimeMillis() < deadline) {
                Thread.sleep(10)
            }
            assertEquals(listOf("s-main"), state.value.sessions.map { it.id })
            assertEquals(3, state.value.sessionCatalogMeta["s-main"]?.revisionCount)

            // Release the older fallback; it must NOT resurrect hidden subagents or wipe sessionCatalogMeta.
            releaseFallback.countDown()
            assertTrue(fallbackDone.await(5, TimeUnit.SECONDS))
            runBlocking { scope.launch(Dispatchers.IO) {}.join() }
            assertEquals(listOf("s-main"), state.value.sessions.map { it.id })
            assertEquals("Main (enriched)", state.value.sessions.single().title)
            assertEquals(3, state.value.sessionCatalogMeta["s-main"]?.revisionCount)
            assertEquals("live_external", state.value.sessionCatalogMeta["s-main"]?.liveState)
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun freshAndForkedSessionPreserveEnrichedSessionsUntilCatalogRefreshConverges() {
        val enriched = listOf(
            SessionInfo(id = "s-main", title = "Main", cwd = "/repo"),
            SessionInfo(id = "s-other", title = "Other", cwd = "/repo"),
        )
        val withNew = mergeSessionsPreservingActive(enriched, enriched, "s-new", "/repo")
        assertEquals(listOf("s-new", "s-main", "s-other"), withNew.map { it.id })
        assertEquals("/repo", withNew.first().cwd)

        // Resetting for a newly created session keeps existing enriched catalog entries intact.
        val initial = RedstartUiState(
            sessionId = "s-main",
            cwd = "/repo",
            sessions = enriched,
            sessionCatalogMeta = mapOf(
                "s-main" to SessionCatalogMetaUi(updatedAt = 1_796_822_000L, revisionCount = 2),
            ),
        )
        val afterCreate = SessionHistoryReconciler.resetForFreshSession(initial, "s-new", "/repo", withNew)
        assertEquals("s-new", afterCreate.sessionId)
        assertEquals(listOf("s-new", "s-main", "s-other"), afterCreate.sessions.map { it.id })
        assertEquals(2, afterCreate.sessionCatalogMeta["s-main"]?.revisionCount)
    }
}
