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

internal object UnifiedMenuApi {
    private const val CONNECT_TIMEOUT_MS = 4_000
    private const val READ_TIMEOUT_MS = 10_000
    private const val LAUNCH_TIMEOUT_MS = 20_000
    private const val MAX_BYTES = 512 * 1024

    suspend fun fetchFleetSessions(
        wsUrl: String,
        token: String?,
        includeArchived: Boolean = false,
    ): FleetSessionsSnapshotUi? {
        val path = "/api/fleet/sessions?limit=60&include_archived=$includeArchived"
        return getJson(wsUrl, token, path)?.let(::parseFleetSessionsSnapshot)
    }

    suspend fun fetchLaunchTargets(
        wsUrl: String,
        token: String?,
    ): LaunchTargetsSnapshotUi? =
        getJson(wsUrl, token, "/api/fleet/launch-targets")?.let(::parseLaunchTargetsSnapshot)

    suspend fun fetchHostDirectories(
        wsUrl: String,
        token: String?,
        hostId: String,
        path: String? = null,
    ): DirectoryListUi? {
        val cleanHost = hostId.trim()
        if (cleanHost.isEmpty()) return null
        val hostQ = encodeQuery(cleanHost)
        val pathQ = path?.trim()?.takeIf { it.isNotEmpty() }?.let { "&path=${encodeQuery(it)}" }.orEmpty()
        return getJson(wsUrl, token, "/api/fleet/dirs?host_id=$hostQ$pathQ")?.let(::parseDirectoryListJson)
    }

    fun parseDirectoryListJson(obj: JSONObject): DirectoryListUi {
        val entries = parseArray(obj.optJSONArray("entries")) { e ->
            val name = e.optString("name", "").trim()
            val entryPath = e.optString("path", "").trim()
            if (name.isEmpty() || entryPath.isEmpty()) null else DirectoryEntryUi(
                name = name,
                path = entryPath,
                isGitRepo = e.optBoolean("is_git_repo", false),
            )
        }
        return DirectoryListUi(
            currentDir = obj.optString("current_dir", "").ifBlank { "/" },
            parentDir = obj.optString("parent_dir", "").ifBlank { null },
            filter = obj.optString("filter", ""),
            exists = obj.optBoolean("exists", false),
            entries = entries,
        )
    }

    private fun encodeQuery(raw: String): String =
        URLEncoder.encode(raw, "UTF-8").replace("+", "%20")

    suspend fun launchSession(
        wsUrl: String,
        token: String?,
        hostId: String?,
        agentId: String?,
        cwd: String?,
    ): Result<FleetLaunchResultUi> {
        val body = JSONObject().apply {
            if (!hostId.isNullOrBlank()) put("host_id", hostId)
            if (!agentId.isNullOrBlank()) put("agent_id", agentId)
            if (!cwd.isNullOrBlank()) put("cwd", cwd)
            put("wake_if_offline", true)
        }
        return postJson(wsUrl, token, "/api/fleet/launch", body, LAUNCH_TIMEOUT_MS)
            .mapCatching(::parseFleetLaunchResult)
    }

    suspend fun updateRemoteSessionMeta(
        wsUrl: String,
        token: String?,
        hostId: String,
        sessionId: String,
        pinned: Boolean? = null,
        archived: Boolean? = null,
    ): Result<Pair<Boolean?, Boolean?>> {
        val cleanHost = hostId.trim()
        val cleanSid = sessionId.trim()
        if (cleanHost.isEmpty() || cleanSid.isEmpty()) {
            return Result.failure(IllegalArgumentException("host_id and session_id are required"))
        }
        if (pinned == null && archived == null) {
            return Result.failure(IllegalArgumentException("at least one metadata field is required"))
        }
        val body = JSONObject().apply {
            put("host_id", cleanHost)
            put("session_id", cleanSid)
            if (pinned != null) put("pinned", pinned)
            if (archived != null) put("archived", archived)
        }
        return postJson(wsUrl, token, "/api/fleet/sessions/meta", body, READ_TIMEOUT_MS)
            .map { obj -> parseRemoteSessionMetaResult(obj, pinned, archived) }
    }

    internal fun parseRemoteSessionMetaResult(
        obj: JSONObject,
        requestedPinned: Boolean?,
        requestedArchived: Boolean?,
    ): Pair<Boolean?, Boolean?> {
        val nextPin = if (obj.has("pinned") && !obj.isNull("pinned")) {
            obj.opt("pinned") as? Boolean ?: requestedPinned
        } else {
            requestedPinned
        }
        val nextArch = if (obj.has("archived") && !obj.isNull("archived")) {
            obj.opt("archived") as? Boolean ?: requestedArchived
        } else {
            requestedArchived
        }
        return Pair(nextPin, nextArch)
    }

    fun patchSnapshotSessionMeta(
        snapshot: FleetSessionsSnapshotUi,
        hostId: String,
        sessionId: String,
        pinned: Boolean?,
        archived: Boolean?,
    ): FleetSessionsSnapshotUi = snapshot.copy(
        sessions = snapshot.sessions.map { item ->
            if (!item.isSelf && item.hostId == hostId && item.sessionId == sessionId) {
                item.copy(
                    pinned = pinned ?: item.pinned,
                    archived = archived ?: item.archived,
                )
            } else {
                item
            }
        },
    )

