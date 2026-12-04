package cc.westness.redstart

import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder

data class GitFileChangeUi(
    val path: String,
    val status: String,
    val staged: Boolean,
    val added: Int,
    val removed: Int,
)

data class GitStatusUi(
    val isRepo: Boolean = false,
    val branch: String? = null,
    val ahead: Int = 0,
    val behind: Int = 0,
    val files: List<GitFileChangeUi> = emptyList(),
)

data class GpuStatsUi(
    val name: String,
    val tempC: Int?,
    val utilPct: Int?,
    val memUsedMb: Long?,
    val memTotalMb: Long?,
)

data class HostStatsUi(
    val hostname: String,
    val os: String,
    val arch: String,
    val uptimeSecs: Long?,
    val loadAvg: List<Double>,
    val cpuCores: Int,
    val memUsedMb: Long?,
    val memTotalMb: Long?,
    val diskUsedGb: Double?,
    val diskTotalGb: Double?,
    val gpu: GpuStatsUi?,
    val gpus: List<GpuStatsUi> = listOfNotNull(gpu),
    val runningAgents: List<String>,
)

data class CommitFileStatUi(
    val path: String,
    val added: Int,
    val removed: Int,
    val binary: Boolean,
)

data class CommitDetailUi(
    val hash: String,
    val shortHash: String,
    val parents: List<String>,
    val author: String,
    val authorEmail: String,
    val timestamp: Long,
    val subject: String,
    val body: String,
    val files: List<CommitFileStatUi>,
)

data class DirectoryEntryUi(
    val name: String,
    val path: String,
    val isGitRepo: Boolean,
)

data class DirectoryListUi(
    val currentDir: String,
    val parentDir: String?,
    val filter: String,
    val exists: Boolean,
    val entries: List<DirectoryEntryUi>,
)

data class FilePreviewUi(
    val path: String,
    val content: String,
    val isDiff: Boolean,
    val truncated: Boolean,
    val isBinary: Boolean = false,
    val mimeType: String = "text/plain",
    val sizeBytes: Long = 0L,
    val rawBytes: ByteArray? = null,
    val commitDetail: CommitDetailUi? = null,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is FilePreviewUi) return false
        return path == other.path &&
            content == other.content &&
            isDiff == other.isDiff &&
            truncated == other.truncated &&
            isBinary == other.isBinary &&
            mimeType == other.mimeType &&
            sizeBytes == other.sizeBytes &&
            rawBytes.contentEquals(other.rawBytes) &&
            commitDetail == other.commitDetail
    }

    override fun hashCode(): Int {
        var result = path.hashCode()
        result = 31 * result + content.hashCode()
        result = 31 * result + isDiff.hashCode()
        result = 31 * result + truncated.hashCode()
        result = 31 * result + isBinary.hashCode()
        result = 31 * result + mimeType.hashCode()
        result = 31 * result + sizeBytes.hashCode()
        result = 31 * result + (rawBytes?.contentHashCode() ?: 0)
        result = 31 * result + (commitDetail?.hashCode() ?: 0)
        return result
    }
}

data class GraphEdgeUi(
    val fromCol: Int,
    val toCol: Int,
    val colorIdx: Int,
)

data class GitGraphCommitUi(
    val hash: String,
    val shortHash: String,
    val parents: List<String>,
    val author: String,
    val timestamp: Long,
    val subject: String,
    val refs: List<String>,
    val col: Int,
    val colorIdx: Int,
    val passThrough: List<Int>,
    val inEdges: List<GraphEdgeUi>,
    val outEdges: List<GraphEdgeUi>,
)

data class GitHistoryUi(
    val isRepo: Boolean,
    val path: String?,
    val maxLanes: Int,
    val commits: List<GitGraphCommitUi>,
)

data class ClientStateUi(
    val activeAgentId: String?,
    val activeSessionId: String?,
    val activeCwd: String?,
    val lastSessionsByAgent: Map<String, String>,
    val busySendMode: String? = null,
)

data class ScheduledTaskUi(
    val id: String,
    val name: String,
    val prompt: String,
    val cronExpr: String,
    val agentId: String?,
    val cwd: String,
    val reuseSession: Boolean,
    val enabled: Boolean,
    val lastRunAt: Long?,
    val lastStatus: String?,
    val lastError: String?,
    val lastSessionId: String?,
    val lastPreview: String?,
    val nextRunAt: Long?,
)

