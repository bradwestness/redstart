package cc.westness.redstart

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder

data class MatrixCommandPresetUi(
    val label: String,
    val command: String,
)

data class MatrixTargetHostUi(
    val hostId: String,
    val hostName: String,
    val hostWebUrl: String,
    val isSelf: Boolean,
    val online: Boolean,
    val os: String,
    val arch: String,
    val hasRepo: Boolean,
    val repoPath: String?,
    val agents: List<String>,
)

data class MatrixTargetsSnapshotUi(
    val selfHostId: String,
    val repoName: String?,
    val branch: String?,
    val isDirty: Boolean,
    val hosts: List<MatrixTargetHostUi>,
    val presets: List<MatrixCommandPresetUi>,
)

data class TeleportResultUi(
    val hostId: String,
    val hostName: String,
    val hostWebUrl: String,
    val isSelf: Boolean,
    val agentId: String?,
    val sessionId: String?,
    val draftId: String?,
    val handoffPrompt: String?,
    val worktreePath: String,
    val branch: String,
    val headSha: String,
    val wipApplied: Boolean,
    val importedCheckpoints: Int,
    val bundleBytes: Int,
    val filesChangedSummary: String?,
)

data class PulledMatrixArtifactUi(
    val relPath: String,
    val localPath: String?,
    val bytes: Int,
    val sha256: String?,
    val verified: Boolean,
    val error: String?,
)

data class MatrixLegResultUi(
    val legId: String,
    val label: String,
    val hostId: String,
    val hostName: String,
    val hostWebUrl: String,
    val isSelf: Boolean,
    val os: String,
    val arch: String,
    val mode: String,
    val command: String?,
    val prompt: String?,
    val status: String,
    val exitCode: Int?,
    val timedOut: Boolean,
    val durationMs: Long,
    val stdoutTail: String,
    val stderrTail: String,
    val error: String?,
    val worktreePath: String?,
    val worktreeCleaned: Boolean,
    val branch: String?,
    val bundleBytes: Int,
    val artifacts: List<PulledMatrixArtifactUi>,
    val sessionId: String?,
    val agentId: String?,
)

data class MatrixRunSnapshotUi(
    val matrixId: String,
    val repoName: String,
    val branch: String,
    val headSha: String,
    val cwd: String,
    val status: String,
    val createdAt: Long,
    val finishedAt: Long?,
    val legs: List<MatrixLegResultUi>,
)

data class TeleportRequestTarget(
    val cwd: String,
    val sessionId: String? = null,
    val sourceAgentId: String? = null,
)

object WorktreeTeleportLogic {
    fun formatOsArch(os: String, arch: String): String {
        val osLabel = when (os.trim().lowercase()) {
            "macos", "darwin" -> "macOS"
            "linux" -> "Linux"
            "windows" -> "Windows"
            else -> os.ifBlank { "Unknown" }
        }
        val archLabel = when (arch.trim().lowercase()) {
            "aarch64", "arm64" -> "arm64"
            "x86_64", "amd64" -> "x86_64"
            else -> arch.trim()
        }
        return if (archLabel.isNotBlank() && !archLabel.equals("unknown", ignoreCase = true)) {
            "$osLabel · $archLabel"
        } else {
            osLabel
        }
    }

    fun parseArtifactPaths(raw: String): List<String> = raw
        .split(",", "\n")
        .map { it.trim() }
        .filter { it.isNotEmpty() }
        .take(8)

    fun formatDuration(ms: Long): String {
        if (ms < 1000L) return "${ms.coerceAtLeast(0L)}ms"
        val secs = ms / 1000.0
        return if (secs < 60.0) {
            String.format(java.util.Locale.US, "%.1fs", secs)
        } else {
            val mins = (ms / 60_000L)
            val rem = ((ms % 60_000L) / 1000L)
            "${mins}m ${rem}s"
        }
    }

