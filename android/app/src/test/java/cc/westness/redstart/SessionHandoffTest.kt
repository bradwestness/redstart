package cc.westness.redstart

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.redstart_core.SessionInfo

@RunWith(RobolectricTestRunner::class)
class SessionHandoffTest {
    @Test
    fun formatAgentChipLabelShowsViaHostOnlyForRemoteAgents() {
        assertEquals("Qwen Local", formatAgentChipLabel("Qwen Local", null))
        assertEquals("Qwen Local", formatAgentChipLabel("Qwen Local", "   "))
        assertEquals(
            "Claude Code · via MacBook Pro",
            formatAgentChipLabel("Claude Code", "MacBook Pro"),
        )
    }

    @Test
    fun parseServerAgentJsonPreservesOptionalRemoteFields() {
        val raw = JSONObject(
            """
            {
              "id": "remote_mac_claude_deadbeef",
              "label": "Claude Code",
              "command": "claude via MacBook",
              "ws_path": "/acp/remote_mac_claude_deadbeef",
              "running": true,
              "remote_host_id": "mac-1",
              "remote_host_name": "MacBook",
              "remote_agent_id": "claude"
            }
            """.trimIndent(),
        )
        val parsed = parseServerAgentJson(raw)
        assertNotNull(parsed)
        assertEquals("remote_mac_claude_deadbeef", parsed!!.id)
        assertEquals("mac-1", parsed.remoteHostId)
        assertEquals("MacBook", parsed.remoteHostName)
        assertEquals("claude", parsed.remoteAgentId)
        assertTrue(parsed.running)
    }

    @Test
    fun parseHandoffResponseDecodesValidAndRejectsIncompletePayloads() {
        val ok = SessionHandoffApi.parseHandoffResponse(
            """
            {
              "session_id": "sess-2",
              "agent_id": "remote_mac_claude_deadbeef",
              "agent_label": "Claude Code",
              "cwd": "/repos/redstart",
              "title": "Fix -> Claude Code",
              "handoff_parent_id": "sess-1",
              "remote_host_id": "mac-1",
              "remote_host_name": "MacBook",
              "seeded": true
            }
            """.trimIndent(),
        )
        assertNotNull(ok)
        assertEquals("sess-2", ok!!.sessionId)
        assertEquals("MacBook", ok.remoteHostName)
        assertTrue(ok.seeded)

        assertNull(SessionHandoffApi.parseHandoffResponse("""{"session_id":""}"""))
    }

    @Test
    fun buildSessionHandoffActionSkipsRemoteHostRowsAndCapturesSelfRows() {
        val session = SessionInfo(id = "s-1", title = "Work", cwd = "/repos/app")
        val state = RedstartUiState(isConnected = true, activeAgentId = "qwen", cwd = "/repos/app")
        var captured: HandoffRequestTarget? = null

        val action = buildSessionHandoffAction(
            target = session,
            state = state,
            item = null,
            onCloseDrawer = {},
            onRequestHandoff = { captured = it },
        )
        assertNotNull(action)
        action!!.invoke()
        assertEquals("s-1", captured?.sessionId)
        assertEquals("qwen", captured?.sourceAgentId)
        assertEquals("/repos/app", captured?.cwd)

        val remoteRow = UnifiedSessionUi(
            hostId = "peer-2",
            hostName = "Peer",
            hostWebUrl = "https://peer.ts.net",
            hostWsUrl = "wss://peer.ts.net/acp",
            isSelf = false,
            agentId = "claude",
            agentLabel = "Claude",
            sessionId = "s-remote",
            title = "Remote",
            cwd = "/remote/app",
            updatedAt = 0L,
            pinned = false,
            archived = false,
            activeTurnLabel = null,
            liveState = null,
        )
        assertNull(
            buildSessionHandoffAction(
                target = session,
                state = state,
                item = remoteRow,
                onCloseDrawer = {},
                onRequestHandoff = {},
            ),
        )
    }
}
