package cc.westness.redstart

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import java.util.concurrent.atomic.AtomicInteger

internal object WorktreeClient {
    private const val MAX_RESPONSE_BYTES = 512 * 1024
    private const val WRITE_TIMEOUT_MS = 18_000

    fun parseWorktreeInfo(obj: JSONObject): WorktreeInfoUi? {
        val path = obj.optString("path", "").trim()
        if (path.isEmpty()) return null
        return WorktreeInfoUi(
            path = path,
            mainRepoPath = obj.optString("main_repo_path", "").trim(),
            branch = obj.optString("branch", "").trim().ifEmpty { null },
            headSha = obj.optString("head_sha", "").trim(),
            isMain = obj.optBoolean("is_main", false),
            isManaged = obj.optBoolean("is_managed", false),
            isDirty = obj.optBoolean("is_dirty", false),
            isMerged = obj.optBoolean("is_merged", false),
            baseRef = obj.optString("base_ref", "").trim().ifEmpty { null },
            ahead = obj.optInt("ahead", 0),
            behind = obj.optInt("behind", 0),
            locked = obj.optBoolean("locked", false),
            prunable = obj.optBoolean("prunable", false),
        )
    }

    fun parseWorktreeList(arr: JSONArray?): List<WorktreeInfoUi> {
        if (arr == null) return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                arr.optJSONObject(i)?.let(::parseWorktreeInfo)?.let(::add)
            }
        }
    }

    fun parseWorktreeListResult(obj: JSONObject): WorktreeListResultUi = WorktreeListResultUi(
        isRepo = obj.optBoolean("is_repo", false),
        mainRepoPath = obj.optString("main_repo_path", "").trim().ifEmpty { null },
        defaultBaseRef = obj.optString("default_base_ref", "").trim().ifEmpty { null },
        worktrees = parseWorktreeList(obj.optJSONArray("worktrees")),
    )

    fun parseCleanupResult(obj: JSONObject): WorktreeCleanupResultUi = WorktreeCleanupResultUi(
        removedPath = obj.optString("removed_path", "").trim(),
        mainRepoPath = obj.optString("main_repo_path", "").trim(),
        deletedBranch = obj.optString("deleted_branch", "").trim().ifEmpty { null },
        pruned = obj.optBoolean("pruned", true),
        branchDeleteWarning = obj.optString("branch_delete_warning", "").trim().ifEmpty { null },
    )

    fun fetchAllWorktrees(wsUrl: String, token: String?, cwd: String?): List<WorktreeInfoUi>? {
        val q = cwd?.trim()?.takeIf { it.isNotEmpty() }?.let {
            "cwd=${URLEncoder.encode(it, "UTF-8")}"
        }.orEmpty()
        val obj = WorkspaceClient.getJson(wsUrl, token, "/api/worktrees", q, readTimeoutMs = 6000)
            ?: return null
        return parseWorktreeList(obj.optJSONArray("worktrees")).filterNot { it.isMain }
    }

    fun fetchRepoWorktrees(wsUrl: String, token: String?, cwd: String): WorktreeListResultUi? {
        val q = "cwd=${URLEncoder.encode(cwd.trim(), "UTF-8")}"
        val obj = WorkspaceClient.getJson(wsUrl, token, "/workspace/worktrees", q, readTimeoutMs = 6000)
            ?: return null
        return parseWorktreeListResult(obj)
    }

    fun createWorktree(
        wsUrl: String,
        token: String?,
        repoCwd: String,
        branch: String?,
        baseRef: String?,
    ): Result<WorktreeInfoUi> {
        val payload = JSONObject().apply {
            put("cwd", repoCwd.trim())
            branch?.trim()?.takeIf { it.isNotEmpty() }?.let { put("branch", it) }
            baseRef?.trim()?.takeIf { it.isNotEmpty() }?.let { put("base_ref", it) }
        }
        return postJson(wsUrl, token, "/workspace/worktrees", payload).mapCatching { obj ->
            val wt = obj.optJSONObject("worktree")?.let(::parseWorktreeInfo)
            wt ?: error("Server returned an empty worktree response")
        }
    }

    fun cleanupWorktree(
        wsUrl: String,
        token: String?,
        path: String,
        mainRepoPath: String? = null,
        deleteBranch: Boolean,
        force: Boolean,
        archiveSessionId: String?,
    ): Result<WorktreeCleanupResultUi> {
        val payload = JSONObject().apply {
            put("path", path.trim())
            mainRepoPath?.trim()?.takeIf { it.isNotEmpty() }?.let { put("main_repo_path", it) }
            put("delete_branch", deleteBranch)
            put("force", force)
            archiveSessionId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("archive_session_id", it) }
        }
        return postJson(wsUrl, token, "/workspace/worktrees/cleanup", payload).map(::parseCleanupResult)
    }

    private fun readBounded(stream: java.io.InputStream): ByteArray {
        val buf = java.io.ByteArrayOutputStream()
        val chunk = ByteArray(4096)
        var total = 0
        while (total < MAX_RESPONSE_BYTES) {
            val n = stream.read(chunk)
            if (n <= 0) break
            val take = minOf(n, MAX_RESPONSE_BYTES - total)
            buf.write(chunk, 0, take)
            total += take
        }
        return buf.toByteArray()
    }

    private fun postJson(
        wsUrl: String,
        token: String?,
        endpoint: String,
        payload: JSONObject,
    ): Result<JSONObject> {
        var lastErr = "Unable to reach host"
        val bodyBytes = payload.toString().toByteArray(Charsets.UTF_8)
        for (url in ServerUrlResolver.candidateHttpEndpoints(wsUrl, endpoint)) {
            val attempt = runCatching {
                val conn = (URL(url).openConnection() as HttpURLConnection).apply {
                    requestMethod = "POST"
                    connectTimeout = 4000
                    readTimeout = WRITE_TIMEOUT_MS
                    instanceFollowRedirects = false
                    doOutput = true
                    setRequestProperty("Accept", "application/json")
                    setRequestProperty("Content-Type", "application/json")
                    if (!token.isNullOrBlank()) setRequestProperty("Authorization", "Bearer $token")
                }
                try {
                    conn.outputStream.use { it.write(bodyBytes) }
                    val code = conn.responseCode
                    val stream = if (code in 200..299) conn.inputStream else conn.errorStream
                    val text = stream?.use { String(readBounded(it), Charsets.UTF_8) }.orEmpty()
                    if (code in 200..299) {
                        return Result.success(JSONObject(text.ifBlank { "{}" }))
                    }
                    val serverMsg = runCatching { JSONObject(text).optString("error", "") }.getOrNull()
                        ?.takeIf { it.isNotBlank() }
                    lastErr = serverMsg ?: "Request failed (HTTP $code)"
                    if (code == 400 || code == 401 || code == 403 || code == 409) {
                        return Result.failure(IllegalStateException(lastErr))
                    }
                    null
                } finally {
                    conn.disconnect()
                }
            }
            attempt.exceptionOrNull()?.message?.takeIf { it.isNotBlank() }?.let { lastErr = it }
        }
        return Result.failure(IllegalStateException(lastErr))
    }
}

