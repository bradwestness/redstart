package cc.westness.redstart

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class TailscaleMeshClientTest {

    @Test
    fun parsesHostManifestAndFormatsCallerSummary() {
        val raw = """
            {
              "host_id": "host-bazzite",
              "host_name": "bazzite",
              "role": "host",
              "tailscale_auth_mode": "auto",
              "tailscale_auth_active": true,
              "tailscale_tags": ["tag:redstart"],
              "caller": {
                "auth_kind": "tailscale_owner",
                "login": "brad@example.com",
                "node_name": "pixel.tail99.ts.net",
                "capabilities": ["sessions", "fleet_read", "peer_admin"]
              }
            }
        """.trimIndent()

        val manifest = HostManifestClient.parseJson(raw)!!
        assertEquals("host-bazzite", manifest.hostId)
        assertEquals("host", manifest.role)
        assertTrue(manifest.tailscaleAuthActive)
        assertEquals(listOf("tag:redstart"), manifest.tailscaleTags)
        assertEquals("Signed in via Tailscale (brad@example.com)", manifest.summaryTitle())
        assertTrue(manifest.summarySubtitle().contains("Mode: auto"))
        assertTrue(manifest.summarySubtitle().contains("Tailscale active"))
        assertNull(HostManifestClient.parseJson("not json"))
        assertNull(HostManifestClient.parseJson("{}"))
    }

    @Test
    fun parsesTailnetDiscoveredHostZeroTokenAndMeshMetadata() {
        val raw = """
            {
              "self_host": {"host_id": "self-1", "host_name": "bazzite"},
              "tailnet_name": "tail99.ts.net",
              "tailscale_available": true,
              "discovered_peers": [
                {
                  "host_name": "macbook",
                  "dns_name": "macbook.tail99.ts.net",
                  "os": "macOS",
                  "web_url": "https://macbook.tail99.ts.net:8444/",
                  "ws_url": "wss://macbook.tail99.ts.net:8444/acp",
                  "auth_required": true,
                  "tailscale_auth": true,
                  "host_id": "host-mac",
                  "role": "host",
                  "tags": ["tag:redstart"],
                  "mesh_verified": true,
                  "agent_running": true,
                  "online": true
                }
              ]
            }
        """.trimIndent()

        val snap = TailnetHostsClient.parseJson(raw)!!
        assertEquals(1, snap.discoveredPeers.size)
        val peer = snap.discoveredPeers[0]
        assertTrue(peer.tailscaleAuth)
        assertTrue(peer.meshVerified)
        assertEquals("host-mac", peer.hostId)
        assertEquals("host", peer.role)
        assertEquals(listOf("tag:redstart"), peer.tags)
    }

    @Test
    fun parsesFleetPeerMeshSourceAndSandboxRole() {
        val json = JSONObject(
            """
            {
              "peers": [
                {
                  "id": "mesh-sb1",
                  "name": "sandbox-1",
                  "web_url": "https://sb1.tail99.ts.net:8444/",
                  "ws_url": "wss://sb1.tail99.ts.net:8444/acp",
                  "host_id": "host-sb1",
                  "has_token": false,
                  "enabled": true,
                  "source": "tailscale_mesh",
                  "role": "sandbox",
                  "tailscale_tags": ["tag:redstart-sandbox"]
                }
              ]
            }
            """.trimIndent(),
        )
        val peers = FleetJsonParsers.parseFleetPeers(json)
        assertEquals(1, peers.size)
        assertTrue(peers[0].isTailscaleMesh)
        assertEquals("sandbox", peers[0].role)
        assertEquals(listOf("tag:redstart-sandbox"), peers[0].tailscaleTags)
        assertFalse(peers[0].hasToken)
    }
}