    fun parseFleetSessionsSnapshot(obj: JSONObject): FleetSessionsSnapshotUi {
        val hosts = parseArray(obj.optJSONArray("hosts")) { h ->
            val id = h.optString("host_id", "").trim()
            if (id.isEmpty()) null else FleetSessionHostUi(
                hostId = id,
                hostName = h.optString("host_name", id),
                isSelf = h.optBoolean("is_self", false),
                reachable = h.optBoolean("reachable", true),
            )
        }
        val agents = parseArray(obj.optJSONArray("agents")) { a ->
            val id = a.optString("id", "").trim()
            if (id.isEmpty()) null else FleetSessionAgentUi(
                id = id,
                label = a.optString("label", id).ifBlank { id },
            )
        }
        val sessions = parseArray(obj.optJSONArray("sessions")) { s ->
            val sid = s.optString("session_id", "").trim()
            if (sid.isEmpty()) null else UnifiedSessionUi(
                hostId = s.optString("host_id", ""),
                hostName = s.optString("host_name", ""),
                hostWebUrl = s.optString("host_web_url", ""),
                hostWsUrl = s.optString("host_ws_url", ""),
                isSelf = s.optBoolean("is_self", false),
                agentId = s.optString("agent_id", ""),
                agentLabel = s.optString("agent_label", "").ifBlank { s.optString("agent_id", "") },
                sessionId = sid,
                title = s.optString("title", "").ifBlank { null },
                cwd = s.optString("cwd", "").ifBlank { null },
                updatedAt = s.optLong("updated_at", 0L),
                pinned = s.optBoolean("pinned", false),
                archived = s.optBoolean("archived", false),
                activeTurnLabel = s.optJSONObject("active_turn")?.optString("label", "")?.ifBlank { null },
                liveState = s.optString("live_state", "").ifBlank { null },
            )
        }
        val errors = parseArray(obj.optJSONArray("errors")) { e ->
            val hostId = e.optString("host_id", "").trim()
            val hostName = e.optString("host_name", hostId).trim().ifBlank { hostId }
            val error = e.optString("error", "").trim()
            if (hostName.isEmpty() || error.isEmpty()) null else FleetSessionHostErrorUi(
                hostId = hostId,
                hostName = hostName,
                error = error,
            )
        }
        return FleetSessionsSnapshotUi(
            selfHostId = obj.optString("self_host_id", ""),
            selfHostName = obj.optString("self_host_name", ""),
            hasMultipleHosts = obj.optBoolean("has_multiple_hosts", hosts.size > 1),
            hosts = hosts,
            agents = agents,
            sessions = sessions,
            errors = errors,
            catalogRev = obj.optLong("catalog_rev", 0L).coerceAtLeast(0L),
        )
    }

    fun parseLaunchTargetsSnapshot(obj: JSONObject): LaunchTargetsSnapshotUi {
        val hosts = parseArray(obj.optJSONArray("hosts")) { h ->
            val id = h.optString("host_id", "").trim()
            if (id.isEmpty()) null else LaunchHostUi(
                hostId = id,
                hostName = h.optString("host_name", id),
                isSelf = h.optBoolean("is_self", false),
                role = h.optString("role", "host"),
                online = h.optBoolean("online", false),
                canWake = h.optBoolean("can_wake", false),
                webUrl = h.optString("web_url", ""),
                wsUrl = h.optString("ws_url", ""),
                defaultCwd = h.optString("default_cwd", "").ifBlank { null },
                agents = parseArray(h.optJSONArray("agents")) { a ->
                    val aid = a.optString("id", "").trim()
                    if (aid.isEmpty()) null else LaunchAgentUi(
                        id = aid,
                        name = a.optString("name", aid).ifBlank { aid },
                        running = a.optBoolean("running", false),
                        isDefault = a.optBoolean("is_default", false),
                        remoteHostId = a.optString("remote_host_id", "").ifBlank { null },
                        remoteHostName = a.optString("remote_host_name", "").ifBlank { null },
                        remoteAgentId = a.optString("remote_agent_id", "").ifBlank { null },
                    )
                },
            )
        }
        val repos = parseArray(obj.optJSONArray("repos")) { r ->
            val key = r.optString("key", "").trim()
            val locs = parseArray(r.optJSONArray("locations")) { l ->
                val hid = l.optString("host_id", "").trim()
                val path = l.optString("path", "").trim()
                if (hid.isEmpty() || path.isEmpty()) null else RepoHostLocationUi(
                    hostId = hid,
                    hostName = l.optString("host_name", hid),
                    isSelf = l.optBoolean("is_self", false),
                    path = path,
                    branch = l.optString("branch", "").ifBlank { null },
                    online = l.optBoolean("online", false),
                    canWake = l.optBoolean("can_wake", false),
                    score = l.optInt("score", 0),
                    agents = parseStringList(l.optJSONArray("agents")),
                )
            }
            if (key.isEmpty() || locs.isEmpty()) null else UnifiedLaunchRepoUi(
                key = key,
                name = r.optString("name", key),
                gitRemoteUrl = r.optString("git_remote_url", "").ifBlank { null },
                recommendedHostId = r.optString("recommended_host_id", locs.first().hostId),
                locations = locs,
            )
        }
        return LaunchTargetsSnapshotUi(
            selfHostId = obj.optString("self_host_id", ""),
            selfHostName = obj.optString("self_host_name", ""),
            hasMultipleHosts = obj.optBoolean("has_multiple_hosts", hosts.size > 1),
            hosts = hosts,
            repos = repos,
        )
    }

