package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import uniffi.redstart_core.SessionInfo
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SessionSwitchRestoreTest {
    @Test
    fun resolveOrCreateTargetHostDoesNotOverwriteExistingLastAgentBeforeConnect() {
        val existing = SavedHostProfile(
            id = "h-1",
            name = "Workstation",
            baseUrl = "wss://box.tail.ts.net:8444/acp",
            token = "tok",
            lastAgentId = "omp",
            lastSessionId = "s-omp",
        )
        val resolved = HostTargetResolver.resolveOrCreateTargetHost(
            hosts = listOf(existing),
            url = "wss://box.tail.ts.net:8444/acp/claude",
            preferredHostId = existing.id,
        )
        assertEquals("omp", resolved.lastAgentId)
        assertEquals("s-omp", resolved.lastSessionId)
    }

    @Test
    fun resolveConnectTargetSessionPrefersLocalSessionAndSurvivesEmptyCatalog() {
        val sessions = listOf(
            SessionInfo(id = "s-local", title = "Local", cwd = "/repo/a"),
            SessionInfo(id = "s-remote", title = "Remote", cwd = "/repo/b"),
        )
        val remoteState = ClientStateUi(
            activeAgentId = "claude",
            activeSessionId = "s-remote",
            activeCwd = "/repo/b",
            lastSessionsByAgent = mapOf("claude" to "s-remote"),
            busySendMode = null,
        )
        val pickedLocal = HostTargetResolver.resolveConnectTargetSession(
            sessions = sessions,
            remoteState = remoteState,
            currentAgentId = "claude",
            preferredSessionId = "s-local",
            explicitSessionTarget = false,
            pendingAction = null,
            fallbackCwd = "/repo",
        )
        assertEquals("s-local", pickedLocal.targetSession?.id)

        // Transient empty catalog should still attempt to reopen preferredSessionId instead of creating a blank session.
        val emptyCatalog = HostTargetResolver.resolveConnectTargetSession(
            sessions = emptyList(),
            remoteState = remoteState,
            currentAgentId = "claude",
            preferredSessionId = "s-local",
            explicitSessionTarget = false,
            pendingAction = null,
            fallbackCwd = "/repo/a",
        )
        assertEquals("s-local", emptyCatalog.targetSession?.id)
        assertEquals("/repo/a", emptyCatalog.effectiveCwd)
    }

    @Test
    fun sameHostAgentSwitchClearsWorkspaceGitAndDefaultAgentId() {
        val prev = RedstartUiState(
            url = "wss://box.tail.ts.net/acp/claude",
            activeHostId = "h-1",
            activeAgentId = "claude",
            sessionId = "s-1",
            items = listOf(TimelineItem.Chat("c-1", "Agent", "Hi")),
            gitStatus = GitStatusUi(isRepo = true, branch = "main", ahead = 0, behind = 0, files = emptyList()),
            workspaceFiles = listOf("a.kt"),
            worktrees = listOf(WorktreeInfoUi("/repo/wt", "/repo", "feat", "abc", false, true, false, false, "main", 0, 0, false, false)),
            inlineReview = InlineDiffReviewState(comments = listOf(InlineDiffComment(id = "id", cwd = "/repo", path = "a.kt", side = InlineDiffSide.NEW, lineStart = 1, comment = "fix"))),
        )
        val switchedToDefault = SessionLifecycleReducers.applyConnectStart(
            current = prev,
            trimmedUrl = "wss://box.tail.ts.net/acp",
            cwd = "/repo",
            token = null,
            hostName = "Box",
            isAutoReconnect = false,
            switchingTarget = true,
            switchingHost = false,
        )
        assertNull(switchedToDefault.activeAgentId)
        assertNull(switchedToDefault.sessionId)
        assertTrue(switchedToDefault.items.isEmpty())
        assertNull(switchedToDefault.gitStatus)
        assertTrue(switchedToDefault.workspaceFiles.isEmpty())
        assertTrue(switchedToDefault.worktrees.isEmpty())
        assertTrue(switchedToDefault.inlineReview.comments.isEmpty())
    }

    @Test
    fun parseFleetSearchPreservesAgentId() {
        val json = JSONObject(
            """
            {
              "searched_hosts": 2,
              "hits": [
                {
                  "host_id": "h-2",
                  "host_name": "bazzite",
                  "host_web_url": "https://bazzite.ts.net/acp/ui",
                  "host_ws_url": "wss://bazzite.ts.net/acp",
                  "is_self": false,
                  "session_id": "s-99",
                  "agent_id": "omp",
                  "session_title": "Bug",
                  "cwd": "/srv/app",
                  "snippet": "matched"
                }
              ]
            }
            """.trimIndent(),
        )
        val res = FleetJsonParsers.parseFleetSearch(json)
        assertEquals(1, res.hits.size)
        assertEquals("omp", res.hits[0].agentId)
    }

    @Test
    fun cancellableHttpDisconnectsTrackedConnectionOnJobCancellation() = runBlocking {
        val started = CountDownLatch(1)
        val disconnected = CountDownLatch(1)
        val disconnectCalled = AtomicBoolean(false)
        val fakeConn = object : HttpURLConnection(URL("http://127.0.0.1:9123/api/sessions")) {
            override fun disconnect() {
                disconnectCalled.set(true)
                disconnected.countDown()
            }
            override fun usingProxy(): Boolean = false
            override fun connect() = Unit
        }
        val job = launch(Dispatchers.IO) {
            try {
                CancellableHttp.run {
                    CancellableHttp.track(fakeConn)
                    started.countDown()
                    disconnected.await(3, TimeUnit.SECONDS)
                }
            } catch (_: CancellationException) {
                // Expected on cancel
            }
        }
        assertTrue(started.await(3, TimeUnit.SECONDS))
        job.cancel()
        assertTrue(disconnected.await(3, TimeUnit.SECONDS))
        assertTrue(disconnectCalled.get())
        job.join()
    }
}