    fun filterUnsavedLanHosts(
        lanHosts: List<DiscoveredLanHost>,
        savedHosts: List<SavedHostProfile>,
    ): List<DiscoveredLanHost> {
        if (lanHosts.isEmpty() || savedHosts.isEmpty()) return lanHosts
        val savedBases = savedHosts.map { ServerUrlResolver.canonicalHostBaseUrl(it.baseUrl).lowercase() }.toSet()
        val savedNames = savedHosts.mapNotNull { it.name.trim().lowercase().takeIf { n -> n.isNotEmpty() } }.toSet()
        val savedHostsOnly = savedHosts.mapNotNull { extractHostOnly(it.baseUrl) }.toSet()
        val savedServerIds = savedHosts.mapNotNull { it.serverHostId?.trim()?.lowercase()?.takeIf { s -> s.isNotEmpty() } }.toSet()
        return lanHosts.filterNot { lan ->
            val lanBase = ServerUrlResolver.canonicalHostBaseUrl(lan.url).lowercase()
            val lanHost = extractHostOnly(lan.url).orEmpty()
            val lanName = lan.name.trim().lowercase()
            val lanServerId = lan.serverHostId?.trim()?.lowercase().orEmpty()
            lanBase in savedBases ||
                (lanServerId.isNotEmpty() && lanServerId in savedServerIds) ||
                (lanHost.isNotEmpty() && lanHost in savedHostsOnly) ||
                (lanName.isNotEmpty() && lanName in savedNames)
        }
    }
    private fun extractHostOnly(rawUrl: String): String? = runCatching {
        val normalized = if ("://" in rawUrl) rawUrl else "https://$rawUrl"
        java.net.URI(normalized).host?.trim()?.lowercase()?.takeIf { it.isNotEmpty() }
    }.getOrNull()

    fun parseMatrixTargets(obj: JSONObject): MatrixTargetsSnapshotUi {
        val hosts = parseTargetHosts(obj.optJSONArray("hosts"))
        val presets = parsePresets(obj.optJSONArray("presets"))
        return MatrixTargetsSnapshotUi(
            selfHostId = obj.optString("self_host_id", ""),
            repoName = obj.optString("repo_name", "").takeIf { it.isNotBlank() && it != "null" },
            branch = obj.optString("branch", "").takeIf { it.isNotBlank() && it != "null" },
            isDirty = obj.optBoolean("is_dirty", false),
            hosts = hosts,
            presets = presets,
        )
    }

    fun parseTeleportResult(obj: JSONObject): TeleportResultUi = TeleportResultUi(
        hostId = obj.optString("host_id", ""),
        hostName = obj.optString("host_name", ""),
        hostWebUrl = obj.optString("host_web_url", ""),
        isSelf = obj.optBoolean("is_self", false),
        agentId = obj.optString("agent_id", "").takeIf { it.isNotBlank() && it != "null" },
        sessionId = obj.optString("session_id", "").takeIf { it.isNotBlank() && it != "null" },
        draftId = obj.optString("draft_id", "").takeIf { it.isNotBlank() && it != "null" },
        handoffPrompt = obj.optString("handoff_prompt", "").takeIf { it.isNotBlank() && it != "null" },
        worktreePath = obj.optString("worktree_path", ""),
        branch = obj.optString("branch", ""),
        headSha = obj.optString("head_sha", ""),
        wipApplied = obj.optBoolean("wip_applied", false),
        importedCheckpoints = obj.optInt("imported_checkpoints", 0),
        bundleBytes = obj.optInt("bundle_bytes", 0),
        filesChangedSummary = obj.optString("files_changed_summary", "").takeIf { it.isNotBlank() && it != "null" },
    )

    fun parseMatrixRun(obj: JSONObject): MatrixRunSnapshotUi {
        val legsArr = obj.optJSONArray("legs") ?: JSONArray()
        val legs = buildList {
            for (i in 0 until legsArr.length()) {
                legsArr.optJSONObject(i)?.let { add(parseMatrixLeg(it)) }
            }
        }
        return MatrixRunSnapshotUi(
            matrixId = obj.optString("matrix_id", ""),
            repoName = obj.optString("repo_name", ""),
            branch = obj.optString("branch", ""),
            headSha = obj.optString("head_sha", ""),
            cwd = obj.optString("cwd", ""),
            status = obj.optString("status", "running"),
            createdAt = obj.optLong("created_at", 0L),
            finishedAt = if (obj.has("finished_at") && !obj.isNull("finished_at")) obj.optLong("finished_at") else null,
            legs = legs,
        )
    }

