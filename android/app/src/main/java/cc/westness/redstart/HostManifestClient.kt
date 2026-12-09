package cc.westness.redstart

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
data class HostManifestInfo(
    val hostId: String,
    val hostName: String,
    val role: String,
    val tailscaleAuthMode: String,
    val tailscaleAuthActive: Boolean,
    val tailscaleTags: List<String>,
    val callerAuthKind: String,
    val callerLogin: String?,
    val callerNodeName: String?,
    val callerCapabilities: List<String>,
) {
    fun summaryTitle(): String {
        val who = callerLogin ?: callerNodeName
        return when (callerAuthKind) {
            "tailscale_owner" -> if (!who.isNullOrBlank()) "Signed in via Tailscale ($who)" else "Signed in via Tailscale"
            "tailscale_peer" -> if (!who.isNullOrBlank()) "Tailscale Mesh Peer ($who)" else "Tailscale Mesh Peer"
            "bearer_token" -> "Authenticated via bearer token"
            "session_cookie" -> "Signed in via session cookie"
            "query_token" -> "Authenticated via query token"
            "no_auth_configured" -> "Open loopback access (no token)"
            else -> "Host authentication unavailable"
        }
    }

    fun summarySubtitle(): String = buildList {
        add("Mode: $tailscaleAuthMode")
        add(if (tailscaleAuthActive) "Tailscale active" else "Tailscale inactive")
        if (role.isNotBlank()) add("Role: $role")
        if (tailscaleTags.isNotEmpty()) add("Tags: ${tailscaleTags.joinToString(", ")}")
    }.joinToString(" · ")
}

/**
 * Fetches `GET /api/host/manifest` from the active `redstart-server` to inspect Tailscale
 * identity auth mode, node role/tags, and resolved caller capabilities.
 */
internal object HostManifestClient {
    private const val CONNECT_TIMEOUT_MS = 3_000
    private const val READ_TIMEOUT_MS = 6_000
    private const val MAX_RESPONSE_BYTES = 128 * 1024

    suspend fun fetch(wsUrl: String, token: String?): HostManifestInfo? = withContext(Dispatchers.IO) {
        val candidates = ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/host/manifest")
        for (endpoint in candidates) {
            val parsed = runCatching { fetchEndpoint(endpoint, token) }.getOrNull()
            if (parsed != null) return@withContext parsed
        }
        null
    }

    private fun fetchEndpoint(endpoint: String, token: String?): HostManifestInfo? {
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
                TailnetHostsClient.readBoundedBytes(stream, MAX_RESPONSE_BYTES)
            } ?: return null
            parseJson(bytes.toString(Charsets.UTF_8))
        } finally {
            conn.disconnect()
        }
    }

    internal fun parseNonBlankStringList(arr: JSONArray?): List<String> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val value = arr.optString(i).trim()
                if (value.isNotEmpty()) add(value)
            }
        }
    }

    internal fun parseJson(raw: String): HostManifestInfo? {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        val hostId = root.optString("host_id").trim()
        if (hostId.isEmpty()) return null
        val caller = root.optJSONObject("caller")
        return HostManifestInfo(
            hostId = hostId,
            hostName = root.optString("host_name").trim(),
            role = root.optString("role", "host").trim(),
            tailscaleAuthMode = root.optString("tailscale_auth_mode", "auto").trim(),
            tailscaleAuthActive = root.optBoolean("tailscale_auth_active", false),
            tailscaleTags = parseNonBlankStringList(root.optJSONArray("tailscale_tags")),
            callerAuthKind = caller?.optString("auth_kind").orEmpty().ifBlank { "unknown" },
            callerLogin = caller?.optString("login")?.takeIf { it.isNotBlank() && it != "null" },
            callerNodeName = caller?.optString("node_name")?.takeIf { it.isNotBlank() && it != "null" },
            callerCapabilities = parseNonBlankStringList(caller?.optJSONArray("capabilities")),
        )
    }
}