internal data class WorktreeApi(
    val fetchAll: (wsUrl: String, token: String?, cwd: String?) -> List<WorktreeInfoUi>? = WorktreeClient::fetchAllWorktrees,
    val fetchRepo: (wsUrl: String, token: String?, cwd: String) -> WorktreeListResultUi? = WorktreeClient::fetchRepoWorktrees,
    val create: (
        wsUrl: String,
        token: String?,
        repoCwd: String,
        branch: String?,
        baseRef: String?,
    ) -> Result<WorktreeInfoUi> = WorktreeClient::createWorktree,
    val cleanup: (
        wsUrl: String,
        token: String?,
        path: String,
        mainRepoPath: String?,
        deleteBranch: Boolean,
        force: Boolean,
        archiveSessionId: String?,
    ) -> Result<WorktreeCleanupResultUi> = WorktreeClient::cleanupWorktree,
)

internal class WorktreeCoordinator(
    private val scope: CoroutineScope,
    private val stateFlow: MutableStateFlow<RedstartUiState>,
    private val onStartNewSessionInCwd: suspend (String) -> Result<String>,
    private val onRefreshWorkspace: () -> Unit,
    private val currentEpoch: () -> Long = { 0L },
    private val api: WorktreeApi = WorktreeApi(),
) {
    private val refreshSeq = AtomicInteger(0)
    @Volatile
    private var refreshJob: Job? = null

    private fun isSameTarget(cur: RedstartUiState, hostId: String, wsUrl: String, epoch: Long): Boolean =
        epoch == currentEpoch() && cur.activeHostId == hostId && cur.url.trim() == wsUrl

    fun cancelAndReset() {
        refreshSeq.incrementAndGet()
        refreshJob?.cancel()
        refreshJob = null
        stateFlow.update { if (it.worktrees.isEmpty()) it else it.copy(worktrees = emptyList()) }
    }

    fun refreshAll(cwdOverride: String? = null, expectedEpoch: Long? = null) {
        val myEpoch = expectedEpoch ?: currentEpoch()
        if (myEpoch != currentEpoch()) return
        val snap = stateFlow.value
        val wsUrl = snap.url.trim()
        if (wsUrl.isEmpty()) return
        val seq = refreshSeq.incrementAndGet()
        val hostId = snap.activeHostId
        val targetCwd = cwdOverride ?: snap.cwd
        refreshJob?.cancel()
        refreshJob = scope.launch {
            val fetched = withContext(Dispatchers.IO) {
                api.fetchAll(wsUrl, snap.token, targetCwd)
            } ?: return@launch
            stateFlow.update { cur ->
                if (seq != refreshSeq.get() || !isSameTarget(cur, hostId, wsUrl, myEpoch)) cur
                else cur.copy(worktrees = fetched)
            }
        }
    }

    suspend fun probeRepo(cwd: String): WorktreeListResultUi? {
        val snap = stateFlow.value
        val wsUrl = snap.url.trim()
        if (wsUrl.isEmpty() || cwd.isBlank()) return null
        return withContext(Dispatchers.IO) {
            api.fetchRepo(wsUrl, snap.token, cwd)
        }
    }

    suspend fun createAndStartSession(
        repoCwd: String,
        branch: String?,
        baseRef: String?,
        onStartInWorktreePath: (suspend (String) -> Result<Unit>)? = null,
    ): Result<WorktreeInfoUi> = scope.async {
        val myEpoch = currentEpoch()
        val snap = stateFlow.value
        val wsUrl = snap.url.trim()
        val hostId = snap.activeHostId
        if (wsUrl.isEmpty() || !snap.isConnected) {
            return@async Result.failure(IllegalStateException("Not connected to a host"))
        }
        val res = withContext(Dispatchers.IO) {
            api.create(wsUrl, snap.token, repoCwd, branch, baseRef)
        }
        val wt = res.getOrElse { return@async Result.failure(it) }
        if (!isSameTarget(stateFlow.value, hostId, wsUrl, myEpoch)) {
            withContext(Dispatchers.IO) {
                api.cleanup(wsUrl, snap.token, wt.path, wt.mainRepoPath, true, false, null)
            }
            return@async Result.failure(IllegalStateException("Host changed while creating worktree"))
        }
        stateFlow.update { cur ->
            if (!isSameTarget(cur, hostId, wsUrl, myEpoch)) {
                cur
            } else {
                val filtered = cur.worktrees.filterNot {
                    WorktreeLogic.normalizePath(it.path) == WorktreeLogic.normalizePath(wt.path)
                }
                cur.copy(worktrees = listOf(wt) + filtered)
            }
        }
        val sessRes = (onStartInWorktreePath ?: onStartNewSessionInCwd)(wt.path)
        if (sessRes.isFailure) {
            val rolledBack = withContext(Dispatchers.IO) {
                api.cleanup(wsUrl, snap.token, wt.path, wt.mainRepoPath, true, false, null)
            }.isSuccess
            if (rolledBack) {
                val wtNorm = WorktreeLogic.normalizePath(wt.path)
                stateFlow.update { cur ->
                    if (!isSameTarget(cur, hostId, wsUrl, myEpoch)) cur
                    else cur.copy(worktrees = cur.worktrees.filterNot { WorktreeLogic.normalizePath(it.path) == wtNorm })
                }
            } else if (isSameTarget(stateFlow.value, hostId, wsUrl, myEpoch)) {
                refreshAll(wt.path, expectedEpoch = myEpoch)
            }
            return@async Result.failure(
                sessRes.exceptionOrNull() ?: IllegalStateException("Failed to start session in worktree"),
            )
        }
        if (isSameTarget(stateFlow.value, hostId, wsUrl, myEpoch)) {
            refreshAll(wt.path, expectedEpoch = myEpoch)
        }
        Result.success(wt)
    }.await()

    suspend fun cleanup(
        wt: WorktreeInfoUi,
        deleteBranch: Boolean,
        force: Boolean,
        archiveSessionId: String?,
    ): Result<WorktreeCleanupResultUi> = scope.async {
        val myEpoch = currentEpoch()
        val snap = stateFlow.value
        val wsUrl = snap.url.trim()
        val hostId = snap.activeHostId
        if (wsUrl.isEmpty()) return@async Result.failure(IllegalStateException("Not connected to a host"))
        val res = withContext(Dispatchers.IO) {
            api.cleanup(wsUrl, snap.token, wt.path, wt.mainRepoPath, deleteBranch, force, archiveSessionId)
        }
        res.onSuccess { cleaned ->
            val removedNorm = WorktreeLogic.normalizePath(cleaned.removedPath.ifBlank { wt.path })
            var applied = false
            var switchedBack = false
            val baseBanner = "Removed worktree ${wt.branch ?: wt.headSha}"
            val banner = cleaned.branchDeleteWarning?.takeIf { it.isNotBlank() }
                ?.let { "$baseBanner ($it)" } ?: baseBanner
            stateFlow.update { cur ->
                if (!isSameTarget(cur, hostId, wsUrl, myEpoch)) {
                    applied = false
                    cur
                } else {
                    applied = true
                    val nextWts = cur.worktrees.filterNot { WorktreeLogic.normalizePath(it.path) == removedNorm }
                    val nextArchived = if (!archiveSessionId.isNullOrBlank()) {
                        cur.archivedSessionIds + archiveSessionId
                    } else {
                        cur.archivedSessionIds
                    }
                    val curCwdNorm = WorktreeLogic.normalizePath(cur.cwd)
                    val shouldSwitch = cleaned.mainRepoPath.isNotBlank() &&
                        (curCwdNorm == removedNorm || curCwdNorm.startsWith("$removedNorm/"))
                    if (shouldSwitch) switchedBack = true
                    cur.withBanner(banner).copy(
                        worktrees = nextWts,
                        archivedSessionIds = nextArchived,
                        cwd = if (shouldSwitch) cleaned.mainRepoPath else cur.cwd,
                    )
                }
            }
            if (applied && isSameTarget(stateFlow.value, hostId, wsUrl, myEpoch)) {
                if (switchedBack) onRefreshWorkspace()
                refreshAll(cleaned.mainRepoPath.ifBlank { stateFlow.value.cwd }, expectedEpoch = myEpoch)
            }
        }
        res
    }.await()
}
