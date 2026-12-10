package cc.westness.redstart

import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

internal enum class UnifiedFilterTab { ALL, LIVE, PINNED }

internal data class UnifiedSessionUi(
    val hostId: String,
    val hostName: String,
    val hostWebUrl: String,
    val hostWsUrl: String,
    val isSelf: Boolean,
    val agentId: String,
    val agentLabel: String,
    val sessionId: String,
    val title: String?,
    val cwd: String?,
    val updatedAt: Long,
    val pinned: Boolean,
    val archived: Boolean,
    val activeTurnLabel: String?,
    val liveState: String?,
) {
    val isLive: Boolean
        get() = !activeTurnLabel.isNullOrBlank() || liveState == "live_local"
}

internal data class FleetSessionHostUi(
    val hostId: String,
    val hostName: String,
    val isSelf: Boolean,
    val reachable: Boolean,
)

internal data class FleetSessionAgentUi(
    val id: String,
    val label: String,
)

internal data class FleetSessionHostErrorUi(
    val hostId: String,
    val hostName: String,
    val error: String,
)

internal data class FleetSessionsSnapshotUi(
    val selfHostId: String,
    val selfHostName: String,
    val hasMultipleHosts: Boolean,
    val hosts: List<FleetSessionHostUi>,
    val agents: List<FleetSessionAgentUi>,
    val sessions: List<UnifiedSessionUi>,
    val errors: List<FleetSessionHostErrorUi> = emptyList(),
)

internal data class LaunchAgentUi(
    val id: String,
    val name: String,
    val running: Boolean,
    val isDefault: Boolean,
)

internal data class LaunchHostUi(
    val hostId: String,
    val hostName: String,
    val isSelf: Boolean,
    val role: String,
    val online: Boolean,
    val canWake: Boolean,
    val webUrl: String,
    val wsUrl: String,
    val defaultCwd: String?,
    val agents: List<LaunchAgentUi>,
)

internal data class RepoHostLocationUi(
    val hostId: String,
    val hostName: String,
    val isSelf: Boolean,
    val path: String,
    val branch: String?,
    val online: Boolean,
    val canWake: Boolean,
    val score: Int,
    val agents: List<String>,
)

internal data class UnifiedLaunchRepoUi(
    val key: String,
    val name: String,
    val gitRemoteUrl: String?,
    val recommendedHostId: String,
    val locations: List<RepoHostLocationUi>,
)

internal data class LaunchTargetsSnapshotUi(
    val selfHostId: String,
    val selfHostName: String,
    val hasMultipleHosts: Boolean,
    val hosts: List<LaunchHostUi>,
    val repos: List<UnifiedLaunchRepoUi>,
)

internal data class FleetLaunchResultUi(
    val isSelf: Boolean,
    val hostId: String,
    val hostName: String,
    val hostWebUrl: String,
    val hostWsUrl: String,
    val agentId: String,
    val sessionId: String?,
    val cwd: String,
    val waking: Boolean,
)

internal data class UnifiedFilterState(
    val tab: UnifiedFilterTab = UnifiedFilterTab.ALL,
    val hostId: String? = null,
    val agentId: String? = null,
    val includeArchived: Boolean = false,
) {
    val advancedCount: Int
        get() = listOfNotNull(hostId, agentId).size + if (includeArchived) 1 else 0
}

internal object UnifiedMenuLogic {
    fun filterSessions(
        sessions: List<UnifiedSessionUi>,
        filters: UnifiedFilterState,
        query: String,
    ): List<UnifiedSessionUi> {
        val q = query.trim().lowercase()
        return sessions.filter { item ->
            val archivedOk = filters.includeArchived || !item.archived
            val tabOk = when (filters.tab) {
                UnifiedFilterTab.ALL -> true
                UnifiedFilterTab.LIVE -> item.isLive
                UnifiedFilterTab.PINNED -> item.pinned
            }
            val hostOk = filters.hostId == null || item.hostId == filters.hostId
            val agentOk = filters.agentId == null || item.agentId == filters.agentId
            val queryOk = q.isEmpty() || listOfNotNull(
                item.title,
                item.cwd,
                item.hostName,
                item.agentLabel,
                item.agentId,
                item.sessionId,
            ).any { it.lowercase().contains(q) }
            archivedOk && tabOk && hostOk && agentOk && queryOk
        }
    }

    fun pickRecommendedHost(
        repo: UnifiedLaunchRepoUi,
        preferredAgentId: String?,
    ): RepoHostLocationUi? = repo.locations.maxByOrNull { loc ->
        val agentBonus = if (!preferredAgentId.isNullOrBlank() && preferredAgentId in loc.agents) 25 else 0
        loc.score + agentBonus
    }

    fun folderName(cwd: String?): String {
        val clean = cwd?.trim()?.trimEnd('/', '\\').orEmpty()
        if (clean.isEmpty()) return ""
        return clean.split('/', '\\').lastOrNull { it.isNotBlank() } ?: clean
    }

    fun formatRowMetaLine(
        item: UnifiedSessionUi,
        showHostTag: Boolean,
        showAgentTag: Boolean,
    ): String = buildList {
        if (showAgentTag && item.agentLabel.isNotBlank()) add(item.agentLabel)
        if (showHostTag && item.hostName.isNotBlank()) add(item.hostName)
        folderName(item.cwd).takeIf { it.isNotBlank() }?.let(::add)
        formatShortAge(item.updatedAt).takeIf { it.isNotBlank() }?.let(::add)
    }.joinToString(" · ")

    private val RawUuidRegex = Regex(
        "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
        RegexOption.IGNORE_CASE,
    )

    fun formatDisplayTitle(title: String?, cwd: String?, sessionId: String): String {
        val clean = title?.trim().orEmpty()
        if (clean.isNotEmpty() && !RawUuidRegex.matches(clean)) return clean
        val folder = folderName(cwd)
        if (folder.isNotEmpty()) return folder
        val sid = sessionId.trim()
        if (sid.isNotEmpty() && !RawUuidRegex.matches(sid)) return sid
        return "Untitled session"
    }

    fun formatShortAge(epochSecs: Long, nowMs: Long = System.currentTimeMillis()): String {
        if (epochSecs <= 0L) return ""
        val diff = ((nowMs / 1000L) - epochSecs).coerceAtLeast(0L)
        return when {
            diff < 60L -> "now"
            diff < 3600L -> "${diff / 60L}m"
            diff < 86_400L -> "${diff / 3600L}h"
            else -> "${diff / 86_400L}d"
        }
    }
}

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