    private fun parseTargetHosts(arr: JSONArray?): List<MatrixTargetHostUi> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val o = arr.optJSONObject(i) ?: continue
                val agentsArr = o.optJSONArray("agents") ?: JSONArray()
                val agents = buildList {
                    for (j in 0 until agentsArr.length()) {
                        agentsArr.optString(j, "").takeIf { it.isNotBlank() }?.let(::add)
                    }
                }
                add(
                    MatrixTargetHostUi(
                        hostId = o.optString("host_id", ""),
                        hostName = o.optString("host_name", ""),
                        hostWebUrl = o.optString("host_web_url", ""),
                        isSelf = o.optBoolean("is_self", false),
                        online = o.optBoolean("online", false),
                        os = o.optString("os", "unknown"),
                        arch = o.optString("arch", "unknown"),
                        hasRepo = o.optBoolean("has_repo", false),
                        repoPath = o.optString("repo_path", "").takeIf { it.isNotBlank() && it != "null" },
                        agents = agents,
                    ),
                )
            }
        }
    }

    private fun parsePresets(arr: JSONArray?): List<MatrixCommandPresetUi> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val o = arr.optJSONObject(i) ?: continue
                val label = o.optString("label", "")
                val command = o.optString("command", "")
                if (label.isNotBlank() && command.isNotBlank()) add(MatrixCommandPresetUi(label, command))
            }
        }
    }

    private fun JSONObject.optNonNullString(key: String): String? =
        optString(key, "").takeIf { it.isNotBlank() && it != "null" }

    private fun parseMatrixArtifacts(arr: JSONArray?): List<PulledMatrixArtifactUi> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val a = arr.optJSONObject(i) ?: continue
                add(
                    PulledMatrixArtifactUi(
                        relPath = a.optString("rel_path", ""),
                        localPath = a.optNonNullString("local_path"),
                        bytes = a.optInt("bytes", 0),
                        sha256 = a.optNonNullString("sha256"),
                        verified = a.optBoolean("verified", false),
                        error = a.optNonNullString("error"),
                    ),
                )
            }
        }
    }

    private fun parseMatrixLeg(o: JSONObject): MatrixLegResultUi = MatrixLegResultUi(
        legId = o.optString("leg_id", ""),
        label = o.optString("label", ""),
        hostId = o.optString("host_id", ""),
        hostName = o.optString("host_name", ""),
        hostWebUrl = o.optString("host_web_url", ""),
        isSelf = o.optBoolean("is_self", false),
        os = o.optString("os", "unknown"),
        arch = o.optString("arch", "unknown"),
        mode = o.optString("mode", "command"),
        command = o.optNonNullString("command"),
        prompt = o.optNonNullString("prompt"),
        status = o.optString("status", "queued"),
        exitCode = if (o.has("exit_code") && !o.isNull("exit_code")) o.optInt("exit_code") else null,
        timedOut = o.optBoolean("timed_out", false),
        durationMs = o.optLong("duration_ms", 0L),
        stdoutTail = o.optString("stdout_tail", ""),
        stderrTail = o.optString("stderr_tail", ""),
        error = o.optNonNullString("error"),
        worktreePath = o.optNonNullString("worktree_path"),
        worktreeCleaned = o.optBoolean("worktree_cleaned", false),
        branch = o.optNonNullString("branch"),
        bundleBytes = o.optInt("bundle_bytes", 0),
        artifacts = parseMatrixArtifacts(o.optJSONArray("artifacts")),
        sessionId = o.optNonNullString("session_id"),
        agentId = o.optNonNullString("agent_id"),
    )
}

object WorktreeTeleportApi {
    private const val CONNECT_TIMEOUT_MS = 5_000
    private const val READ_TIMEOUT_MS = 120_000
    private const val MAX_RESPONSE_BYTES = 1024 * 1024

    suspend fun fetchMatrixTargets(wsUrl: String, token: String?, cwd: String?): Result<MatrixTargetsSnapshotUi> =
        withContext(Dispatchers.IO) {
            val query = cwd?.trim()?.takeIf { it.isNotEmpty() }
                ?.let { "?cwd=${URLEncoder.encode(it, "UTF-8")}" } ?: ""
            requestJson(wsUrl, token, "GET", "/api/fleet/matrix/targets$query", null)
                .map { WorktreeTeleportLogic.parseMatrixTargets(it) }
        }

    @Suppress("LongParameterList")
    suspend fun teleportWorktree(
        wsUrl: String,
        token: String?,
        targetHostId: String,
        cwd: String,
        sessionId: String?,
        sourceAgentId: String?,
        targetAgentId: String?,
        includeWip: Boolean,
        includeCheckpoints: Boolean,
    ): Result<TeleportResultUi> = withContext(Dispatchers.IO) {
        val body = JSONObject().apply {
            put("target_host_id", targetHostId)
            put("cwd", cwd)
            sessionId?.takeIf { it.isNotBlank() }?.let { put("session_id", it) }
            sourceAgentId?.takeIf { it.isNotBlank() }?.let { put("source_agent_id", it) }
            targetAgentId?.takeIf { it.isNotBlank() }?.let { put("target_agent_id", it) }
            put("include_wip", includeWip)
            put("include_checkpoints", includeCheckpoints)
            put("handoff_session", true)
        }
        requestJson(wsUrl, token, "POST", "/api/fleet/teleport", body)
            .map { WorktreeTeleportLogic.parseTeleportResult(it) }
    }

