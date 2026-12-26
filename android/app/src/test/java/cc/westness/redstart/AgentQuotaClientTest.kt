package cc.westness.redstart

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class AgentQuotaClientTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun parseAgentQuotaResponseHandlesGroupsPlanAndFallbacks() {
        val raw = """
            {
              "fetched_at": 1796600000,
              "agents": [
                {
                  "agent_id": "agy",
                  "label": "Antigravity",
                  "status": "ok",
                  "source": "cli:agy",
                  "groups": [
                    {
                      "name": "Gemini Models",
                      "buckets": [
                        {
                          "id": "gemini-weekly",
                          "label": "Weekly Limit Remaining",
                          "window": "weekly",
                          "remaining_fraction": 0.78,
                          "used_fraction": 0.22,
                          "reset_time": "2026-12-12T22:04:05Z"
                        }
                      ]
                    }
                  ],
                  "fetched_at": 1796600000,
                  "cached": false
                },
                {
                  "agent_id": "codex",
                  "label": "Codex",
                  "status": "ok",
                  "source": "local:codex_sessions",
                  "plan_type": "ent26",
                  "description": "Plan: ent26 · Credits active",
                  "groups": [],
                  "fetched_at": 1796600000,
                  "cached": true
                }
              ]
            }
        """.trimIndent()

        val parsed = parseAgentQuotaResponse(raw)
        assertNotNull(parsed)
        requireNotNull(parsed)
        assertEquals(2, parsed.agents.size)

        val agy = parsed.agents[0]
        assertEquals("agy", agy.agentId)
        assertEquals("ok", agy.status)
        assertEquals(1, agy.groups.size)
        val bucket = agy.groups[0].buckets[0]
        assertEquals("gemini-weekly", bucket.id)
        assertEquals(0.78, bucket.remainingFraction!!, 1e-6)
        assertEquals(0.22, bucket.usedFraction!!, 1e-6)

        val codex = parsed.agents[1]
        assertEquals("ent26", codex.planType)
        assertEquals("Plan: ent26 · Credits active", codex.description)
        assertEquals(true, codex.cached)
    }

    @Test
    fun parseAgentQuotaResponseReturnsNullForMalformedJson() {
        assertNull(parseAgentQuotaResponse("not-json"))
    }

    @Test
    fun accountQuotaSectionRendersBucketsAndTriggersRefresh() {
        val clicks = AtomicInteger(0)
        val snapshot = AgentQuotaSnapshotUi(
            fetchedAt = 1_796_600_000L,
            agents = listOf(
                AgentQuotaEntryUi(
                    agentId = "agy",
                    label = "Antigravity",
                    status = "ok",
                    source = "cli:agy",
                    groups = listOf(
                        AgentQuotaGroupUi(
                            name = "Gemini Models",
                            buckets = listOf(
                                AgentQuotaBucketUi(
                                    id = "gemini-5h",
                                    label = "Five Hour Limit Remaining",
                                    remainingFraction = 0.87,
                                    usedFraction = 0.13,
                                ),
                            ),
                        ),
                    ),
                ),
            ),
        )

        composeRule.setContent {
            AccountQuotaSection(
                snapshot = snapshot,
                isLoading = false,
                loadFailed = false,
                onRefresh = { clicks.incrementAndGet() },
            )
        }

        composeRule.onNodeWithText("ACCOUNT QUOTA").assertIsDisplayed()
        composeRule.onNodeWithText("Gemini Models").assertIsDisplayed()
        composeRule.onNodeWithText("Five Hour Limit Remaining").assertIsDisplayed()
        composeRule.onNodeWithText("87% left").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Five Hour Limit Remaining: 87 percent remaining").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Refresh account quota").performClick()
        assertEquals(1, clicks.get())
    }

    @Test
    fun accountQuotaSectionRendersShimmerDuringInitialLoadAndRefresh() {
        val snapshot = AgentQuotaSnapshotUi(
            fetchedAt = 1_796_600_000L,
            agents = listOf(
                AgentQuotaEntryUi(
                    agentId = "omp",
                    label = "Oh My Pi",
                    status = "ok",
                    source = "local",
                    description = "Quota healthy",
                ),
            ),
        )
        var loading by mutableIntStateOf(1)
        var currentSnap: AgentQuotaSnapshotUi? = null

        composeRule.setContent {
            val isLoading = loading == 1
            AccountQuotaSection(
                snapshot = currentSnap,
                isLoading = isLoading,
                loadFailed = false,
                onRefresh = {},
            )
        }

        composeRule.onNodeWithTag("accountQuotaLoadingShimmer").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Checking account quota").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Refresh account quota").assertIsDisplayed()

        // Loaded state replaces shimmer with quota content.
        composeRule.runOnIdle {
            currentSnap = snapshot
            loading = 0
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Quota healthy").assertIsDisplayed()

        // Subsequent manual refresh displays the loading shimmer again without swapping in a spinner.
        composeRule.runOnIdle { loading = 1 }
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("accountQuotaLoadingShimmer").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Refresh account quota").assertIsDisplayed()
    }

    @Test
    fun topBarContextRingButtonShowsPercentageAndInvokesClick() {
        val clicks = AtomicInteger(0)
        composeRule.setContent {
            TopBarContextRingButton(
                usedTokens = 42_000u,
                maxTokens = 100_000u,
                rateLimitUtilization = null,
                isActive = false,
                onClick = { clicks.incrementAndGet() },
            )
        }
        composeRule.onNodeWithText("42").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Context usage 42 percent, open usage and account quota")
            .performClick()
        assertEquals(1, clicks.get())
    }

    @Test
    fun accountQuotaPanelDoesNotRestartFetchOnParentRecompositionWithNewLambda() {
        var tick by mutableIntStateOf(0)
        val fetchCount = AtomicInteger(0)
        val pending = CompletableDeferred<AgentQuotaSnapshotUi?>()
        val expected = AgentQuotaSnapshotUi(
            fetchedAt = 1_796_600_000L,
            agents = listOf(
                AgentQuotaEntryUi(
                    agentId = "agy",
                    label = "Antigravity",
                    status = "ok",
                    source = "cli:agy",
                    description = "Quota healthy",
                ),
            ),
        )

        composeRule.setContent {
            val capturedTick = tick
            AccountQuotaPanel(
                activeAgentId = "agy",
                hasMultipleAgents = true,
                onFetchQuota = { _, _, _ ->
                    // Capture `capturedTick` so Compose creates a distinct lambda per recomposition.
                    check(capturedTick >= 0)
                    fetchCount.incrementAndGet()
                    pending.await()
                },
            )
        }

        composeRule.waitForIdle()
        assertEquals(1, fetchCount.get())

        // Simulate streaming state updates recomposing the parent while the quota fetch is in flight.
        composeRule.runOnIdle { tick = 1 }
        composeRule.waitForIdle()
        composeRule.runOnIdle { tick = 2 }
        composeRule.waitForIdle()
        assertEquals(1, fetchCount.get())

        pending.complete(expected)
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Quota healthy").assertIsDisplayed()
        assertEquals(1, fetchCount.get())
    }

    @Test
    fun accountQuotaPanelAllAgentsToggleAndRefreshUseSingleCoordinatedEffect() {
        val singleSnap = AgentQuotaSnapshotUi(
            fetchedAt = 1_796_600_000L,
            agents = listOf(
                AgentQuotaEntryUi(
                    agentId = "agy",
                    label = "Antigravity",
                    status = "ok",
                    source = "cli:agy",
                    description = "Single agent quota",
                ),
            ),
        )
        val allSnap = AgentQuotaSnapshotUi(
            fetchedAt = 1_796_600_001L,
            agents = listOf(
                AgentQuotaEntryUi(
                    agentId = "agy",
                    label = "Antigravity",
                    status = "ok",
                    source = "cli:agy",
                    description = "Agy in all",
                ),
                AgentQuotaEntryUi(
                    agentId = "codex",
                    label = "Codex",
                    status = "ok",
                    source = "local:codex_sessions",
                    description = "Codex in all",
                ),
            ),
        )
        val refreshedAllSnap = allSnap.copy(
            agents = allSnap.agents.map {
                if (it.agentId == "codex") it.copy(description = "Codex refreshed") else it
            },
        )
        val calls = mutableListOf<Triple<String?, Boolean, String?>>()

        composeRule.setContent {
            AccountQuotaPanel(
                activeAgentId = "agy",
                hasMultipleAgents = true,
                onFetchQuota = { agentId, forceRefresh, scope ->
                    calls.add(Triple(agentId, forceRefresh, scope))
                    when {
                        agentId != null -> singleSnap
                        forceRefresh -> refreshedAllSnap
                        else -> allSnap
                    }
                },
            )
        }

        composeRule.waitForIdle()
        composeRule.onNodeWithText("Single agent quota").assertIsDisplayed()
        composeRule.onNodeWithText("All agents").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Codex in all").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Refresh account quota").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Codex refreshed").assertIsDisplayed()

        assertEquals(
            listOf(
                Triple("agy", false, null),
                Triple(null, false, null),
                Triple(null, true, null),
            ),
            calls,
        )
    }

    @Test
    fun accountQuotaPanelAllHostsToggleRequestsFleetScopeAndRendersHostPill() {
        val localSnap = AgentQuotaSnapshotUi(
            fetchedAt = 1_796_600_000L,
            hostCount = 2,
            agents = listOf(
                AgentQuotaEntryUi(
                    agentId = "agy",
                    label = "Antigravity",
                    status = "ok",
                    source = "cli:agy",
                    description = "Local quota",
                ),
            ),
        )
        val fleetSnap = AgentQuotaSnapshotUi(
            fetchedAt = 1_796_600_005L,
            hostCount = 2,
            agents = listOf(
                AgentQuotaEntryUi(
                    agentId = "agy",
                    label = "Antigravity",
                    status = "ok",
                    source = "cli:agy",
                    description = "Workstation quota",
                    hostId = "host-ws",
                    hostName = "workstation",
                ),
                AgentQuotaEntryUi(
                    agentId = "agy",
                    label = "Antigravity",
                    status = "ok",
                    source = "cli:agy",
                    description = "GPU quota",
                    hostId = "host-gpu",
                    hostName = "gpu-box",
                ),
            ),
        )
        val scopes = mutableListOf<String?>()

        composeRule.setContent {
            AccountQuotaPanel(
                activeAgentId = "agy",
                hasMultipleAgents = false,
                onFetchQuota = { _, _, scope ->
                    scopes.add(scope)
                    if (scope == "all") fleetSnap else localSnap
                },
            )
        }

        composeRule.waitForIdle()
        composeRule.onNodeWithText("All hosts").assertIsDisplayed().performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText("This host").assertIsDisplayed()
        composeRule.onNodeWithText("@gpu-box").assertIsDisplayed()
        composeRule.onNodeWithText("GPU quota").assertIsDisplayed()
        assertEquals(listOf(null, "all"), scopes)
    }

    @Test
    fun accountQuotaPanelKeepsHostToggleVisibleAfterFailedFleetFetch() {
        val localSnap = AgentQuotaSnapshotUi(
            fetchedAt = 1_796_600_000L,
            hostCount = 2,
            agents = listOf(
                AgentQuotaEntryUi(
                    agentId = "agy",
                    label = "Antigravity",
                    status = "ok",
                    source = "cli:agy",
                    description = "Local quota ok",
                ),
            ),
        )
        val scopes = mutableListOf<String?>()

        composeRule.setContent {
            AccountQuotaPanel(
                activeAgentId = "agy",
                hasMultipleAgents = false,
                onFetchQuota = { _, _, scope ->
                    scopes.add(scope)
                    if (scope == "all") null else localSnap
                },
            )
        }

        composeRule.waitForIdle()
        composeRule.onNodeWithText("Local quota ok").assertIsDisplayed()
        composeRule.onNodeWithText("All hosts").assertIsDisplayed().performClick()
        composeRule.waitForIdle()

        // Failed fleet fetch must keep the "This host" toggle visible so the user can recover.
        composeRule.onNodeWithText("Unable to load account quota from server.").assertIsDisplayed()
        composeRule.onNodeWithText("This host").assertIsDisplayed().performClick()
        composeRule.waitForIdle()

        composeRule.onNodeWithText("Local quota ok").assertIsDisplayed()
        composeRule.onNodeWithText("All hosts").assertIsDisplayed()
        assertEquals(listOf(null, "all", null), scopes)
    }

    @Test
    fun shouldScheduleBackgroundSessionIndexingSkipsModernServersAndKeepsLegacy() {
        fun handshakeWith(caps: List<String>) = uniffi.redstart_core.ServerHandshakeEventInfo(
            serverVersion = "0.10.4",
            serverApiVersion = 1u,
            minClientApiVersion = 1u,
            clientApiVersion = 1u,
            minServerApiVersion = 1u,
            capabilities = caps,
            hostOs = "linux",
            hostId = "srv-1",
            hostName = "workstation",
            tailnetDnsName = null,
            legacyUnversioned = false,
            supportsSelfUpdate = false,
            compatibility = uniffi.redstart_core.ServerCompatibilityKind.COMPATIBLE,
            message = null,
        )

        assertTrue(shouldScheduleBackgroundSessionIndexing(RedstartUiState(serverHandshake = null)))
        assertTrue(
            shouldScheduleBackgroundSessionIndexing(
                RedstartUiState(serverHandshake = handshakeWith(listOf("version_handshake"))),
            ),
        )
        assertTrue(
            !shouldScheduleBackgroundSessionIndexing(
                RedstartUiState(serverHandshake = handshakeWith(listOf("session_snapshot"))),
            ),
        )
        assertTrue(
            !shouldScheduleBackgroundSessionIndexing(
                RedstartUiState(serverHandshake = handshakeWith(listOf("fleet"))),
            ),
        )
    }

    @Test
    fun fetchCancelsBlockedHttpRequestPromptly() = runBlocking {
        val accepted = CountDownLatch(1)
        val releaseServer = CountDownLatch(1)
        val server = ServerSocket(0, 1, InetAddress.getByName("127.0.0.1"))
        val serverThread = thread(start = true, isDaemon = true) {
            runCatching {
                server.accept().use { client ->
                    client.soTimeout = 5_000
                    // Wait until HTTP request bytes arrive so HttpURLConnection has bound its live socket.
                    runCatching { client.getInputStream().read() }
                    accepted.countDown()
                    // Hold the socket open without writing an HTTP response until test teardown.
                    releaseServer.await(15, TimeUnit.SECONDS)
                    runCatching { client.close() }
                }
            }
        }
        try {
            val fetchJob = launch(Dispatchers.Default) {
                AgentQuotaClient.fetch(
                    wsUrl = "ws://127.0.0.1:${server.localPort}/acp",
                    token = null,
                    agentId = "agy",
                )
            }
            assertTrue(
                "client should connect to stalled test server",
                accepted.await(3, TimeUnit.SECONDS),
            )
            // READ_TIMEOUT_MS is 10s; cancellation must interrupt the blocked HttpURLConnection well before that.
            withTimeout(3_000L) {
                fetchJob.cancelAndJoin()
            }
            assertTrue(fetchJob.isCancelled)
        } finally {
            releaseServer.countDown()
            runCatching { server.close() }
            serverThread.join(2_000L)
        }
    }
}
