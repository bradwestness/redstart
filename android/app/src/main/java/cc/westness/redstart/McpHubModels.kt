package cc.westness.redstart

import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

data class McpHubServerUi(
    val id: String,
    val name: String,
    val transport: String,
    val endpointUrl: String? = null,
    val stdioCommand: String? = null,
    val authMode: String = "oauth2",
    val status: String = "needs_auth",
    val needsReconnect: Boolean = false,
    val lastError: String? = null,
    val attachDefault: Boolean = true,
    val shareWithFleet: Boolean = false,
    val requireApproval: List<String> = emptyList(),
    val enabled: Boolean = true,
    val proxyPath: String = "",
    val overridesRemoteHosts: List<String> = emptyList(),
)

data class McpHubRemoteProviderUi(
    val hostId: String,
    val hostName: String,
    val status: String = "connected",
    val needsReconnect: Boolean = false,
    val attachDefault: Boolean = true,
    val requireApprovalCount: Int = 0,
)

data class McpHubRemoteServerUi(
    val id: String,
    val name: String,
    val activeHostId: String,
    val activeHostName: String,
    val providers: List<McpHubRemoteProviderUi> = emptyList(),
    val enabled: Boolean = true,
    val preferredHostId: String? = null,
    val status: String = "connected",
    val needsReconnect: Boolean = false,
    val attachDefault: Boolean = true,
    val requireApprovalCount: Int = 0,
    val proxyPath: String = "",
)

data class McpCatalogEntryUi(
    val id: String,
    val name: String,
    val category: String,
    val description: String,
    val transport: String,
    val endpointUrl: String? = null,
    val stdioCommand: String? = null,
    val authMode: String = "oauth2",
    val defaultScopes: String? = null,
)

data class McpOverlapWarningUi(
    val serverId: String,
    val serverName: String,
    val sourceAgent: String,
    val configPath: String,
    val localEntryName: String,
    val hint: String,
)

data class McpHubSnapshotUi(
    val servers: List<McpHubServerUi> = emptyList(),
    val remoteServers: List<McpHubRemoteServerUi> = emptyList(),
    val hostName: String = "",
    val hasMeshPeers: Boolean = false,
    val overlaps: List<McpOverlapWarningUi> = emptyList(),
    val callbackUrl: String = "",
)

data class PendingMcpReconnectUi(
    val serverId: String,
    val serverName: String,
)

data class UpsertMcpHubServerPayload(
    val id: String? = null,
    val name: String,
    val catalogId: String? = null,
    val transport: String = "http",
    val endpointUrl: String? = null,
    val stdioCommand: String? = null,
    val authMode: String = "oauth2",
    val oauthClientId: String? = null,
    val oauthScopes: String? = null,
    val bearerToken: String? = null,
    val attachDefault: Boolean? = null,
    val shareWithFleet: Boolean? = null,
    val requireApproval: List<String>? = null,
) {
    fun toJson(): JSONObject = JSONObject().apply {
        if (!id.isNullOrBlank()) put("id", id)
        put("name", name)
        if (!catalogId.isNullOrBlank()) put("catalog_id", catalogId)
        put("transport", transport)
        if (!endpointUrl.isNullOrBlank()) put("endpoint_url", endpointUrl)
        if (!stdioCommand.isNullOrBlank()) put("stdio_command", stdioCommand)
        put("auth_mode", authMode)
        if (!oauthClientId.isNullOrBlank()) put("oauth_client_id", oauthClientId)
        if (!oauthScopes.isNullOrBlank()) put("oauth_scopes", oauthScopes)
        if (!bearerToken.isNullOrBlank()) put("bearer_token", bearerToken)
        attachDefault?.let { put("attach_default", it) }
        shareWithFleet?.let { put("share_with_fleet", it) }
        requireApproval?.let { put("require_approval", JSONArray(it)) }
        put("enabled", true)
    }
}

fun dismissPendingMcpReconnectInState(current: RedstartUiState): RedstartUiState =
    current.copy(pendingMcpReconnect = null)

fun parseMcpReconnectEvent(params: JSONObject): PendingMcpReconnectUi? {
    val id = params.optString("server_id").trim()
    if (id.isEmpty()) return null
    val name = params.optString("server_name").trim().ifBlank { id }
    return PendingMcpReconnectUi(serverId = id, serverName = name)
}

