package cc.westness.redstart

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class McpHubTest {
    @Test
    fun parsesHubSnapshotCatalogAndOverlapWarnings() {
        val snap = parseMcpHubSnapshot(
            JSONObject().apply {
                put("callback_url", "https://box.tail.ts.net/api/mcp-oauth/callback")
                put(
                    "servers",
                    JSONArray().put(
                        JSONObject().apply {
                            put("id", "linear")
                            put("name", "Linear")
                            put("transport", "http")
                            put("endpoint_url", "https://mcp.linear.app/mcp")
                            put("auth_mode", "oauth2")
                            put("status", "auth_expired")
                            put("needs_reconnect", true)
                            put("share_with_fleet", true)
                            put("require_approval", JSONArray(listOf("delete_issue")))
                        },
                    ),
                )
                put(
                    "overlaps",
                    JSONArray().put(
                        JSONObject().apply {
                            put("server_id", "linear")
                            put("server_name", "Linear")
                            put("source_agent", "Claude Code")
                            put("config_path", "~/.claude.json")
                            put("local_entry_name", "linear")
                            put("hint", "Duplicate local entry")
                        },
                    ),
                )
            },
        )
        assertEquals(1, snap.servers.size)
        assertEquals("linear", snap.servers[0].id)
        assertTrue(snap.servers[0].needsReconnect)
        assertTrue(snap.servers[0].shareWithFleet)
        assertEquals(listOf("delete_issue"), snap.servers[0].requireApproval)
        assertEquals(1, snap.overlaps.size)
        assertEquals("Claude Code", snap.overlaps[0].sourceAgent)

        val catalog = parseMcpCatalogResponse(
            JSONObject().put(
                "catalog",
                JSONArray().put(
                    JSONObject().apply {
                        put("id", "sentry")
                        put("name", "Sentry")
                        put("category", "Observability")
                        put("description", "Stack traces")
                        put("transport", "http")
                        put("auth_mode", "oauth2")
                    },
                ),
            ),
        )
        assertEquals(1, catalog.size)
        assertEquals("sentry", catalog[0].id)
    }

    @Test
    fun parsesRemoteSharedMcpProvidersAndLocalOverrides() {
        val snap = parseMcpHubSnapshot(
            JSONObject().apply {
                put("host_name", "macbook")
                put("has_mesh_peers", true)
                put(
                    "servers",
                    JSONArray().put(
                        JSONObject().apply {
                            put("id", "github")
                            put("name", "GitHub")
                            put("transport", "http")
                            put("status", "connected")
                            put("share_with_fleet", false)
                            put("overrides_remote_hosts", JSONArray(listOf("workstation")))
                        },
                    ),
                )
                put(
                    "remote_servers",
                    JSONArray().put(
                        JSONObject().apply {
                            put("id", "linear")
                            put("name", "Linear")
                            put("active_host_id", "host-ws")
                            put("active_host_name", "workstation")
                            put("enabled", true)
                            put("status", "connected")
                            put("needs_reconnect", false)
                            put("attach_default", true)
                            put("require_approval_count", 2)
                            put(
                                "providers",
                                JSONArray()
                                    .put(
                                        JSONObject().apply {
                                            put("host_id", "host-ws")
                                            put("host_name", "workstation")
                                            put("status", "connected")
                                            put("needs_reconnect", false)
                                            put("attach_default", true)
                                            put("require_approval_count", 2)
                                        },
                                    )
                                    .put(
                                        JSONObject().apply {
                                            put("host_id", "host-lab")
                                            put("host_name", "homelab")
                                            put("status", "auth_expired")
                                            put("needs_reconnect", true)
                                        },
                                    ),
                            )
                        },
                    ),
                )
            },
        )
        assertEquals("macbook", snap.hostName)
        assertTrue(snap.hasMeshPeers)
        assertEquals(listOf("workstation"), snap.servers[0].overridesRemoteHosts)
        assertEquals(1, snap.remoteServers.size)
        val linear = snap.remoteServers[0]
        assertEquals("linear", linear.id)
        assertEquals("workstation", linear.activeHostName)
        assertEquals(2, linear.providers.size)
        assertEquals(2, linear.requireApprovalCount)
        assertTrue(linear.enabled)
    }

    @Test
    fun parsesReconnectPhoneActionAndClearsOnHostSwitch() {
        val ev = parsePhoneBridgeEvent(
            JSONObject().apply {
                put("action", "mcp_reconnect_needed")
                put("server_id", "notion")
                put("server_name", "Notion")
            },
        )
        assertTrue(ev is PhoneBridgeEvent.McpReconnectNeeded)
        val s1 = applyPhoneBridgeEventToState(RedstartUiState(), ev!!)
        assertNotNull(s1.pendingMcpReconnect)
        assertEquals("notion", s1.pendingMcpReconnect?.serverId)
        assertEquals("Notion", s1.pendingMcpReconnect?.serverName)

        val cleared = SessionLifecycleReducers.applyConnectStart(
            current = s1,
            trimmedUrl = "wss://host-b.ts.net/acp",
            cwd = ".",
            token = "tok-b",
            hostName = "Host B",
            isAutoReconnect = false,
            switchingTarget = true,
            switchingHost = true,
        )
        assertNull(cleared.pendingMcpReconnect)

        val payload = UpsertMcpHubServerPayload(
            name = "GitHub",
            endpointUrl = "https://api.githubcopilot.com/mcp/",
            shareWithFleet = true,
            requireApproval = listOf("merge_pr"),
        ).toJson()
        assertEquals("GitHub", payload.getString("name"))
        assertTrue(payload.getBoolean("share_with_fleet"))
        assertFalse(payload.has("bearer_token"))

        // Omitted policy fields on catalog payload must not serialize empty defaults that wipe server policies.
        val catalogPayload = UpsertMcpHubServerPayload(
            id = "linear",
            name = "Linear",
            catalogId = "linear",
            endpointUrl = "https://mcp.linear.app/mcp",
        ).toJson()
        assertFalse(catalogPayload.has("share_with_fleet"))
        assertFalse(catalogPayload.has("require_approval"))
        assertFalse(catalogPayload.has("attach_default"))
    }

    @Test
    fun dismissedReconnectAlertReTriggersOnSubsequentEventForSameServer() {
        val ev1 = parsePhoneBridgeEvent(
            JSONObject().apply {
                put("action", "mcp_reconnect_needed")
                put("server_id", "linear")
                put("server_name", "Linear")
            },
        )!!
        val s1 = applyPhoneBridgeEventToState(RedstartUiState(), ev1)
        assertEquals("linear", s1.pendingMcpReconnect?.serverId)

        val dismissed = dismissPendingMcpReconnectInState(s1)
        assertNull(dismissed.pendingMcpReconnect)

        // A subsequent reconnect event for the same server must re-trigger the dialog.
        val s2 = applyPhoneBridgeEventToState(dismissed, ev1)
        assertNotNull(s2.pendingMcpReconnect)
        assertEquals("linear", s2.pendingMcpReconnect?.serverId)
    }
}