    fun parseFleetLaunchResult(obj: JSONObject): FleetLaunchResultUi = FleetLaunchResultUi(
        isSelf = obj.optBoolean("is_self", false),
        hostId = obj.optString("host_id", ""),
        hostName = obj.optString("host_name", ""),
        hostWebUrl = obj.optString("host_web_url", ""),
        hostWsUrl = obj.optString("host_ws_url", ""),
        agentId = obj.optString("agent_id", ""),
        sessionId = obj.optString("session_id", "").ifBlank { null },
        cwd = obj.optString("cwd", ""),
        waking = obj.optBoolean("waking", false),
    )

    private fun <T> parseArray(arr: JSONArray?, mapper: (JSONObject) -> T?): List<T> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val item = arr.optJSONObject(i) ?: continue
                mapper(item)?.let(::add)
            }
        }
    }

    private fun parseStringList(arr: JSONArray?): List<String> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val s = arr.optString(i, "").trim()
                if (s.isNotEmpty()) add(s)
            }
        }
    }

    private suspend fun getJson(wsUrl: String, token: String?, path: String): JSONObject? =
        withContext(Dispatchers.IO) {
            val urls = ServerUrlResolver.candidateHttpEndpoints(wsUrl, path)
            for (endpoint in urls) {
                val conn = (URL(endpoint).openConnection() as? HttpURLConnection) ?: continue
                try {
                    conn.requestMethod = "GET"
                    conn.instanceFollowRedirects = false
                    conn.connectTimeout = CONNECT_TIMEOUT_MS
                    conn.readTimeout = READ_TIMEOUT_MS
                    conn.setRequestProperty("Accept", "application/json")
                    token?.trim()?.takeIf { it.isNotEmpty() }?.let {
                        conn.setRequestProperty("Authorization", "Bearer $it")
                    }
                    if (conn.responseCode in 200..299) {
                        val bytes = readBounded(conn.inputStream)
                        return@withContext JSONObject(bytes.toString(Charsets.UTF_8))
                    }
                } catch (_: Exception) {
                    // Try next candidate endpoint.
                } finally {
                    conn.disconnect()
                }
            }
            null
        }

    private suspend fun postJson(
        wsUrl: String,
        token: String?,
        path: String,
        body: JSONObject,
        readTimeoutMs: Int,
    ): Result<JSONObject> = withContext(Dispatchers.IO) {
        val urls = ServerUrlResolver.candidateHttpEndpoints(wsUrl, path)
        var lastErr = "No reachable endpoint"
        for (endpoint in urls) {
            val conn = (URL(endpoint).openConnection() as? HttpURLConnection) ?: continue
            try {
                conn.requestMethod = "POST"
                conn.doOutput = true
                conn.instanceFollowRedirects = false
                conn.connectTimeout = CONNECT_TIMEOUT_MS
                conn.readTimeout = readTimeoutMs
                conn.setRequestProperty("Content-Type", "application/json")
                conn.setRequestProperty("Accept", "application/json")
                token?.trim()?.takeIf { it.isNotEmpty() }?.let {
                    conn.setRequestProperty("Authorization", "Bearer $it")
                }
                val payload = body.toString().toByteArray(Charsets.UTF_8)
                conn.outputStream.use { it.write(payload) }
                val code = conn.responseCode
                val stream = if (code in 200..299) conn.inputStream else conn.errorStream
                val text = stream?.let { readBounded(it).toString(Charsets.UTF_8) }.orEmpty()
                if (code in 200..299) {
                    return@withContext Result.success(JSONObject(text))
                }
                val errMsg = runCatching { JSONObject(text).optString("error", "") }.getOrDefault("")
                lastErr = errMsg.ifBlank { "HTTP $code" }
                if (code != 404) return@withContext Result.failure(IllegalStateException(lastErr))
            } catch (e: Exception) {
                lastErr = e.message ?: "Request failed"
            } finally {
                conn.disconnect()
            }
        }
        Result.failure(IllegalStateException(lastErr))
    }

    private fun readBounded(stream: InputStream): ByteArray {
        val out = ByteArrayOutputStream()
        val buf = ByteArray(8192)
        var total = 0
        stream.use { input ->
            while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                total += n
                if (total > MAX_BYTES) error("Response exceeded $MAX_BYTES bytes")
                out.write(buf, 0, n)
            }
        }
        return out.toByteArray()
    }
}