fun parseMcpHubSnapshot(obj: JSONObject): McpHubSnapshotUi {
    val serversArr = obj.optJSONArray("servers")
    val servers = buildList {
        if (serversArr != null) {
            for (i in 0 until serversArr.length()) {
                serversArr.optJSONObject(i)?.let(::parseServerObj)?.let(::add)
            }
        }
    }
    val overlapsArr = obj.optJSONArray("overlaps")
    val overlaps = buildList {
        if (overlapsArr != null) {
            for (i in 0 until overlapsArr.length()) {
                val o = overlapsArr.optJSONObject(i) ?: continue
                add(
                    McpOverlapWarningUi(
                        serverId = o.optString("server_id"),
                        serverName = o.optString("server_name"),
                        sourceAgent = o.optString("source_agent"),
                        configPath = o.optString("config_path"),
                        localEntryName = o.optString("local_entry_name"),
                        hint = o.optString("hint"),
                    ),
                )
            }
        }
    }
    val remoteArr = obj.optJSONArray("remote_servers")
    val remoteServers = buildList {
        if (remoteArr != null) {
            for (i in 0 until remoteArr.length()) {
                remoteArr.optJSONObject(i)?.let(::parseRemoteServerObj)?.let(::add)
            }
        }
    }
    return McpHubSnapshotUi(
        servers = servers,
        remoteServers = remoteServers,
        hostName = obj.optString("host_name").trim(),
        hasMeshPeers = obj.optBoolean("has_mesh_peers", false),
        overlaps = overlaps,
        callbackUrl = obj.optString("callback_url"),
    )
}

fun parseMcpCatalogResponse(obj: JSONObject): List<McpCatalogEntryUi> {
    val arr = obj.optJSONArray("catalog") ?: return emptyList()
    return buildList {
        for (i in 0 until arr.length()) {
            val c = arr.optJSONObject(i) ?: continue
            val id = c.optString("id").trim()
            if (id.isEmpty()) continue
            add(
                McpCatalogEntryUi(
                    id = id,
                    name = c.optString("name", id),
                    category = c.optString("category"),
                    description = c.optString("description"),
                    transport = c.optString("transport", "http"),
                    endpointUrl = c.optString("endpoint_url").trim().ifBlank { null },
                    stdioCommand = c.optString("stdio_command").trim().ifBlank { null },
                    authMode = c.optString("auth_mode", "oauth2"),
                    defaultScopes = c.optString("default_scopes").trim().ifBlank { null },
                ),
            )
        }
    }
}

private fun parseServerObj(s: JSONObject): McpHubServerUi? {
    val id = s.optString("id").trim()
    if (id.isEmpty()) return null
    val reqArr = s.optJSONArray("require_approval")
    val reqApproval = buildList {
        if (reqArr != null) {
            for (i in 0 until reqArr.length()) {
                val item = reqArr.optString(i).trim()
                if (item.isNotEmpty()) add(item)
            }
        }
    }
    return McpHubServerUi(
        id = id,
        name = s.optString("name", id),
        transport = s.optString("transport", "http"),
        endpointUrl = s.optString("endpoint_url").trim().ifBlank { null },
        stdioCommand = s.optString("stdio_command").trim().ifBlank { null },
        authMode = s.optString("auth_mode", "oauth2"),
        status = s.optString("status", "needs_auth"),
        needsReconnect = s.optBoolean("needs_reconnect", false),
        lastError = s.optString("last_error").trim().ifBlank { null },
        attachDefault = s.optBoolean("attach_default", true),
        shareWithFleet = s.optBoolean("share_with_fleet", false),
        requireApproval = reqApproval,
        enabled = s.optBoolean("enabled", true),
        proxyPath = s.optString("proxy_path"),
        overridesRemoteHosts = parseStringArray(s.optJSONArray("overrides_remote_hosts")),
    )
}

private fun parseStringArray(arr: org.json.JSONArray?): List<String> = buildList {
    if (arr != null) {
        for (i in 0 until arr.length()) {
            val item = arr.optString(i).trim()
            if (item.isNotEmpty()) add(item)
        }
    }
}

