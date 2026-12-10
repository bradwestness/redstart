package cc.westness.redstart

import androidx.compose.foundation.layout.Column
import androidx.compose.material3.MaterialTheme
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
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class AttentionInboxTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun parseInboxJsonAndPickStripItemPrioritizeOtherSessions() {
        val raw = JSONObject(
            """
            {
              "counts": { "total": 2, "permissions": 1, "elicitations": 0, "unread_turns": 1 },
              "items": [
                {
                  "id": "perm:qwen:99",
                  "kind": "permission",
                  "priority": 1,
                  "agent_id": "qwen",
                  "agent_label": "Qwen",
                  "session_id": "sess-1",
                  "session_title": "Refactor parser",
                  "cwd": "/repo/app",
                  "summary": "Run cargo test",
                  "status": "pending",
                  "created_at_ms": 1796600001000,
                  "permission": {
                    "request_id_json": "99",
                    "title": "Run cargo test",
                    "options": [
                      { "option_id": "allow_once", "name": "Allow once", "kind": "allow_once" },
                      { "option_id": "reject_once", "name": "Deny", "kind": "reject_once" }
                    ],
                    "has_questions": false
                  }
                },
                {
                  "id": "unread:sess-2",
                  "kind": "unread_turn",
                  "priority": 3,
                  "agent_id": "agy",
                  "agent_label": "AGY",
                  "session_id": "sess-2",
                  "session_title": "Morning CI",
                  "schedule_name": "Morning CI",
                  "summary": "All checks passed",
                  "status": "ok",
                  "created_at_ms": 1796600000000
                }
              ]
            }
            """.trimIndent(),
        )

        val snap = AttentionInboxApi.parseInboxJson(raw)
        assertEquals(2, snap.counts.total)
        assertEquals(1, snap.counts.permissions)
        assertEquals(1, snap.counts.unreadTurns)
        assertEquals(2, snap.items.size)
        assertEquals(AttentionKind.PERMISSION, snap.items[0].kind)
        assertEquals("allow_once", snap.items[0].permission?.options?.first()?.optionId)
        assertEquals("Morning CI", snap.items[1].scheduleName)

        // Prefers an item outside the active session when available.
        assertEquals("sess-2", AttentionInboxApi.pickStripItem(snap.items, "sess-1")?.sessionId)
        // Otherwise picks the highest-priority item.
        assertEquals("sess-1", AttentionInboxApi.pickStripItem(snap.items, "sess-other")?.sessionId)
    }

    @Test
    fun httpClientFetchesInboxAndPostsInlineApprovalWithAuthHeader() {
        val capturedRequestLine = AtomicReference<String>()
        val capturedAuth = AtomicReference<String>()
        val capturedBody = AtomicReference<String>()
        val ready = CountDownLatch(1)
        val server = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val port = server.localPort

        val worker = thread(isDaemon = true) {
            ready.countDown()
            repeat(2) {
                val sock = server.accept()
                sock.use { s ->
                    val reader = s.getInputStream().bufferedReader()
                    val reqLine = reader.readLine() ?: return@use
                    var contentLen = 0
                    var auth = ""
                    while (true) {
                        val headerLine = reader.readLine() ?: break
                        if (headerLine.isEmpty()) break
                        if (headerLine.startsWith("Authorization:", ignoreCase = true)) {
                            auth = headerLine.substringAfter(":").trim()
                        } else if (headerLine.startsWith("Content-Length:", ignoreCase = true)) {
                            contentLen = headerLine.substringAfter(":").trim().toIntOrNull() ?: 0
                        }
                    }
                    val bodyChars = CharArray(contentLen)
                    var read = 0
                    while (read < contentLen) {
                        val n = reader.read(bodyChars, read, contentLen - read)
                        if (n <= 0) break
                        read += n
                    }
                    capturedRequestLine.set(reqLine)
                    capturedAuth.set(auth)
                    capturedBody.set(String(bodyChars, 0, read))

                    val respBody = if (reqLine.startsWith("GET ")) {
                        """{"counts":{"total":1,"permissions":0,"elicitations":0,"unread_turns":1},"items":[{"id":"unread:s1","kind":"unread_turn","priority":3,"agent_id":"agy","agent_label":"AGY","session_id":"s1","session_title":"Build","summary":"Done","created_at_ms":1000}]}"""
                    } else {
                        """{"ok":true}"""
                    }
                    val out = s.getOutputStream().bufferedWriter()
                    out.write("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: ${respBody.toByteArray().size}\r\nConnection: close\r\n\r\n")
                    out.write(respBody)
                    out.flush()
                }
            }
        }

        assertTrue(ready.await(2, TimeUnit.SECONDS))
        try {
            val wsUrl = "ws://127.0.0.1:$port/ws"
            val inbox = AttentionInboxApi.fetchInbox(wsUrl, "tok-123")
            assertNotNull(inbox)
            assertEquals(1, inbox!!.counts.total)
            assertEquals("Bearer tok-123", capturedAuth.get())

            val approved = AttentionInboxApi.respondPermission(
                wsUrl = wsUrl,
                token = "tok-123",
                agentId = "qwen",
                sessionId = "s1",
                requestIdJson = "42",
                optionId = "allow_once",
                cancelled = false,
            )
            assertEquals(AttentionActionOutcome.RESOLVED, approved)
            assertTrue(capturedRequestLine.get().startsWith("POST /api/attention/permission "))
            val sent = JSONObject(capturedBody.get())
            assertEquals("qwen", sent.getString("agent_id"))
            assertEquals("allow_once", sent.getString("option_id"))
        } finally {
            server.close()
            worker.join(2000)
        }
    }

    @Test
    fun attentionStripAndTopBarButtonTriggerInlineApproveAndInboxOpen() {
        val permItem = AttentionItemUi(
            id = "perm:qwen:99",
            kind = AttentionKind.PERMISSION,
            priority = 1,
            agentId = "qwen",
            agentLabel = "Qwen",
            sessionId = "sess-qwen",
            sessionTitle = "Refactor parser",
            cwd = "/repo/app",
            scheduleName = null,
            summary = "Run cargo test",
            status = "pending",
            createdAtMs = 1_796_600_000_000L,
            permission = AttentionPermissionUi(
                requestIdJson = "99",
                title = "Run cargo test",
                options = listOf(
                    AttentionPermissionOptionUi("allow_once", "Allow once", "allow_once"),
                    AttentionPermissionOptionUi("reject_once", "Deny", "reject_once"),
                ),
                hasQuestions = false,
            ),
        )
        val unreadItem = AttentionItemUi(
            id = "unread:sess-2",
            kind = AttentionKind.UNREAD_TURN,
            priority = 3,
            agentId = "agy",
            agentLabel = "AGY",
            sessionId = "sess-2",
            sessionTitle = "Morning CI",
            cwd = "/repo/app",
            scheduleName = "Morning CI",
            summary = "All checks passed",
            status = "ok",
            createdAtMs = 1_796_599_000_000L,
        )
        val snapshot = AttentionInboxSnapshot(
            counts = AttentionCountsUi(total = 2, permissions = 1, elicitations = 0, unreadTurns = 1),
            items = listOf(permItem, unreadItem),
        )

        var approvedOption: String? = null
        var openedInbox = false

        composeRule.setContent {
            MaterialTheme {
                Column {
                    TopBarAttentionButton(
                        counts = snapshot.counts,
                        onClick = { openedInbox = true },
                    )
                    AttentionStripBanner(
                        inbox = snapshot,
                        activeSessionId = "sess-other",
                        busyIds = emptySet(),
                        onJump = {},
                        onRespondPermission = { _, optId, _ -> approvedOption = optId },
                        onRespondElicitation = { _, _ -> },
                        onDismissUnread = {},
                        onOpenInbox = { openedInbox = true },
                    )
                }
            }
        }

        composeRule.onNodeWithTag("attention_inbox_button").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Needs attention (2)").assertIsDisplayed()
        composeRule.onNodeWithText("Refactor parser").assertIsDisplayed()
        composeRule.onNodeWithText("Allow once").performClick()
        assertEquals("allow_once", approvedOption)

        composeRule.onNodeWithText("Inbox (2)").performClick()
        assertTrue(openedInbox)
    }

    @Test
    fun filePreviewLoadingPaneRendersTitleShimmerAndBackAction() {
        var backed = false
        composeRule.setContent {
            MaterialTheme {
                FilePreviewLoadingPane(
                    title = "crates/redstart-server/src/attention.rs",
                    onBack = { backed = true },
                )
            }
        }
        composeRule.onNodeWithText("crates/redstart-server/src/attention.rs").assertIsDisplayed()
        composeRule.onNodeWithTag("fileViewerLoadingShimmer").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Loading file contents").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Back").performClick()
        assertTrue(backed)
    }

    @Test
    fun filePreviewErrorPaneRendersTitleMessageAndBackAction() {
        var backed = false
        composeRule.setContent {
            MaterialTheme {
                FilePreviewErrorPane(
                    error = FilePreviewErrorUi(
                        title = "broken.rs",
                        message = "Failed to load file: broken.rs",
                    ),
                    onBack = { backed = true },
                )
            }
        }
        composeRule.onNodeWithText("broken.rs").assertIsDisplayed()
        composeRule.onNodeWithTag("fileViewerPreviewError").assertIsDisplayed()
        composeRule.onNodeWithText("Failed to load file: broken.rs").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Back").performClick()
        assertTrue(backed)
    }

    @Test
    fun postActionOutcomeDoesNotRetry5xxOnFallbackPrefix() {
        val requestCount = AtomicInteger(0)
        val ready = CountDownLatch(1)
        val server = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val port = server.localPort

        val worker = thread(isDaemon = true) {
            ready.countDown()
            while (!server.isClosed) {
                val sock = try {
                    server.accept()
                } catch (_: Exception) {
                    break
                }
                sock.use { s ->
                    val reader = s.getInputStream().bufferedReader()
                    val reqLine = reader.readLine() ?: return@use
                    var contentLen = 0
                    while (true) {
                        val headerLine = reader.readLine() ?: break
                        if (headerLine.isEmpty()) break
                        if (headerLine.startsWith("Content-Length:", ignoreCase = true)) {
                            contentLen = headerLine.substringAfter(":").trim().toIntOrNull() ?: 0
                        }
                    }
                    if (contentLen > 0) {
                        val buf = CharArray(contentLen)
                        var read = 0
                        while (read < contentLen) {
                            val n = reader.read(buf, read, contentLen - read)
                            if (n <= 0) break
                            read += n
                        }
                    }
                    val n = requestCount.incrementAndGet()
                    val (statusLine, body) = when {
                        reqLine.contains("/acp/api/attention/permission") && n == 1 ->
                            "HTTP/1.1 502 Bad Gateway" to """{"error":"transport closed"}"""
                        reqLine.contains("/api/attention/permission") ->
                            "HTTP/1.1 409 Conflict" to """{"error":"already resolved"}"""
                        reqLine.contains("/acp/api/attention/elicitation") ->
                            "HTTP/1.1 404 Not Found" to """{"error":"not found"}"""
                        else ->
                            "HTTP/1.1 200 OK" to """{"ok":true}"""
                    }
                    val out = s.getOutputStream().bufferedWriter()
                    out.write("$statusLine\r\nContent-Type: application/json\r\nContent-Length: ${body.toByteArray().size}\r\nConnection: close\r\n\r\n")
                    out.write(body)
                    out.flush()
                }
            }
        }

        assertTrue(ready.await(2, TimeUnit.SECONDS))
        try {
            val wsUrl = "ws://127.0.0.1:$port/acp/qwen"
            // 502 on first candidate MUST immediately return FAILED without retrying fallback URL.
            val permOutcome = AttentionInboxApi.respondPermission(
                wsUrl = wsUrl,
                token = null,
                agentId = "qwen",
                sessionId = "s1",
                requestIdJson = "99",
                optionId = "allow_once",
                cancelled = false,
            )
            assertEquals(AttentionActionOutcome.FAILED, permOutcome)
            assertEquals(1, requestCount.get())

            // 404 on /acp/... still falls back cleanly to /api/... and returns RESOLVED.
            val elicOutcome = AttentionInboxApi.respondElicitation(
                wsUrl = wsUrl,
                token = null,
                agentId = "qwen",
                sessionId = "s1",
                requestIdJson = "\"e1\"",
                action = "decline",
            )
            assertEquals(AttentionActionOutcome.RESOLVED, elicOutcome)
            assertEquals(3, requestCount.get())
        } finally {
            server.close()
            worker.join(2000)
        }
    }

    @Test
    fun workspaceInspectorCloseAndErrorHandlingPreventStalePreviewResurrection() {
        val requestStarted = CountDownLatch(1)
        val allowSlowResponse = CountDownLatch(1)
        val ready = CountDownLatch(1)
        val server = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val port = server.localPort

        val worker = thread(isDaemon = true) {
            ready.countDown()
            while (!server.isClosed) {
                val sock = try {
                    server.accept()
                } catch (_: Exception) {
                    break
                }
                thread(isDaemon = true) {
                    sock.use { s ->
                        val reader = s.getInputStream().bufferedReader()
                        val reqLine = reader.readLine() ?: return@use
                        while (true) {
                            val line = reader.readLine() ?: break
                            if (line.isEmpty()) break
                        }
                        val (status, body) = if (reqLine.contains("slow.rs")) {
                            requestStarted.countDown()
                            allowSlowResponse.await(3, TimeUnit.SECONDS)
                            "HTTP/1.1 200 OK" to """{"path":"slow.rs","content":"fn stale() {}","line_count":1,"truncated":false,"is_binary":false,"mime_type":"text/plain","size_bytes":13}"""
                        } else {
                            "HTTP/1.1 500 Internal Server Error" to """{"error":"boom"}"""
                        }
                        val out = s.getOutputStream().bufferedWriter()
                        out.write("$status\r\nContent-Type: application/json\r\nContent-Length: ${body.toByteArray().size}\r\nConnection: close\r\n\r\n")
                        out.write(body)
                        out.flush()
                    }
                }
            }
        }

        assertTrue(ready.await(2, TimeUnit.SECONDS))
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        val epoch = AtomicLong(1L)
        val uiState = MutableStateFlow(
            RedstartUiState(
                url = "ws://127.0.0.1:$port/ws",
                activeHostId = "host-1",
                cwd = "/repo",
            ),
        )
        val coordinator = WorkspaceInspectorCoordinator(scope, uiState, epoch::get) { _, _, _, _ -> }
        try {
            // 1. Close preview while slow fetch is in flight -> late response must not resurrect preview.
            coordinator.openWorkspaceFile("slow.rs")
            assertTrue(requestStarted.await(2, TimeUnit.SECONDS))
            assertEquals("slow.rs", uiState.value.loadingFilePreviewTitle)

            coordinator.closeFilePreview()
            assertNull(uiState.value.loadingFilePreviewTitle)
            assertNull(uiState.value.activeFilePreview)

            allowSlowResponse.countDown()
            val settleDeadline = System.currentTimeMillis() + 300
            while (System.currentTimeMillis() < settleDeadline) {
                assertNull(uiState.value.activeFilePreview)
                Thread.sleep(15)
            }

            // 2. Failed file preview fetch clears loading shimmer and surfaces in-sheet filePreviewError.
            coordinator.openWorkspaceFile("broken.rs")
            val errDeadline = System.currentTimeMillis() + 3000
            while (System.currentTimeMillis() < errDeadline) {
                if (uiState.value.loadingFilePreviewTitle == null && uiState.value.filePreviewError != null) break
                Thread.sleep(15)
            }
            assertNull(uiState.value.loadingFilePreviewTitle)
            assertNull(uiState.value.activeFilePreview)
            assertEquals("broken.rs", uiState.value.filePreviewError?.title)
            assertTrue(uiState.value.filePreviewError?.message?.contains("Failed to load file") == true)

            coordinator.closeFilePreview()
            assertNull(uiState.value.filePreviewError)
        } finally {
            scope.cancel()
            server.close()
            worker.join(2000)
        }
    }

    @Test
    fun workspaceInspectorClearsLoadingShimmerOnSameHostReconnectOrCwdChange() {
        val req1Started = CountDownLatch(1)
        val releaseReq1 = CountDownLatch(1)
        val req2Started = CountDownLatch(1)
        val releaseReq2 = CountDownLatch(1)
        val ready = CountDownLatch(1)
        val server = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val port = server.localPort

        val worker = thread(isDaemon = true) {
            ready.countDown()
            while (!server.isClosed) {
                val sock = try {
                    server.accept()
                } catch (_: Exception) {
                    break
                }
                thread(isDaemon = true) {
                    sock.use { s ->
                        val reader = s.getInputStream().bufferedReader()
                        val reqLine = reader.readLine() ?: return@use
                        while (true) {
                            val line = reader.readLine() ?: break
                            if (line.isEmpty()) break
                        }
                        if (reqLine.contains("reconnect.rs")) {
                            req1Started.countDown()
                            releaseReq1.await(3, TimeUnit.SECONDS)
                        } else if (reqLine.contains("cwdchange.rs")) {
                            req2Started.countDown()
                            releaseReq2.await(3, TimeUnit.SECONDS)
                        }
                        val body = """{"path":"file.rs","content":"fn ok() {}","line_count":1,"truncated":false,"is_binary":false,"mime_type":"text/plain","size_bytes":10}"""
                        val out = s.getOutputStream().bufferedWriter()
                        out.write("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: ${body.toByteArray().size}\r\nConnection: close\r\n\r\n")
                        out.write(body)
                        out.flush()
                    }
                }
            }
        }

        assertTrue(ready.await(2, TimeUnit.SECONDS))
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        val epoch = AtomicLong(1L)
        val uiState = MutableStateFlow(
            RedstartUiState(
                url = "ws://127.0.0.1:$port/ws",
                activeHostId = "host-1",
                cwd = "/repo-a",
            ),
        )
        val coordinator = WorkspaceInspectorCoordinator(scope, uiState, epoch::get) { _, _, _, _ -> }
        try {
            // 1. Same-host reconnect bumps epoch mid-fetch -> shimmer must clear when fetch finishes.
            coordinator.openWorkspaceFile("reconnect.rs")
            assertTrue(req1Started.await(2, TimeUnit.SECONDS))
            assertEquals("reconnect.rs", uiState.value.loadingFilePreviewTitle)
            epoch.incrementAndGet()
            releaseReq1.countDown()
            val d1 = System.currentTimeMillis() + 3000
            while (System.currentTimeMillis() < d1 && uiState.value.loadingFilePreviewTitle != null) {
                Thread.sleep(15)
            }
            assertNull(uiState.value.loadingFilePreviewTitle)
            assertNull(uiState.value.activeFilePreview)
            assertEquals(false, uiState.value.workspaceLoading)

            // 2. CWD changes mid-fetch -> shimmer must also clear when fetch finishes.
            coordinator.openWorkspaceFile("cwdchange.rs")
            assertTrue(req2Started.await(2, TimeUnit.SECONDS))
            assertEquals("cwdchange.rs", uiState.value.loadingFilePreviewTitle)
            uiState.value = uiState.value.copy(cwd = "/repo-b")
            releaseReq2.countDown()
            val d2 = System.currentTimeMillis() + 3000
            while (System.currentTimeMillis() < d2 && uiState.value.loadingFilePreviewTitle != null) {
                Thread.sleep(15)
            }
            assertNull(uiState.value.loadingFilePreviewTitle)
            assertNull(uiState.value.activeFilePreview)
            assertEquals(false, uiState.value.workspaceLoading)
        } finally {
            scope.cancel()
            server.close()
            worker.join(2000)
        }
    }

    @Test
    fun attentionCoordinatorClearCancelsInFlightMarkReadAndIsolatesPendingReadsAcrossHosts() {
        val markStarted = CountDownLatch(1)
        val releaseMark = CountDownLatch(1)
        val ready = CountDownLatch(1)
        val server = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val port = server.localPort

        val worker = thread(isDaemon = true) {
            ready.countDown()
            while (!server.isClosed) {
                val sock = try {
                    server.accept()
                } catch (_: Exception) {
                    break
                }
                thread(isDaemon = true) {
                    sock.use { s ->
                        val reader = s.getInputStream().bufferedReader()
                        val reqLine = reader.readLine() ?: return@use
                        var contentLen = 0
                        while (true) {
                            val line = reader.readLine() ?: break
                            if (line.isEmpty()) break
                            if (line.startsWith("Content-Length:", ignoreCase = true)) {
                                contentLen = line.substringAfter(":").trim().toIntOrNull() ?: 0
                            }
                        }
                        if (contentLen > 0) {
                            val buf = CharArray(contentLen)
                            var read = 0
                            while (read < contentLen) {
                                val n = reader.read(buf, read, contentLen - read)
                                if (n <= 0) break
                                read += n
                            }
                        }
                        val body = if (reqLine.startsWith("POST ")) {
                            markStarted.countDown()
                            releaseMark.await(3, TimeUnit.SECONDS)
                            """{"ok":true}"""
                        } else {
                            """{"counts":{"total":1,"permissions":0,"elicitations":0,"unread_turns":1},"items":[{"id":"unread:s1","kind":"unread_turn","priority":3,"agent_id":"agy","agent_label":"AGY","session_id":"s1","session_title":"New Host Turn","summary":"Done","created_at_ms":1000}]}"""
                        }
                        val out = s.getOutputStream().bufferedWriter()
                        out.write("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: ${body.toByteArray().size}\r\nConnection: close\r\n\r\n")
                        out.write(body)
                        out.flush()
                    }
                }
            }
        }

        assertTrue(ready.await(2, TimeUnit.SECONDS))
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        val epoch = AtomicLong(1L)
        val uiState = MutableStateFlow(
            RedstartUiState(
                url = "ws://127.0.0.1:$port/ws",
                activeHostId = "host-1",
                attentionInbox = AttentionInboxSnapshot(
                    counts = AttentionCountsUi(total = 1, unreadTurns = 1),
                    items = listOf(
                        AttentionItemUi(
                            id = "unread:s1",
                            kind = AttentionKind.UNREAD_TURN,
                            priority = 3,
                            agentId = "agy",
                            agentLabel = "AGY",
                            sessionId = "s1",
                            sessionTitle = "Old Host Turn",
                            cwd = "/repo",
                            scheduleName = null,
                            summary = "Done",
                            status = "ok",
                            createdAtMs = 1000L,
                        ),
                    ),
                    hostId = "host-1",
                ),
            ),
        )
        val coordinator = AttentionInboxCoordinator(
            scope = scope,
            state = uiState,
            connectionEpoch = epoch,
            onJumpToAgentSession = { _, _, _ -> },
            onActionError = {},
        )
        try {
            coordinator.markRead("s1", expectedEpoch = 1L)
            assertTrue(markStarted.await(2, TimeUnit.SECONDS))

            // Host switch clears pending reads & cancels in-flight markRead from host-1.
            epoch.incrementAndGet()
            coordinator.clear()
            uiState.value = uiState.value.copy(activeHostId = "host-2")
            releaseMark.countDown()

            // Refresh on host-2 must receive "s1" cleanly without old-host corruption.
            coordinator.refresh(expectedEpoch = 2L)
            val deadline = System.currentTimeMillis() + 3000
            while (System.currentTimeMillis() < deadline) {
                if (uiState.value.attentionInbox.items.any { it.sessionId == "s1" && it.sessionTitle == "New Host Turn" }) {
                    break
                }
                Thread.sleep(15)
            }
            assertEquals("host-2", uiState.value.attentionInbox.hostId)
            assertEquals(1, uiState.value.attentionInbox.items.size)
            assertEquals("New Host Turn", uiState.value.attentionInbox.items.first().sessionTitle)
        } finally {
            scope.cancel()
            server.close()
            worker.join(2000)
        }
    }
}
