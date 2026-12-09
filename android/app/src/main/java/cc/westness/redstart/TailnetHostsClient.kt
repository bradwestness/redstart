package cc.westness.redstart

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL

data class TailnetDiscoveredHost(
    val hostName: String,
    val dnsName: String,
    val os: String,
    val webUrl: String,
    val wsUrl: String,
    val authRequired: Boolean,
    val agentRunning: Boolean,
    val online: Boolean,
    val relay: String? = null,
    val tailscaleAuth: Boolean = false,
    val hostId: String? = null,
    val role: String? = null,
    val tags: List<String> = emptyList(),
    val meshVerified: Boolean = false,
)

data class TailnetHostsSnapshot(
    val selfHostId: String?,
    val selfHostName: String?,
    val selfTailnetDnsName: String?,
    val tailnetName: String?,
    val tailscaleAvailable: Boolean,
    val discoveredPeers: List<TailnetDiscoveredHost>,
)

/**
 * Queries `GET /api/hosts` on the currently connected `redstart-server` to discover sibling
 * Redstart hosts online on the user's Tailscale tailnet (zero-relay, authenticated).
 */
internal object TailnetHostsClient {
    private const val CONNECT_TIMEOUT_MS = 3_000
    private const val READ_TIMEOUT_MS = 8_000
    private const val MAX_RESPONSE_BYTES = 128 * 1024

    suspend fun fetch(
        wsUrl: String,
        token: String?,
        refresh: Boolean = false,
    ): TailnetHostsSnapshot? = withContext(Dispatchers.IO) {
        val query = if (refresh) "/api/hosts?refresh=1" else "/api/hosts"
        val candidates = ServerUrlResolver.candidateHttpEndpoints(wsUrl, query)
        for (endpoint in candidates) {
            val parsed = runCatching { fetchEndpoint(endpoint, token) }.getOrNull()
            if (parsed != null) return@withContext parsed
        }
        null
    }

    private fun fetchEndpoint(endpoint: String, token: String?): TailnetHostsSnapshot? {
        val conn = (URL(endpoint).openConnection() as? HttpURLConnection) ?: return null
        return try {
            conn.requestMethod = "GET"
            conn.instanceFollowRedirects = false
            conn.connectTimeout = CONNECT_TIMEOUT_MS
            conn.readTimeout = READ_TIMEOUT_MS
            conn.setRequestProperty("Accept", "application/json")
            if (!token.isNullOrBlank()) {
                conn.setRequestProperty("Authorization", "Bearer ${token.trim()}")
            }
            if (conn.responseCode !in 200..299) return null
            if (conn.contentLengthLong > MAX_RESPONSE_BYTES.toLong()) return null
            val bytes = conn.inputStream.use { stream ->
                readBoundedBytes(stream, MAX_RESPONSE_BYTES)
            } ?: return null
            parseJson(bytes.toString(Charsets.UTF_8))
        } finally {
            conn.disconnect()
        }
    }

    internal fun readBoundedBytes(stream: InputStream, maxBytes: Int = MAX_RESPONSE_BYTES): ByteArray? {
        val out = ByteArrayOutputStream()
        val buf = ByteArray(4096)
        var total = 0
        while (true) {
            val n = stream.read(buf)
            if (n <= 0) break
            total += n
            if (total > maxBytes) return null
            out.write(buf, 0, n)
        }
        return out.toByteArray()
    }

    internal fun parseJson(raw: String): TailnetHostsSnapshot? {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        val selfObj = root.optJSONObject("self_host")
        val peersArr = root.optJSONArray("discovered_peers") ?: JSONArray()
        val peers = buildList {
            for (i in 0 until peersArr.length()) {
                val obj = peersArr.optJSONObject(i) ?: continue
                val wsUrl = obj.optString("ws_url").trim()
                if (wsUrl.isEmpty() || ServerUrlResolver.parseValidatedWsUri(wsUrl) == null) continue
                val dnsName = obj.optString("dns_name").trim()
                val hostName = obj.optString("host_name").trim()
                    .ifBlank { ServerUrlResolver.defaultHostNameForUrl(wsUrl) }
                val tags = HostManifestClient.parseNonBlankStringList(obj.optJSONArray("tags"))
                add(
                    TailnetDiscoveredHost(
                        hostName = hostName,
                        dnsName = dnsName,
                        os = obj.optString("os").trim(),
                        webUrl = obj.optString("web_url").trim(),
                        wsUrl = wsUrl,
                        authRequired = obj.optBoolean("auth_required", true),
                        agentRunning = obj.optBoolean("agent_running", false),
                        online = obj.optBoolean("online", true),
                        relay = obj.optString("relay").takeIf { it.isNotBlank() && it != "null" },
                        tailscaleAuth = obj.optBoolean("tailscale_auth", false),
                        hostId = obj.optString("host_id").takeIf { it.isNotBlank() && it != "null" },
                        role = obj.optString("role").takeIf { it.isNotBlank() && it != "null" },
                        tags = tags,
                        meshVerified = obj.optBoolean("mesh_verified", false),
                    ),
                )
            }
        }
        return TailnetHostsSnapshot(
            selfHostId = selfObj?.optString("host_id")?.takeIf { it.isNotBlank() },
            selfHostName = selfObj?.optString("host_name")?.takeIf { it.isNotBlank() },
            selfTailnetDnsName = selfObj?.optString("tailnet_dns_name")?.takeIf { it.isNotBlank() },
            tailnetName = root.optString("tailnet_name").takeIf { it.isNotBlank() },
            tailscaleAvailable = root.optBoolean("tailscale_available", false),
            discoveredPeers = peers,
        )
    }
}