private fun parseRemoteServerObj(r: JSONObject): McpHubRemoteServerUi? {
    val id = r.optString("id").trim()
    val activeHostId = r.optString("active_host_id").trim()
    if (id.isEmpty() || activeHostId.isEmpty()) return null
    val provArr = r.optJSONArray("providers")
    val providers = buildList {
        if (provArr != null) {
            for (i in 0 until provArr.length()) {
                val p = provArr.optJSONObject(i) ?: continue
                val hid = p.optString("host_id").trim()
                if (hid.isEmpty()) continue
                add(
                    McpHubRemoteProviderUi(
                        hostId = hid,
                        hostName = p.optString("host_name", hid),
                        status = p.optString("status", "connected"),
                        needsReconnect = p.optBoolean("needs_reconnect", false),
                        attachDefault = p.optBoolean("attach_default", true),
                        requireApprovalCount = p.optInt("require_approval_count", 0),
                    ),
                )
            }
        }
    }
    return McpHubRemoteServerUi(
        id = id,
        name = r.optString("name", id),
        activeHostId = activeHostId,
        activeHostName = r.optString("active_host_name", activeHostId),
        providers = providers,
        enabled = r.optBoolean("enabled", true),
        preferredHostId = r.optString("preferred_host_id").trim().ifBlank { null },
        status = r.optString("status", "connected"),
        needsReconnect = r.optBoolean("needs_reconnect", false),
        attachDefault = r.optBoolean("attach_default", true),
        requireApprovalCount = r.optInt("require_approval_count", 0),
        proxyPath = r.optString("proxy_path"),
    )
}

internal object McpHubApiClient {
    private const val CONNECT_TIMEOUT_MS = 4_000
    private const val READ_TIMEOUT_MS = 15_000
    private const val MAX_RESPONSE_BYTES = 256 * 1024

    suspend fun fetchSnapshot(wsUrl: String, token: String?): McpHubSnapshotUi? =
        withContext(Dispatchers.IO) {
            getJson(wsUrl, token, "/api/mcp-hub/servers")?.let(::parseMcpHubSnapshot)
        }

    suspend fun fetchCatalog(wsUrl: String, token: String?): List<McpCatalogEntryUi> =
        withContext(Dispatchers.IO) {
            getJson(wsUrl, token, "/api/mcp-hub/catalog")?.let(::parseMcpCatalogResponse).orEmpty()
        }

    suspend fun upsertServer(
        wsUrl: String,
        token: String?,
        payload: UpsertMcpHubServerPayload,
    ): Result<McpHubServerUi> = withContext(Dispatchers.IO) {
        val body = payload.toJson().toString().toByteArray(Charsets.UTF_8)
        for (ep in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/mcp-hub/servers")) {
            val res = runCatching { request(ep, "POST", token, body) }.getOrNull() ?: continue
            if (res.first in 200..299) {
                val parsed = runCatching { parseServerObj(JSONObject(res.second)) }.getOrNull()
                if (parsed != null) return@withContext Result.success(parsed)
            } else {
                val msg = runCatching { JSONObject(res.second).optString("error") }.getOrNull()
                    ?.ifBlank { null } ?: "HTTP ${res.first}"
                return@withContext Result.failure(IllegalStateException(msg))
            }
        }
        Result.failure(IllegalStateException("Host unreachable"))
    }

    suspend fun deleteServer(wsUrl: String, token: String?, id: String): Boolean =
        withContext(Dispatchers.IO) {
            val enc = URLEncoder.encode(id, "UTF-8")
            for (ep in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/mcp-hub/servers/$enc")) {
                val res = runCatching { request(ep, "DELETE", token, null) }.getOrNull() ?: continue
                if (res.first in 200..299) return@withContext true
            }
            false
        }

    suspend fun updateServerFlags(
        wsUrl: String,
        token: String?,
        id: String,
        shareWithFleet: Boolean? = null,
        attachDefault: Boolean? = null,
    ): Result<Unit> = withContext(Dispatchers.IO) {
        val body = JSONObject().apply {
            shareWithFleet?.let { put("share_with_fleet", it) }
            attachDefault?.let { put("attach_default", it) }
        }.toString().toByteArray(Charsets.UTF_8)
        val enc = URLEncoder.encode(id, "UTF-8")
        for (ep in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/mcp-hub/servers/$enc/flags")) {
            val res = runCatching { request(ep, "POST", token, body) }.getOrNull() ?: continue
            if (res.first in 200..299) return@withContext Result.success(Unit)
            val msg = runCatching { JSONObject(res.second).optString("error") }.getOrNull()
                ?.ifBlank { null } ?: "HTTP ${res.first}"
            return@withContext Result.failure(IllegalStateException(msg))
        }
        Result.failure(IllegalStateException("Host unreachable"))
    }

