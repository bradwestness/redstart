package cc.westness.redstart

import androidx.compose.foundation.layout.Column
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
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
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class DurableWaitsInboxTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun parseInboxJsonExtractsParkedWaitsAndCountsOnlyHumanWaitsAsBlocking() {
        val raw = JSONObject(
            """
            {
              "counts": {
                "total": 2,
                "permissions": 0,
                "elicitations": 0,
                "interrupted_runs": 0,
                "parked_waits": 2,
                "waiting_human": 1,
                "unread_turns": 0
              },
              "items": [
                {
                  "id": "wait:wait-h1",
                  "kind": "parked_wait",
                  "priority": 2,
                  "agent_id": "agy",
                  "agent_label": "AGY",
                  "session_id": "sess-h1",
                  "session_title": "Prod deploy",
                  "summary": "Choose deploy target",
                  "status": "human",
                  "created_at_ms": 1796600001000,
                  "parked_wait": {
                    "wait_id": "wait-h1",
                    "run_id": "run-h1",
                    "wait_kind": "human",
                    "title": "Choose target",
                    "prompt": "Choose deploy target",
                    "input_kind": "choice",
                    "options": ["Staging", "Prod"],
                    "hibernated": false
                  }
                },
                {
                  "id": "wait:wait-e1",
                  "kind": "parked_wait",
                  "priority": 3,
                  "agent_id": "qwen",
                  "agent_label": "Qwen",
                  "session_id": "sess-e1",
                  "session_title": "CI Watcher",
                  "summary": "Waiting for CI webhook",
                  "status": "event",
                  "created_at_ms": 1796600000000,
                  "parked_wait": {
                    "wait_id": "wait-e1",
                    "run_id": "run-e1",
                    "wait_kind": "event",
                    "title": "Waiting for CI",
                    "prompt": "Waiting for CI webhook",
                    "topic": "ci/pr-42",
                    "hibernated": true
                  }
                }
              ]
            }
            """.trimIndent(),
        )

        val snap = AttentionInboxApi.parseInboxJson(raw)
        assertEquals(2, snap.counts.parkedWaits)
        assertEquals(1, snap.counts.waitingHuman)
        assertEquals(1, snap.counts.blockingCount)
        assertEquals(AttentionKind.PARKED_WAIT, snap.items[0].kind)
        assertTrue(snap.items[0].isBlocking)
        assertFalse(snap.items[1].isBlocking)
        assertEquals(listOf("Staging", "Prod"), snap.items[0].parkedWait?.options)
        assertEquals("ci/pr-42", snap.items[1].parkedWait?.topic)
        assertTrue(snap.items[1].parkedWait?.hibernated == true)

        val recomputed = AttentionInboxApi.recomputeCounts(snap.items)
        assertEquals(2, recomputed.parkedWaits)
        assertEquals(1, recomputed.waitingHuman)
        assertEquals(1, recomputed.blockingCount)
    }

    @Test
    fun coordinatorDispatchesParkedWaitHumanChoiceResponse() {
        val capturedRequestLine = AtomicReference<String>()
        val capturedAuth = AtomicReference<String>()
        val capturedBody = AtomicReference<String>()
        val ready = CountDownLatch(1)
        val server = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val port = server.localPort

        val worker = thread(isDaemon = true) {
            ready.countDown()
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
                    val reqBody = if (contentLen > 0) {
                        val buf = CharArray(contentLen)
                        reader.read(buf, 0, contentLen)
                        String(buf)
                    } else {
                        ""
                    }
                    if (idx == 0) {
                        capturedRequestLine.set(reqLine)
                        capturedAuth.set(auth)
                        capturedBody.set(reqBody)
                        val body = """{"ok":true}"""
                        val resp = "HTTP/1.1 200 OK\r\n" +
                            "Content-Type: application/json\r\n" +
                            "Content-Length: ${body.toByteArray().size}\r\n" +
                            "Connection: close\r\n\r\n$body"
                        s.getOutputStream().write(resp.toByteArray())
                    } else {
                        val body = """{"counts":{"total":0,"permissions":0,"elicitations":0,"interrupted_runs":0,"parked_waits":0,"waiting_human":0,"unread_turns":0},"items":[]}"""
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
            id = "wait:wait-42",
            kind = AttentionKind.PARKED_WAIT,
            priority = 2,
            agentId = "agy",
            agentLabel = "AGY",
            sessionId = "sess-42",
            sessionTitle = "Deploy",
            cwd = "/repo/app",
            scheduleName = null,
            summary = "Choose target",
            status = "human",
            createdAtMs = 1_796_600_000_000L,
            parkedWait = AttentionParkedWaitUi(
                waitId = "wait-42",
                runId = "run-42",
                waitKind = "human",
                title = "Choose target",
                prompt = "Choose target",
                inputKind = "choice",
                options = listOf("Staging", "Prod"),
                topic = null,
                wakeAtMs = null,
                hibernated = false,
            ),
        )
        val state = MutableStateFlow(
            RedstartUiState(
                url = "ws://127.0.0.1:$port/acp",
                token = "tok-wait",
                activeHostId = "host-1",
                attentionInbox = AttentionInboxSnapshot(
                    counts = AttentionCountsUi(total = 1, parkedWaits = 1, waitingHuman = 1),
                    items = listOf(item),
                    hostId = "host-1",
                ),
            ),
        )
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val coordinator = AttentionInboxCoordinator(
            scope = scope,
            state = state,
            connectionEpoch = AtomicLong(1L),
            onJumpToAgentSession = { _, _, _ -> },
            onActionError = {},
        )

        try {
            coordinator.resolveParkedWait(
                item,
                ParkedWaitActionRequest(action = "respond", approved = true, selectedOption = "Staging"),
            )
            worker.join(3000)
            assertEquals("POST /acp/api/runs/waits/wait-42/respond HTTP/1.1", capturedRequestLine.get())
            assertEquals("Bearer tok-wait", capturedAuth.get())
            val sent = JSONObject(capturedBody.get())
            assertTrue(sent.getBoolean("approved"))
            assertEquals("Staging", sent.getString("selected_option"))
        } finally {
            scope.cancel()
            server.close()
        }
    }

    @Test
    fun cardsRenderHumanChoiceAndHibernatedEventWaitActions() {
        val dispatched = mutableListOf<Pair<String, ParkedWaitActionRequest>>()
        val humanItem = AttentionItemUi(
            id = "wait:wait-h",
            kind = AttentionKind.PARKED_WAIT,
            priority = 2,
            agentId = "agy",
            agentLabel = "AGY",
            sessionId = "sess-h",
            sessionTitle = "Deploy",
            cwd = "/repo/app",
            scheduleName = null,
            summary = "Pick environment",
            status = "human",
            createdAtMs = 1_796_600_000_000L,
            parkedWait = AttentionParkedWaitUi(
                waitId = "wait-h",
                runId = "run-h",
                waitKind = "human",
                title = "Pick environment",
                prompt = "Pick environment",
                inputKind = "choice",
                options = listOf("Staging", "Skip"),
                topic = null,
                wakeAtMs = null,
                hibernated = false,
            ),
        )
        val eventItem = AttentionItemUi(
            id = "wait:wait-e",
            kind = AttentionKind.PARKED_WAIT,
            priority = 3,
            agentId = "qwen",
            agentLabel = "Qwen",
            sessionId = "sess-e",
            sessionTitle = "CI Watch",
            cwd = "/repo/app",
            scheduleName = null,
            summary = "Waiting for CI",
            status = "event",
            createdAtMs = 1_796_600_000_000L,
            parkedWait = AttentionParkedWaitUi(
                waitId = "wait-e",
                runId = "run-e",
                waitKind = "event",
                title = "CI Watch",
                prompt = "Waiting for CI",
                inputKind = null,
                options = emptyList(),
                topic = "ci/pr-42",
                wakeAtMs = null,
                hibernated = true,
            ),
        )

        composeRule.setContent {
            MaterialTheme {
                Column {
                    AttentionInboxCard(
                        item = humanItem,
                        enabled = true,
                        onJump = {},
                        onRespondPermission = { _, _ -> },
                        onRespondElicitation = {},
                        onDismissUnread = {},
                        onResolveParkedWait = { req -> dispatched.add("wait-h" to req) },
                    )
                    AttentionInboxCard(
                        item = eventItem,
                        enabled = true,
                        onJump = {},
                        onRespondPermission = { _, _ -> },
                        onRespondElicitation = {},
                        onDismissUnread = {},
                        onResolveParkedWait = { req -> dispatched.add("wait-e" to req) },
                    )
                }
            }
        }

        composeRule.onNodeWithText("Waiting for you").assertIsDisplayed()
        composeRule.onNodeWithText("Waiting for event").assertIsDisplayed()
        composeRule.onNodeWithText("ci/pr-42").assertIsDisplayed()
        composeRule.onNodeWithText("hibernated").assertIsDisplayed()

        composeRule.onNodeWithText("Staging").performClick()
        composeRule.onNodeWithText("Wake now").performClick()

        assertEquals(2, dispatched.size)
        assertEquals("wait-h", dispatched[0].first)
        assertEquals("Staging", dispatched[0].second.selectedOption)
        assertEquals("wait-e", dispatched[1].first)
        assertEquals("wake", dispatched[1].second.action)
    }

    @Test
    fun composeWaitingChildrenDagCardDisplaysProgressAndDispatchesWake() {
        val dispatched = mutableListOf<ParkedWaitActionRequest>()
        val dagItem = AttentionItemUi(
            id = "dag:run-parent-1",
            kind = AttentionKind.PARKED_WAIT,
            priority = 3,
            agentId = "agy",
            agentLabel = "AGY",
            sessionId = "sess-dag-1",
            sessionTitle = "Multi-Agent Review",
            cwd = "/repo",
            scheduleName = null,
            summary = "Waiting on 3 sub-agent run(s)",
            status = "children",
            createdAtMs = 1_796_600_000_000L,
            parkedWait = AttentionParkedWaitUi(
                waitId = "dag-run-parent-1",
                runId = "run-parent-1",
                waitKind = "children",
                title = "Multi-Agent Review",
                prompt = "Waiting on 3 sub-agent run(s) (policy: quorum, quorum: 2)",
                inputKind = null,
                options = emptyList(),
                topic = "1/3 sub-agents settled",
                wakeAtMs = null,
                hibernated = false,
            ),
        )

        composeRule.setContent {
            MaterialTheme {
                AttentionInboxCard(
                    item = dagItem,
                    enabled = true,
                    onJump = {},
                    onRespondPermission = { _, _ -> },
                    onRespondElicitation = {},
                    onDismissUnread = {},
                    onResolveParkedWait = { req -> dispatched.add(req) },
                )
            }
        }

        composeRule.onNodeWithText("Waiting on sub-agents").assertIsDisplayed()
        composeRule.onNodeWithText("1/3 sub-agents settled").assertIsDisplayed()
        composeRule.onNodeWithText("Wake now").performClick()

        assertEquals(1, dispatched.size)
        assertEquals("wake", dispatched[0].action)
    }
}