    @Suppress("LongParameterList")
    suspend fun startMatrixRun(
        wsUrl: String,
        token: String?,
        cwd: String,
        hostIds: List<String>,
        command: String,
        artifactPaths: List<String>,
        includeWip: Boolean,
        keepWorktree: Boolean,
    ): Result<MatrixRunSnapshotUi> = withContext(Dispatchers.IO) {
        val legsArr = JSONArray()
        hostIds.forEach { hid ->
            legsArr.put(
                JSONObject().apply {
                    put("host", hid)
                    put("command", command)
                    put("artifact_paths", JSONArray(artifactPaths))
                },
            )
        }
        val body = JSONObject().apply {
            put("cwd", cwd)
            put("legs", legsArr)
            put("include_wip", includeWip)
            put("keep_worktree", keepWorktree)
        }
        requestJson(wsUrl, token, "POST", "/api/fleet/matrix", body)
            .map { WorktreeTeleportLogic.parseMatrixRun(it) }
    }

    suspend fun fetchMatrixRun(wsUrl: String, token: String?, matrixId: String): Result<MatrixRunSnapshotUi> =
        withContext(Dispatchers.IO) {
            val encoded = ServerUrlResolver.encodePathSegment(matrixId)
            requestJson(wsUrl, token, "GET", "/api/fleet/matrix/$encoded", null)
                .map { WorktreeTeleportLogic.parseMatrixRun(it) }
        }

    @Suppress("TooGenericExceptionCaught", "ReturnCount")
    private fun requestJson(
        wsUrl: String,
        token: String?,
        method: String,
        path: String,
        body: JSONObject?,
    ): Result<JSONObject> {
        val endpoints = ServerUrlResolver.candidateHttpEndpoints(wsUrl, path)
        if (endpoints.isEmpty()) return Result.failure(IllegalArgumentException("Invalid host URL"))
        var lastError: Throwable = IllegalStateException("No reachable endpoint")
        for (endpoint in endpoints) {
            val attempt = executeSingleJsonRequest(endpoint, token, method, body)
            if (attempt.isSuccess) return attempt
            val err = attempt.exceptionOrNull() ?: continue
            lastError = err
            if (err !is Http404Retryable && method != "GET") return Result.failure(err)
        }
        return Result.failure(lastError)
    }

    private class Http404Retryable(message: String) : IllegalStateException(message)

    @Suppress("TooGenericExceptionCaught")
    private fun executeSingleJsonRequest(
        endpoint: String,
        token: String?,
        method: String,
        body: JSONObject?,
    ): Result<JSONObject> {
        val conn = (URL(endpoint).openConnection() as? HttpURLConnection)
            ?: return Result.failure(IllegalArgumentException("Unsupported URL: $endpoint"))
        return try {
            conn.requestMethod = method
            conn.instanceFollowRedirects = false
            conn.connectTimeout = CONNECT_TIMEOUT_MS
            conn.readTimeout = READ_TIMEOUT_MS
            conn.setRequestProperty("Accept", "application/json")
            token?.trim()?.takeIf { it.isNotEmpty() }?.let {
                conn.setRequestProperty("Authorization", "Bearer $it")
            }
            if (body != null) {
                conn.doOutput = true
                conn.setRequestProperty("Content-Type", "application/json")
                conn.outputStream.use { it.write(body.toString().toByteArray(Charsets.UTF_8)) }
            }
            val code = conn.responseCode
            val stream = if (code in 200..299) conn.inputStream else conn.errorStream
            val text = stream?.use(::readBoundedUtf8).orEmpty()
            if (code in 200..299) {
                Result.success(JSONObject(text))
            } else {
                val errMsg = runCatching { JSONObject(text).optString("error", "") }.getOrDefault("")
                val msg = errMsg.ifBlank { "HTTP $code" }
                Result.failure(if (code == 404) Http404Retryable(msg) else IllegalStateException(msg))
            }
        } catch (err: Exception) {
            Result.failure(err)
        } finally {
            conn.disconnect()
        }
    }
    private fun readBoundedUtf8(stream: InputStream): String {
        val out = ByteArrayOutputStream()
        val buf = ByteArray(8192)
        var total = 0
        while (total < MAX_RESPONSE_BYTES) {
            val n = stream.read(buf, 0, minOf(buf.size, MAX_RESPONSE_BYTES - total))
            if (n <= 0) break
            out.write(buf, 0, n)
            total += n
        }
        return out.toString(Charsets.UTF_8.name())
    }
}