/**
 * Lightweight HTTP client querying `redstart-server`'s workspace and `/host/stats` endpoints.
 */
data class ActiveTurnUi(
    val agentId: String,
    val sessionId: String,
    val label: String,
    val startedAt: Long,
)

data class PersistedEventUi(
    val itemKey: String,
    val kind: String,
    val toolCallId: String?,
    val title: String?,
    val toolKind: String?,
    val status: String?,
    val thought: String,
    val body: String,
    val rawJson: String?,
)

data class SessionHistoryUi(
    val sessionId: String,
    val items: List<PersistedEventUi>,
    val planJson: String?,
    val activeTurn: ActiveTurnUi?,
)

object WorkspaceClient {
    fun fetchGitStatus(wsUrl: String, token: String?, cwd: String): GitStatusUi? {
        val qs = "cwd=${enc(cwd)}"
        val json = getJson(wsUrl, token, "/workspace/git", qs) ?: return null
        val arr = json.optJSONArray("files")
        val files = buildList {
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val o = arr.optJSONObject(i) ?: continue
                    val path = o.optString("path")
                    if (path.isBlank()) continue
                    add(
                        GitFileChangeUi(
                            path = path,
                            status = o.optString("status", "M"),
                            staged = o.optBoolean("staged", false),
                            added = o.optInt("added", 0),
                            removed = o.optInt("removed", 0),
                        ),
                    )
                }
            }
        }
        return GitStatusUi(
            isRepo = json.optBoolean("is_repo", false),
            branch = json.optString("branch").takeIf { it.isNotBlank() && it != "null" },
            ahead = json.optInt("ahead", 0),
            behind = json.optInt("behind", 0),
            files = files,
        )
    }

    fun fetchGitHistory(wsUrl: String, token: String?, cwd: String, path: String? = null): GitHistoryUi? {
        val qs = buildString {
            append("cwd=").append(enc(cwd))
            if (!path.isNullOrBlank()) append("&path=").append(enc(path))
        }
        val json = getJson(wsUrl, token, "/workspace/history", qs) ?: return null
        val arr = json.optJSONArray("commits") ?: JSONArray()
        val commits = buildList {
            for (i in 0 until arr.length()) {
                val o = arr.optJSONObject(i) ?: continue
                fun parseInts(key: String): List<Int> {
                    val a = o.optJSONArray(key) ?: return emptyList()
                    return List(a.length()) { idx -> a.optInt(idx) }
                }
                fun parseStrings(key: String): List<String> {
                    val a = o.optJSONArray(key) ?: return emptyList()
                    return buildList {
                        for (idx in 0 until a.length()) {
                            a.optString(idx).takeIf { it.isNotBlank() }?.let(::add)
                        }
                    }
                }
                fun parseEdges(key: String): List<GraphEdgeUi> {
                    val a = o.optJSONArray(key) ?: return emptyList()
                    return buildList {
                        for (idx in 0 until a.length()) {
                            val e = a.optJSONObject(idx) ?: continue
                            add(
                                GraphEdgeUi(
                                    fromCol = e.optInt("from_col"),
                                    toCol = e.optInt("to_col"),
                                    colorIdx = e.optInt("color_idx"),
                                ),
                            )
                        }
                    }
                }
                add(
                    GitGraphCommitUi(
                        hash = o.optString("hash"),
                        shortHash = o.optString("short_hash"),
                        parents = parseStrings("parents"),
                        author = o.optString("author"),
                        timestamp = o.optLong("timestamp", 0L),
                        subject = o.optString("subject"),
                        refs = parseStrings("refs"),
                        col = o.optInt("col"),
                        colorIdx = o.optInt("color_idx"),
                        passThrough = parseInts("pass_through"),
                        inEdges = parseEdges("in_edges"),
                        outEdges = parseEdges("out_edges"),
                    ),
                )
            }
        }
        return GitHistoryUi(
            isRepo = json.optBoolean("is_repo", false),
            path = json.optString("path").takeIf { it.isNotBlank() },
            maxLanes = json.optInt("max_lanes", 1),
            commits = commits,
        )
    }

    fun fetchCommitDiff(wsUrl: String, token: String?, cwd: String, hash: String, path: String? = null): FilePreviewUi? {
        val qs = buildString {
            append("cwd=").append(enc(cwd))
            append("&hash=").append(enc(hash))
            if (!path.isNullOrBlank()) append("&path=").append(enc(path))
        }
        val json = getJson(wsUrl, token, "/workspace/commit", qs) ?: return null
        val diff = json.optString("diff", "")
        val commitHash = json.optString("hash", hash).ifBlank { hash }
        val parentsArr = json.optJSONArray("parents")
        val parents = buildList {
            if (parentsArr != null) {
                for (i in 0 until parentsArr.length()) {
                    parentsArr.optString(i).takeIf { it.isNotBlank() }?.let(::add)
                }
            }
        }
        val filesArr = json.optJSONArray("files")
        val files = buildList {
            if (filesArr != null) {
                for (i in 0 until filesArr.length()) {
                    val f = filesArr.optJSONObject(i) ?: continue
                    val fPath = f.optString("path")
                    if (fPath.isBlank()) continue
                    add(
                        CommitFileStatUi(
                            path = fPath,
                            added = f.optInt("added", 0),
                            removed = f.optInt("removed", 0),
                            binary = f.optBoolean("binary", false),
                        ),
                    )
                }
            }
        }
        val detail = if (json.has("subject") || json.has("author")) {
            CommitDetailUi(
                hash = commitHash,
                shortHash = json.optString("short_hash", commitHash.take(7)).ifBlank { commitHash.take(7) },
                parents = parents,
                author = json.optString("author", ""),
                authorEmail = json.optString("author_email", ""),
                timestamp = json.optLong("timestamp", 0L),
                subject = json.optString("subject", ""),
                body = json.optString("body", ""),
                files = files,
            )
        } else {
            null
        }
        return FilePreviewUi(
            path = json.optString("path", hash.take(7)),
            content = diff,
            isDiff = true,
            truncated = json.optBoolean("truncated", false),
            commitDetail = detail,
        )
    }

    fun fetchDirectories(wsUrl: String, token: String?, cwd: String, path: String? = null): DirectoryListUi? {
        val qs = buildString {
            append("cwd=").append(enc(cwd))
            if (!path.isNullOrBlank()) append("&path=").append(enc(path))
        }
        val json = getJson(wsUrl, token, "/workspace/dirs", qs) ?: return null
        val arr = json.optJSONArray("entries")
        val entries = buildList {
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val o = arr.optJSONObject(i) ?: continue
                    val name = o.optString("name")
                    val entryPath = o.optString("path")
                    if (name.isBlank() || entryPath.isBlank()) continue
                    add(
                        DirectoryEntryUi(
                            name = name,
                            path = entryPath,
                            isGitRepo = o.optBoolean("is_git_repo", false),
                        ),
                    )
                }
            }
        }
        return DirectoryListUi(
            currentDir = json.optString("current_dir", cwd),
            parentDir = json.optString("parent_dir").takeIf { it.isNotBlank() && it != "null" },
            filter = json.optString("filter", ""),
            exists = json.optBoolean("exists", false),
            entries = entries,
        )
    }

    fun fetchGitDiff(wsUrl: String, token: String?, cwd: String, path: String): FilePreviewUi? {
        val qs = "cwd=${enc(cwd)}&path=${enc(path)}"
        val json = getJson(wsUrl, token, "/workspace/diff", qs) ?: return null
        return FilePreviewUi(
            path = json.optString("path", path),
            content = json.optString("diff", ""),
            isDiff = true,
            truncated = json.optBoolean("truncated", false),
        )
    }

    fun fetchFiles(wsUrl: String, token: String?, cwd: String, query: String): List<String>? {
        val qs = buildString {
            append("cwd=").append(enc(cwd))
            if (query.isNotBlank()) {
                append("&q=").append(enc(query.trim()))
            }
        }
        val json = getJson(wsUrl, token, "/workspace/files", qs) ?: return null
        val arr = json.optJSONArray("files") ?: return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                arr.optString(i).takeIf { it.isNotBlank() }?.let(::add)
            }
        }
    }

    fun fetchFileContent(wsUrl: String, token: String?, cwd: String, path: String): FilePreviewUi? {
        val qs = "cwd=${enc(cwd)}&path=${enc(path)}"
        val json = getJson(wsUrl, token, "/workspace/file", qs) ?: return null
        val isBinary = json.optBoolean("is_binary", false)
        val mimeType = json.optString("mime_type", "text/plain")
        val sizeBytes = json.optLong("size_bytes", 0L)
        val rawBytes = if (isBinary && mimeType.startsWith("image/") && mimeType != "image/svg+xml") {
            getBytes(wsUrl, token, "/workspace/raw", qs)
        } else {
            null
        }
        return FilePreviewUi(
            path = json.optString("path", path),
            content = json.optString("content", ""),
            isDiff = false,
            truncated = json.optBoolean("truncated", false),
            isBinary = isBinary,
            mimeType = mimeType,
            sizeBytes = sizeBytes,
            rawBytes = rawBytes,
        )
    }

    fun fetchRawMedia(wsUrl: String, token: String?, cwd: String, path: String): ByteArray? {
        val qs = "cwd=${enc(cwd)}&path=${enc(path)}"
        return getBytes(wsUrl, token, "/workspace/raw", qs)
    }

    fun fetchSchedules(wsUrl: String, token: String?): List<ScheduledTaskUi>? {
        val arr = getJsonArray(wsUrl, token, "/api/schedules", "") ?: return null
        return buildList {
            for (i in 0 until arr.length()) {
                arr.optJSONObject(i)?.let { parseScheduledTask(it) }?.let(::add)
            }
        }
    }

    fun saveSchedule(
        wsUrl: String,
        token: String?,
        id: String?,
        name: String,
        prompt: String,
        cronExpr: String,
        agentId: String?,
        cwd: String,
        reuseSession: Boolean,
        enabled: Boolean,
    ): Result<ScheduledTaskUi> {
        val body = JSONObject().apply {
            if (!id.isNullOrBlank()) put("id", id)
            put("name", name)
            put("prompt", prompt)
            put("cron_expr", cronExpr)
            if (!agentId.isNullOrBlank()) put("agent_id", agentId)
            put("cwd", cwd)
            put("reuse_session", reuseSession)
            put("enabled", enabled)
        }.toString()
        val res = postJsonResult(wsUrl, token, "/api/schedules", body)
        return res.mapCatching { json ->
            parseScheduledTask(json) ?: error("Invalid schedule response")
        }
    }

    fun deleteSchedule(wsUrl: String, token: String?, id: String): Boolean {
        val encoded = enc(id)
        for (base in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/schedules/$encoded")) {
            var authRejected = false
            val ok = runCatching {
                val conn = (URL(base).openConnection() as HttpURLConnection).apply {
                    requestMethod = "DELETE"
                    connectTimeout = 3500
                    readTimeout = 4500
                    instanceFollowRedirects = false
                    if (!token.isNullOrBlank()) {
                        setRequestProperty("Authorization", "Bearer $token")
                    }
                }
                try {
                    val code = conn.responseCode
                    if (code == 401 || code == 403) {
                        authRejected = true
                        return@runCatching false
                    }
                    code in 200..299
                } finally {
                    conn.disconnect()
                }
            }.getOrDefault(false)
            if (ok) return true
            if (authRejected) return false
        }
        return false
    }

    fun runScheduleNow(wsUrl: String, token: String?, id: String): Result<ScheduledTaskUi> {
        val encoded = enc(id)
        val res = postJsonResult(wsUrl, token, "/api/schedules/$encoded/run", "{}")
        return res.mapCatching { json ->
            parseScheduledTask(json) ?: error("Invalid schedule response")
        }
    }

    private fun parseScheduledTask(o: JSONObject): ScheduledTaskUi? {
        val id = o.optString("id")
        if (id.isBlank()) return null
        fun optStr(key: String): String? = if (o.isNull(key)) null else o.optString(key).takeIf { it.isNotBlank() }
        fun optLongOrNull(key: String): Long? = if (o.isNull(key)) null else o.optLong(key, -1L).takeIf { it >= 0L }
        return ScheduledTaskUi(
            id = id,
            name = o.optString("name", id),
            prompt = o.optString("prompt", ""),
            cronExpr = o.optString("cron_expr", ""),
            agentId = optStr("agent_id"),
            cwd = o.optString("cwd", ""),
            reuseSession = o.optBoolean("reuse_session", false),
            enabled = o.optBoolean("enabled", true),
            lastRunAt = optLongOrNull("last_run_at"),
            lastStatus = optStr("last_status"),
            lastError = optStr("last_error"),
            lastSessionId = optStr("last_session_id"),
            lastPreview = optStr("last_preview"),
            nextRunAt = optLongOrNull("next_run_at"),
        )
    }

    private fun postJsonResult(wsUrl: String, token: String?, endpoint: String, body: String): Result<JSONObject> {
        var lastError = "Request failed"
        for (base in ServerUrlResolver.candidateHttpEndpoints(wsUrl, endpoint)) {
            var authRejected = false
            val attempt = runCatching {
                val conn = (URL(base).openConnection() as HttpURLConnection).apply {
                    requestMethod = "POST"
                    doOutput = true
                    connectTimeout = 3500
                    readTimeout = 4500
                    instanceFollowRedirects = false
                    setRequestProperty("Content-Type", "application/json")
                    setRequestProperty("Accept", "application/json")
                    if (!token.isNullOrBlank()) {
                        setRequestProperty("Authorization", "Bearer $token")
                    }
                }
                try {
                    conn.outputStream.use { it.write(body.toByteArray(Charsets.UTF_8)) }
                    val code = conn.responseCode
                    if (code == 401 || code == 403) {
                        authRejected = true
                        lastError = "Unauthorized ($code)"
                        return@runCatching null
                    }
                    if (code !in 200..299) {
                        val errText = runCatching {
                            conn.errorStream?.use { readBounded(it, 4096) }?.let { String(it, Charsets.UTF_8) }
                        }.getOrNull()?.trim()
                        lastError = errText?.takeIf { it.isNotEmpty() } ?: "HTTP $code"
                        if (code == 400) {
                            authRejected = true // Don't retry validation errors on alternate paths
                        }
                        return@runCatching null
                    }
                    val raw = conn.inputStream.use { readBounded(it, MAX_JSON_RESPONSE_BYTES) }
                        ?: return@runCatching null
                    JSONObject(String(raw, Charsets.UTF_8))
                } finally {
                    conn.disconnect()
                }
            }.getOrNull()
            if (attempt != null) return Result.success(attempt)
            if (authRejected) break
        }
        return Result.failure(IllegalStateException(lastError))
    }

    fun fetchHostStats(wsUrl: String, token: String?, cwd: String): HostStatsUi? {
        val qs = "cwd=${enc(cwd)}"
        val json = getJson(wsUrl, token, "/host/stats", qs) ?: return null
        val loadArr = json.optJSONArray("load_avg")
        val loads = buildList {
            if (loadArr != null) {
                for (i in 0 until loadArr.length()) {
                    add(loadArr.optDouble(i, 0.0))
                }
            }
        }
        fun parseGpu(g: JSONObject) = GpuStatsUi(
            name = g.optString("name", "GPU"),
            tempC = if (g.isNull("temp_c")) null else g.optInt("temp_c"),
            utilPct = if (g.isNull("util_pct")) null else g.optInt("util_pct"),
            memUsedMb = if (g.isNull("mem_used_mb")) null else g.optLong("mem_used_mb"),
            memTotalMb = if (g.isNull("mem_total_mb")) null else g.optLong("mem_total_mb"),
        )
        val gpusArr = json.optJSONArray("gpus")
        val gpus = buildList {
            if (gpusArr != null) {
                for (i in 0 until gpusArr.length()) {
                    gpusArr.optJSONObject(i)?.let { add(parseGpu(it)) }
                }
            }
        }
        val gpuObj = json.optJSONObject("gpu")
        val gpu = gpus.firstOrNull() ?: gpuObj?.let(::parseGpu)
        val resolvedGpus = if (gpus.isNotEmpty()) gpus else listOfNotNull(gpu)
        val agentsArr = json.optJSONArray("running_agents")
        val runningAgents = buildList {
            if (agentsArr != null) {
                for (i in 0 until agentsArr.length()) {
                    agentsArr.optString(i).takeIf { it.isNotBlank() }?.let(::add)
                }
            }
        }
        return HostStatsUi(
            hostname = json.optString("hostname", "workstation"),
            os = json.optString("os", ""),
            arch = json.optString("arch", ""),
            uptimeSecs = if (json.isNull("uptime_secs")) null else json.optLong("uptime_secs"),
            loadAvg = loads,
            cpuCores = json.optInt("cpu_cores", 1),
            memUsedMb = if (json.isNull("mem_used_mb")) null else json.optLong("mem_used_mb"),
            memTotalMb = if (json.isNull("mem_total_mb")) null else json.optLong("mem_total_mb"),
            diskUsedGb = if (json.isNull("disk_used_gb")) null else json.optDouble("disk_used_gb"),
            diskTotalGb = if (json.isNull("disk_total_gb")) null else json.optDouble("disk_total_gb"),
            gpu = gpu,
            gpus = resolvedGpus,
            runningAgents = runningAgents,
        )
    }

    fun fetchSessionMeta(wsUrl: String, token: String?): Pair<Set<String>, Set<String>>? {
        val arr = getJsonArray(wsUrl, token, "/api/meta", "") ?: return null
        val pinned = HashSet<String>()
        val archived = HashSet<String>()
        for (i in 0 until arr.length()) {
            val o = arr.optJSONObject(i) ?: continue
            val sid = o.optString("session_id")
            if (sid.isBlank()) continue
            if (o.optBoolean("pinned", false)) pinned.add(sid)
            if (o.optBoolean("archived", false)) archived.add(sid)
        }
        return pinned to archived
    }

    fun upsertSessionMeta(
        wsUrl: String,
        token: String?,
        sessionId: String,
        pinned: Boolean? = null,
        archived: Boolean? = null,
    ): Boolean {
        val payload = JSONObject().apply {
            put("session_id", sessionId)
            if (pinned != null) put("pinned", pinned)
            if (archived != null) put("archived", archived)
        }.toString()
        return postJson(wsUrl, token, "/api/meta", payload) != null
    }
    fun fetchClientState(wsUrl: String, token: String?): ClientStateUi? {
        val obj = getJson(wsUrl, token, "/api/state", "") ?: return null
        val byAgentObj = obj.optJSONObject("last_sessions_by_agent")
        val byAgent = LinkedHashMap<String, String>()
        if (byAgentObj != null) {
            val keys = byAgentObj.keys()
            while (keys.hasNext()) {
                val k = keys.next()
                val v = byAgentObj.optString(k)
                if (k.isNotBlank() && v.isNotBlank()) byAgent[k] = v
            }
        }
        return ClientStateUi(
            activeAgentId = obj.optString("active_agent_id").takeIf { it.isNotBlank() },
            activeSessionId = obj.optString("active_session_id").takeIf { it.isNotBlank() },
            activeCwd = obj.optString("active_cwd").takeIf { it.isNotBlank() },
            lastSessionsByAgent = byAgent,
            busySendMode = obj.optString("busy_send_mode").takeIf { it.isNotBlank() },
        )
    }
    fun saveClientState(
        wsUrl: String,
        token: String?,
        activeAgentId: String? = null,
        activeSessionId: String? = null,
        activeCwd: String? = null,
        busySendMode: String? = null,
    ): Boolean {
        val payload = JSONObject().apply {
            if (!activeAgentId.isNullOrBlank()) put("active_agent_id", activeAgentId)
            if (!activeSessionId.isNullOrBlank()) put("active_session_id", activeSessionId)
            if (!activeCwd.isNullOrBlank()) put("active_cwd", activeCwd)
            if (!busySendMode.isNullOrBlank()) put("busy_send_mode", busySendMode)
        }.toString()
        return postJson(wsUrl, token, "/api/state", payload) != null
    }

    fun searchServerSessions(wsUrl: String, token: String?, query: String): Map<String, String>? {
        val arr = getJsonArray(wsUrl, token, "/api/search", "q=${enc(query)}") ?: return null
        val out = LinkedHashMap<String, String>()
        for (i in 0 until arr.length()) {
            val o = arr.optJSONObject(i) ?: continue
            val sid = o.optString("session_id")
            val snip = o.optString("snippet")
            if (sid.isNotBlank() && snip.isNotBlank()) out[sid] = snip
        }
        return out
    }

    private fun enc(raw: String): String = URLEncoder.encode(raw, "UTF-8")
    private const val MAX_JSON_RESPONSE_BYTES = 4 * 1024 * 1024
    private const val MAX_RAW_RESPONSE_BYTES = 8 * 1024 * 1024

    private fun readBounded(stream: java.io.InputStream, maxBytes: Int): ByteArray? {
        val out = java.io.ByteArrayOutputStream()
        val buf = ByteArray(8192)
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

    private fun getBytes(wsUrl: String, token: String?, endpoint: String, queryString: String): ByteArray? {
        for (base in ServerUrlResolver.candidateHttpEndpoints(wsUrl, endpoint)) {
            val fullUrl = if (queryString.isNotBlank()) "$base?$queryString" else base
            var authRejected = false
            val bytes = runCatching {
                val conn = (URL(fullUrl).openConnection() as HttpURLConnection).apply {
                    requestMethod = "GET"
                    connectTimeout = 4000
                    readTimeout = 8000
                    instanceFollowRedirects = false
                    if (!token.isNullOrBlank()) {
                        setRequestProperty("Authorization", "Bearer $token")
                    }
                }
                try {
                    val code = conn.responseCode
                    if (code == 401 || code == 403) {
                        authRejected = true
                        return@runCatching null
                    }
                    if (code !in 200..299) return@runCatching null
                    conn.inputStream.use { readBounded(it, MAX_RAW_RESPONSE_BYTES) }
                } finally {
                    conn.disconnect()
                }
            }.getOrNull()
            if (bytes != null) return bytes
            if (authRejected) return null
        }
        return null
    }

    private fun getJsonArray(wsUrl: String, token: String?, endpoint: String, queryString: String): JSONArray? {
        for (base in ServerUrlResolver.candidateHttpEndpoints(wsUrl, endpoint)) {
            val fullUrl = if (queryString.isNotBlank()) "$base?$queryString" else base
            var authRejected = false
            val parsed = runCatching {
                val conn = (URL(fullUrl).openConnection() as HttpURLConnection).apply {
                    requestMethod = "GET"
                    connectTimeout = 3500
                    readTimeout = 4500
                    instanceFollowRedirects = false
                    setRequestProperty("Accept", "application/json")
                    if (!token.isNullOrBlank()) {
                        setRequestProperty("Authorization", "Bearer $token")
                    }
                }
                try {
                    val code = conn.responseCode
                    if (code == 401 || code == 403) {
                        authRejected = true
                        return@runCatching null
                    }
                    if (code !in 200..299) return@runCatching null
                    val raw = conn.inputStream.use { readBounded(it, MAX_JSON_RESPONSE_BYTES) }
                        ?: return@runCatching null
                    JSONArray(String(raw, Charsets.UTF_8))
                } finally {
                    conn.disconnect()
                }
            }.getOrNull()
            if (parsed != null) return parsed
            if (authRejected) return null
        }
        return null
    }

    private fun postJson(wsUrl: String, token: String?, endpoint: String, body: String): JSONObject? {
        for (base in ServerUrlResolver.candidateHttpEndpoints(wsUrl, endpoint)) {
            var authRejected = false
            val parsed = runCatching {
                val conn = (URL(base).openConnection() as HttpURLConnection).apply {
                    requestMethod = "POST"
                    doOutput = true
                    connectTimeout = 3500
                    readTimeout = 4500
                    instanceFollowRedirects = false
                    setRequestProperty("Content-Type", "application/json")
                    setRequestProperty("Accept", "application/json")
                    if (!token.isNullOrBlank()) {
                        setRequestProperty("Authorization", "Bearer $token")
                    }
                }
                try {
                    conn.outputStream.use { it.write(body.toByteArray(Charsets.UTF_8)) }
                    val code = conn.responseCode
                    if (code == 401 || code == 403) {
                        authRejected = true
                        return@runCatching null
                    }
                    if (code !in 200..299) return@runCatching null
                    val raw = conn.inputStream.use { readBounded(it, MAX_JSON_RESPONSE_BYTES) }
                        ?: return@runCatching null
                    JSONObject(String(raw, Charsets.UTF_8))
                } finally {
                    conn.disconnect()
                }
            }.getOrNull()
            if (parsed != null) return parsed
            if (authRejected) return null
        }
        return null
    }

    fun fetchSessionHistory(wsUrl: String, token: String?, sessionId: String): SessionHistoryUi? {
        if (sessionId.isBlank()) return null
        val endpoint = "/api/sessions/${enc(sessionId)}/history"
        val obj = getJson(wsUrl, token, endpoint, "") ?: return null
        val arr = obj.optJSONArray("items")
        val items = buildList {
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val item = arr.optJSONObject(i) ?: continue
                    val kind = item.optString("kind").takeIf { it.isNotBlank() } ?: continue
                    add(
                        PersistedEventUi(
                            itemKey = item.optString("item_key", "$kind-$i"),
                            kind = kind,
                            toolCallId = item.optString("tool_call_id").takeIf { it.isNotBlank() },
                            title = item.optString("title").takeIf { it.isNotBlank() },
                            toolKind = item.optString("tool_kind").takeIf { it.isNotBlank() },
                            status = item.optString("status").takeIf { it.isNotBlank() },
                            thought = item.optString("thought", ""),
                            body = item.optString("body", ""),
                            rawJson = item.optString("raw_json").takeIf { it.isNotBlank() },
                        ),
                    )
                }
            }
        }
        val activeObj = obj.optJSONObject("active_turn")
        val activeTurn = activeObj?.let {
            val sid = it.optString("session_id").ifBlank { sessionId }
            ActiveTurnUi(
                agentId = "",
                sessionId = sid,
                label = it.optString("label", "Working…"),
                startedAt = it.optLong("started_at", 0L),
            )
        }
        val planJson = obj.optString("plan_json").takeIf { it.isNotBlank() && it != "null" }
        return SessionHistoryUi(
            sessionId = obj.optString("session_id", sessionId),
            items = items,
            planJson = planJson,
            activeTurn = activeTurn,
        )
    }

    fun fetchActiveTurns(wsUrl: String, token: String?): List<ActiveTurnUi>? {
        val arr = getJsonArray(wsUrl, token, "/api/active-turns", "") ?: return null
        return buildList {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val sid = obj.optString("session_id").takeIf { it.isNotBlank() } ?: continue
                add(
                    ActiveTurnUi(
                        agentId = obj.optString("agent_id", ""),
                        sessionId = sid,
                        label = obj.optString("label", "Working…"),
                        startedAt = obj.optLong("started_at", 0L),
                    ),
                )
            }
        }
    }

    private fun getJson(wsUrl: String, token: String?, endpoint: String, queryString: String): JSONObject? {
        for (base in ServerUrlResolver.candidateHttpEndpoints(wsUrl, endpoint)) {
            val fullUrl = if (queryString.isNotBlank()) "$base?$queryString" else base
            var authRejected = false
            val parsed = runCatching {
                val conn = (URL(fullUrl).openConnection() as HttpURLConnection).apply {
                    requestMethod = "GET"
                    connectTimeout = 3500
                    readTimeout = 4500
                    instanceFollowRedirects = false
                    setRequestProperty("Accept", "application/json")
                    if (!token.isNullOrBlank()) {
                        setRequestProperty("Authorization", "Bearer $token")
                    }
                }
                try {
                    val code = conn.responseCode
                    if (code == 401 || code == 403) {
                        authRejected = true
                        return@runCatching null
                    }
                    if (code !in 200..299) return@runCatching null
                    val raw = conn.inputStream.use { readBounded(it, MAX_JSON_RESPONSE_BYTES) }
                        ?: return@runCatching null
                    JSONObject(String(raw, Charsets.UTF_8))
                } finally {
                    conn.disconnect()
                }
            }.getOrNull()
            if (parsed != null) return parsed
            if (authRejected) return null
        }
        return null
    }
}
