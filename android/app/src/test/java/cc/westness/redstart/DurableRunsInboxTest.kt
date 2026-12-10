package cc.westness.redstart

import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import kotlinx.coroutines.runBlocking
import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference
import kotlin.concurrent.thread
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class DurableRunsInboxTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun parseInboxJsonExtractsInterruptedRunAndCountsAsBlocking() {
        val raw = JSONObject(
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
                  "id": "run:run-99",
                  "kind": "interrupted_run",
                  "priority": 2,
                  "agent_id": "agy",
                  "agent_label": "AGY",
                  "session_id": "sess-99",
                  "session_title": "Nightly refactor",
                  "cwd": "/repo/redstart",
                  "summary": "Interrupted during: cargo test",
                  "status": "interrupted",
                  "created_at_ms": 1796600001000,
                  "interrupted_run": {
                    "run_id": "run-99",
                    "last_tool_title": "cargo test",
                    "last_plan_step": "Run integration suite",
                    "diff_summary": "3 modified, 1 untracked",
                    "has_checkpoint": true,
                    "checkpoint_ref": "refs/redstart/checkpoints/run-99/pre-turn",
                    "interrupt_reason": "Server restarted",
                    "recovery_policy": "ask",
                    "worktree_path": "/tmp/wt-run-99",
                    "attempt_count": 1
                  }
                }
              ]
            }
            """.trimIndent(),
        )

        val snap = AttentionInboxApi.parseInboxJson(raw)
        assertEquals(1, snap.counts.total)
        assertEquals(1, snap.counts.interruptedRuns)
        assertEquals(1, snap.counts.blockingCount)
        assertEquals(1, snap.items.size)
        val item = snap.items.first()
        assertEquals(AttentionKind.INTERRUPTED_RUN, item.kind)
        assertTrue(item.isBlocking)
        val run = requireNotNull(item.interruptedRun)
        assertEquals("run-99", run.runId)
        assertEquals("3 modified, 1 untracked", run.diffSummary)
        assertTrue(run.hasCheckpoint)
        assertEquals("/tmp/wt-run-99", run.worktreePath)

        val recomputed = AttentionInboxApi.recomputeCounts(snap.items)
        assertEquals(1, recomputed.interruptedRuns)
        assertEquals(1, recomputed.blockingCount)
    }

    @Test
    fun coordinatorDispatchesInterruptedRunRewindAndHandlesConflict() {
        val capturedRequestLine = AtomicReference<String>()
        val capturedAuth = AtomicReference<String>()
        val ready = CountDownLatch(1)
        val server = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val port = server.localPort

        val worker = thread(isDaemon = true) {
            ready.countDown()
            // Request 1: POST /api/runs/run-99/rewind-retry -> 409 Conflict
            // Request 2: GET /api/attention -> empty inbox refresh
            repeat(2) { idx ->
                val sock = server.accept()
                sock.use { s ->
                    val reader = s.getInputStream().bufferedReader()
                    val reqLine = reader.readLine() ?: return@use
                    var contentLen = 0
                    var auth = ""
                    while (true) {
                        val line = reader.readLine() ?: break
                        if (line.isEmpty()) break
                        val lower = line.lowercase()
                        if (lower.startsWith("content-length:")) {
                            contentLen = line.substringAfter(':').trim().toIntOrNull() ?: 0
                        } else if (lower.startsWith("authorization:")) {
                            auth = line.substringAfter(':').trim()
                        }
                    }
                    if (contentLen > 0) {
                        val buf = CharArray(contentLen)
                        reader.read(buf, 0, contentLen)
                    }
                    if (idx == 0) {
                        capturedRequestLine.set(reqLine)
                        capturedAuth.set(auth)
                        val body = """{"ok":false,"error":"already resumed"}"""
                        val resp = "HTTP/1.1 409 Conflict\r\n" +
                            "Content-Type: application/json\r\n" +
                            "Content-Length: ${body.toByteArray().size}\r\n" +
                            "Connection: close\r\n\r\n$body"
                        s.getOutputStream().write(resp.toByteArray())
                    } else {
                        val body = """{"counts":{"total":0,"permissions":0,"elicitations":0,"interrupted_runs":0,"unread_turns":0},"items":[]}"""
                        val resp = "HTTP/1.1 200 OK\r\n" +
                            "Content-Type: application/json\r\n" +
                            "Content-Length: ${body.toByteArray().size}\r\n" +
                            "Connection: close\r\n\r\n$body"
                        s.getOutputStream().write(resp.toByteArray())
                    }
                    s.getOutputStream().flush()
                }
            }
        }
        assertTrue(ready.await(3, TimeUnit.SECONDS))

        val item = AttentionItemUi(
            id = "run:run-99",
            kind = AttentionKind.INTERRUPTED_RUN,
            priority = 2,
            agentId = "agy",
            agentLabel = "AGY",
            sessionId = "sess-99",
            sessionTitle = "Nightly refactor",
            cwd = "/repo/redstart",
            scheduleName = null,
            summary = "Interrupted during: cargo test",
            status = "interrupted",
            createdAtMs = 1_796_600_001_000L,
            interruptedRun = AttentionInterruptedRunUi(
                runId = "run-99",
                lastToolTitle = "cargo test",
                lastPlanStep = null,
                diffSummary = "2 modified",
                hasCheckpoint = true,
                checkpointRef = "refs/redstart/checkpoints/run-99/pre-turn",
                interruptReason = "Server restarted",
                recoveryPolicy = "ask",
                worktreePath = null,
                attemptCount = 1,
            ),
        )
        val state = MutableStateFlow(
            RedstartUiState(
                url = "ws://127.0.0.1:$port/acp",
                token = "tok-durable",
                activeHostId = "host-1",
                attentionInbox = AttentionInboxSnapshot(
                    counts = AttentionCountsUi(total = 1, interruptedRuns = 1),
                    items = listOf(item),
                    hostId = "host-1",
                ),
            ),
        )
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val errors = AtomicReference<String>()
        val coordinator = AttentionInboxCoordinator(
            scope = scope,
            state = state,
            connectionEpoch = AtomicLong(1L),
            onJumpToAgentSession = { _, _, _ -> },
            onActionError = { msg -> errors.set(msg) },
        )

        try {
            coordinator.resolveInterruptedRun(item, "rewind-retry")
            worker.join(3000)
            val deadline = System.currentTimeMillis() + 3000L
            while (errors.get() == null && System.currentTimeMillis() < deadline) {
                Thread.sleep(15)
            }
            assertEquals("POST /acp/api/runs/run-99/rewind-retry HTTP/1.1", capturedRequestLine.get())
            assertEquals("Bearer tok-durable", capturedAuth.get())
            assertEquals("Already resolved on another device.", errors.get())
        } finally {
            scope.cancel()
            server.close()
        }
    }

    @Test
    fun sheetRendersInterruptedRunCardMetadataAndFiresRecoveryActions() {
        val actions = mutableListOf<Pair<String, String>>()
        val item = AttentionItemUi(
            id = "run:run-77",
            kind = AttentionKind.INTERRUPTED_RUN,
            priority = 2,
            agentId = "agy",
            agentLabel = "AGY",
            sessionId = "sess-77",
            sessionTitle = "Durable migration",
            cwd = "/repo/redstart",
            scheduleName = null,
            summary = "Interrupted during: cargo clippy",
            status = "interrupted",
            createdAtMs = 1_796_600_000_000L,
            interruptedRun = AttentionInterruptedRunUi(
                runId = "run-77",
                lastToolTitle = "cargo clippy",
                lastPlanStep = null,
                diffSummary = "2 modified, 1 untracked",
                hasCheckpoint = true,
                checkpointRef = "refs/redstart/checkpoints/run-77/pre-turn",
                interruptReason = "Server restarted",
                recoveryPolicy = "ask",
                worktreePath = "/tmp/wt-run-77",
                attemptCount = 1,
            ),
        )

        composeRule.setContent {
            MaterialTheme {
                AttentionInboxCard(
                    item = item,
                    enabled = true,
                    onJump = {},
                    onRespondPermission = { _, _ -> },
                    onRespondElicitation = {},
                    onDismissUnread = {},
                    onResolveInterruptedRun = { action ->
                        actions.add(item.interruptedRun!!.runId to action)
                    },
                )
            }
        }

        composeRule.onNodeWithText("Interrupted run").assertIsDisplayed()
        composeRule.onNodeWithText("2 modified, 1 untracked").assertIsDisplayed()
        composeRule.onNodeWithText("worktree").assertIsDisplayed()
        composeRule.onNodeWithText("Resume").performClick()
        composeRule.onNodeWithText("Rewind & Retry").performClick()
        composeRule.onNodeWithText("Cancel").performClick()

        assertEquals(
            listOf("run-77" to "resume", "run-77" to "rewind-retry", "run-77" to "cancel"),
            actions,
        )
    }

    @Test
    fun allHostsInboxRendersInterruptedRunChipsAndRecoveryActionsInsteadOfMarkRead() {
        val actions = mutableListOf<Pair<String, String>>()
        val item = AttentionItemUi(
            id = "run:run-fleet-1",
            kind = AttentionKind.INTERRUPTED_RUN,
            priority = 2,
            agentId = "claude",
            agentLabel = "Claude",
            sessionId = "sess-fleet-1",
            sessionTitle = "Remote worktree run",
            cwd = "/repo/redstart",
            scheduleName = null,
            summary = "Interrupted during: cargo test",
            status = "interrupted",
            createdAtMs = 1_796_600_000_000L,
            interruptedRun = AttentionInterruptedRunUi(
                runId = "run-fleet-1",
                lastToolTitle = "cargo test",
                lastPlanStep = null,
                diffSummary = "3 modified",
                hasCheckpoint = true,
                checkpointRef = "refs/redstart/checkpoints/run-fleet-1/pre",
                interruptReason = "Server restarted",
                recoveryPolicy = "ask",
                worktreePath = "/tmp/wt-fleet-1",
                attemptCount = 1,
            ),
        )
        val entry = FleetAttentionItemUi(
            hostId = "peer-gpu",
            hostName = "gpu-rig",
            hostWebUrl = "https://gpu-rig.ts.net/ui",
            hostWsUrl = "wss://gpu-rig.ts.net/ws",
            isSelf = false,
            item = item,
        )
        val fleet = FleetUiState(
            inboxItems = listOf(entry),
            inboxHostCount = 2,
            inboxReachableHosts = 2,
        )

        composeRule.setContent {
            MaterialTheme {
                FleetInboxTabContent(
                    fleet = fleet,
                    onApprovePermission = { _, _ -> },
                    onDenyPermission = {},
                    onDeclineElicitation = {},
                    onMarkRead = { error("Mark read must not be rendered for interrupted_run") },
                    onJump = {},
                    onResolveInterruptedRun = { e, action ->
                        actions.add(e.hostId to action)
                    },
                )
            }
        }

        composeRule.onNodeWithText("3 modified").assertIsDisplayed()
        composeRule.onNodeWithText("worktree").assertIsDisplayed()
        composeRule.onNodeWithText("Mark read").assertDoesNotExist()
        composeRule.onNodeWithText(" Resume").performClick()
        composeRule.onNodeWithText(" Rewind & Retry").performClick()
        composeRule.onNodeWithText(" Cancel").performClick()

        assertEquals(
            listOf("peer-gpu" to "resume", "peer-gpu" to "rewind-retry", "peer-gpu" to "cancel"),
            actions,
        )
    }

    @Test
    fun fleetApiClientResolveFleetRunPostsExpectedPayload() = runBlocking {
        val capturedLine = AtomicReference<String>()
        val capturedBody = AtomicReference<String>()
        val ready = CountDownLatch(1)
        val server = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val port = server.localPort
        val worker = thread(isDaemon = true) {
            ready.countDown()
            val sock = server.accept()
            sock.use { s ->
                val reader = s.getInputStream().bufferedReader()
                capturedLine.set(reader.readLine())
                var contentLen = 0
                while (true) {
                    val line = reader.readLine() ?: break
                    if (line.isEmpty()) break
                    if (line.lowercase().startsWith("content-length:")) {
                        contentLen = line.substringAfter(':').trim().toIntOrNull() ?: 0
                    }
                }
                if (contentLen > 0) {
                    val buf = CharArray(contentLen)
                    reader.read(buf, 0, contentLen)
                    capturedBody.set(String(buf))
                }
                val respBody = """{"ok":true}"""
                val resp = "HTTP/1.1 200 OK\r\n" +
                    "Content-Type: application/json\r\n" +
                    "Content-Length: ${respBody.toByteArray().size}\r\n" +
                    "Connection: close\r\n\r\n$respBody"
                s.getOutputStream().write(resp.toByteArray())
                s.getOutputStream().flush()
            }
        }
        assertTrue(ready.await(3, TimeUnit.SECONDS))
        try {
            val res = FleetApiClient.resolveFleetRun(
                wsUrl = "ws://127.0.0.1:$port/ws",
                token = "tok-fleet",
                hostId = "peer-1",
                runId = "run-abc",
                action = "rewind-retry",
            )
            worker.join(3000)
            assertTrue(res.isSuccess)
            assertEquals("POST /api/fleet/inbox/run HTTP/1.1", capturedLine.get())
            val json = JSONObject(capturedBody.get())
            assertEquals("peer-1", json.getString("host_id"))
            assertEquals("run-abc", json.getString("run_id"))
            assertEquals("rewind-retry", json.getString("action"))
        } finally {
            server.close()
        }
    }

    @Test
    fun fleetInboxTabRendersParkedWaitActionsAndInvokesCallback() {
        val actions = mutableListOf<Pair<String, ParkedWaitActionRequest>>()
        val humanItem = AttentionItemUi(
            id = "wait:wait-human-1",
            kind = AttentionKind.PARKED_WAIT,
            priority = 2,
            agentId = "agy",
            agentLabel = "Antigravity",
            sessionId = "sess-w1",
            sessionTitle = "Approve prod rollout",
            cwd = "/repo/app",
            scheduleName = null,
            summary = "Deploy v0.5 to prod?",
            status = "parked",
            createdAtMs = 3_000L,
            parkedWait = AttentionParkedWaitUi(
                waitId = "wait-human-1",
                runId = "run-w1",
                waitKind = "human",
                title = "Approve prod rollout",
                prompt = "Deploy v0.5 to prod?",
                inputKind = "confirm",
                options = emptyList(),
                topic = null,
                wakeAtMs = System.currentTimeMillis() + 600_000L,
                hibernated = true,
            ),
        )
        val timerItem = AttentionItemUi(
            id = "wait:wait-timer-1",
            kind = AttentionKind.PARKED_WAIT,
            priority = 3,
            agentId = "agy",
            agentLabel = "Antigravity",
            sessionId = "sess-w2",
            sessionTitle = "Canary bake",
            cwd = "/repo/app",
            scheduleName = null,
            summary = "Waiting for 10m bake",
            status = "parked",
            createdAtMs = 2_000L,
            parkedWait = AttentionParkedWaitUi(
                waitId = "wait-timer-1",
                runId = "run-w2",
                waitKind = "timer",
                title = "Canary bake",
                prompt = "Waiting for 10m bake",
                inputKind = null,
                options = emptyList(),
                topic = null,
                wakeAtMs = System.currentTimeMillis() + 600_000L,
                hibernated = false,
            ),
        )
        val fleet = FleetUiState(
            inboxItems = listOf(
                FleetAttentionItemUi(
                    hostId = "peer-gpu",
                    hostName = "gpu-rig",
                    hostWebUrl = "https://gpu-rig.ts.net/ui",
                    hostWsUrl = "wss://gpu-rig.ts.net/ws",
                    isSelf = false,
                    item = humanItem,
                ),
                FleetAttentionItemUi(
                    hostId = "peer-gpu",
                    hostName = "gpu-rig",
                    hostWebUrl = "https://gpu-rig.ts.net/ui",
                    hostWsUrl = "wss://gpu-rig.ts.net/ws",
                    isSelf = false,
                    item = timerItem,
                ),
            ),
            inboxHostCount = 2,
            inboxReachableHosts = 2,
        )

        composeRule.setContent {
            MaterialTheme {
                FleetInboxTabContent(
                    fleet = fleet,
                    onApprovePermission = { _, _ -> },
                    onDenyPermission = {},
                    onDeclineElicitation = {},
                    onMarkRead = {},
                    onJump = {},
                    onResolveParkedWait = { e, req -> actions.add(e.item.parkedWait!!.waitId to req) },
                )
            }
        }

        composeRule.onNodeWithText("hibernated").assertIsDisplayed()
        composeRule.onNodeWithText("Approve").performClick()
        composeRule.onNodeWithText("Decline").performClick()
        composeRule.onNodeWithText("Wake now").performClick()

        assertEquals(
            listOf(
                "wait-human-1" to ParkedWaitActionRequest(action = "respond", approved = true),
                "wait-human-1" to ParkedWaitActionRequest(action = "respond", approved = false),
                "wait-timer-1" to ParkedWaitActionRequest(action = "wake"),
            ),
            actions,
        )
    }

    @Test
    fun fleetApiClientResolveFleetWaitPostsExpectedPayload() = runBlocking {
        val capturedLine = AtomicReference<String>()
        val capturedBody = AtomicReference<String>()
        val ready = CountDownLatch(1)
        val server = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val port = server.localPort
        val worker = thread(isDaemon = true) {
            ready.countDown()
            val sock = server.accept()
            sock.use { s ->
                val reader = s.getInputStream().bufferedReader()
                capturedLine.set(reader.readLine())
                var contentLen = 0
                while (true) {
                    val line = reader.readLine() ?: break
                    if (line.isEmpty()) break
                    if (line.lowercase().startsWith("content-length:")) {
                        contentLen = line.substringAfter(':').trim().toIntOrNull() ?: 0
                    }
                }
                if (contentLen > 0) {
                    val buf = CharArray(contentLen)
                    reader.read(buf, 0, contentLen)
                    capturedBody.set(String(buf))
                }
                val respBody = """{"ok":true}"""
                val resp = "HTTP/1.1 200 OK\r\n" +
                    "Content-Type: application/json\r\n" +
                    "Content-Length: ${respBody.toByteArray().size}\r\n" +
                    "Connection: close\r\n\r\n$respBody"
                s.getOutputStream().write(resp.toByteArray())
                s.getOutputStream().flush()
            }
        }
        assertTrue(ready.await(3, TimeUnit.SECONDS))
        try {
            val res = FleetApiClient.resolveFleetWait(
                wsUrl = "ws://127.0.0.1:$port/ws",
                token = "tok-fleet",
                hostId = "peer-1",
                waitId = "wait-xyz",
                request = ParkedWaitActionRequest(
                    action = "respond",
                    approved = true,
                    selectedOption = "Staging",
                ),
            )
            worker.join(3000)
            assertTrue(res.isSuccess)
            assertEquals("POST /api/fleet/inbox/wait HTTP/1.1", capturedLine.get())
            val json = JSONObject(capturedBody.get())
            assertEquals("peer-1", json.getString("host_id"))
            assertEquals("wait-xyz", json.getString("wait_id"))
            assertEquals("respond", json.getString("action"))
            assertEquals(true, json.getBoolean("approved"))
            assertEquals("Staging", json.getString("selected_option"))
        } finally {
            server.close()
        }
    }
}