    suspend fun updateRemoteOverride(
        wsUrl: String,
        token: String?,
        id: String,
        enabled: Boolean? = null,
        preferredHostId: String? = null,
    ): Result<Unit> = withContext(Dispatchers.IO) {
        val body = JSONObject().apply {
            enabled?.let { put("enabled", it) }
            preferredHostId?.let { put("preferred_host_id", it) }
        }.toString().toByteArray(Charsets.UTF_8)
        val enc = URLEncoder.encode(id, "UTF-8")
        for (ep in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/mcp-hub/remote/$enc")) {
            val res = runCatching { request(ep, "POST", token, body) }.getOrNull() ?: continue
            if (res.first in 200..299) return@withContext Result.success(Unit)
            val msg = runCatching { JSONObject(res.second).optString("error") }.getOrNull()
                ?.ifBlank { null } ?: "HTTP ${res.first}"
            return@withContext Result.failure(IllegalStateException(msg))
        }
        Result.failure(IllegalStateException("Host unreachable"))
    }

    suspend fun startOAuth(wsUrl: String, token: String?, serverId: String): Result<String> =
        withContext(Dispatchers.IO) {
            val enc = URLEncoder.encode(serverId, "UTF-8")
            val body = "{}".toByteArray(Charsets.UTF_8)
            for (ep in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/mcp-hub/servers/$enc/oauth/start")) {
                val res = runCatching { request(ep, "POST", token, body) }.getOrNull() ?: continue
                if (res.first in 200..299) {
                    val url = runCatching { JSONObject(res.second).optString("authorize_url") }.getOrNull()
                        ?.trim().orEmpty()
                    if (url.startsWith("https://") || url.startsWith("http://")) {
                        return@withContext Result.success(url)
                    }
                } else {
                    val msg = runCatching { JSONObject(res.second).optString("error") }.getOrNull()
                        ?.ifBlank { null } ?: "HTTP ${res.first}"
                    return@withContext Result.failure(IllegalStateException(msg))
                }
            }
            Result.failure(IllegalStateException("Could not start OAuth flow"))
        }

    private fun getJson(wsUrl: String, token: String?, path: String): JSONObject? {
        for (ep in ServerUrlResolver.candidateHttpEndpoints(wsUrl, path)) {
            val res = runCatching { request(ep, "GET", token, null) }.getOrNull() ?: continue
            if (res.first in 200..299) {
                return runCatching { JSONObject(res.second) }.getOrNull()
            }
        }
        return null
    }

    private fun request(
        endpoint: String,
        method: String,
        token: String?,
        body: ByteArray?,
    ): Pair<Int, String> {
        val conn = (URL(endpoint).openConnection() as HttpURLConnection).apply {
            requestMethod = method
            instanceFollowRedirects = false
            connectTimeout = CONNECT_TIMEOUT_MS
            readTimeout = READ_TIMEOUT_MS
            if (!token.isNullOrBlank()) setRequestProperty("Authorization", "Bearer $token")
            if (body != null) {
                doOutput = true
                setRequestProperty("Content-Type", "application/json")
                setFixedLengthStreamingMode(body.size)
            }
        }
        return try {
            if (body != null) conn.outputStream.use { it.write(body) }
            val code = conn.responseCode
            val stream = if (code in 200..299) conn.inputStream else conn.errorStream
            code to readBounded(stream)
        } finally {
            conn.disconnect()
        }
    }

    private fun readBounded(stream: InputStream?): String {
        if (stream == null) return ""
        val out = ByteArrayOutputStream()
        val buf = ByteArray(4096)
        var total = 0
        stream.use { input ->
            while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                val allowed = (MAX_RESPONSE_BYTES - total).coerceAtLeast(0)
                if (allowed == 0) break
                out.write(buf, 0, minOf(n, allowed))
                total += minOf(n, allowed)
            }
        }
        return out.toString(Charsets.UTF_8.name())
    }
}
