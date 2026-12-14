package cc.westness.redstart

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import uniffi.redstart_core.CoreWorktreeCleanupResult
import uniffi.redstart_core.CoreWorktreeInfo
import uniffi.redstart_core.CoreWorktreeListResult
import uniffi.redstart_core.RedstartException
import uniffi.redstart_core.coreCleanupWorktree
import uniffi.redstart_core.coreCreateWorktree
import uniffi.redstart_core.coreFetchAllWorktrees
import uniffi.redstart_core.coreFetchRepoWorktrees
import uniffi.redstart_core.coreParseWorktreeCleanupResult
import uniffi.redstart_core.coreParseWorktreeInfo
import uniffi.redstart_core.coreParseWorktreeListResult
import java.util.concurrent.atomic.AtomicInteger

private fun CoreWorktreeInfo.toUi(): WorktreeInfoUi = WorktreeInfoUi(
    path = path,
    mainRepoPath = mainRepoPath,
    branch = branch,
    headSha = headSha,
    isMain = isMain,
    isManaged = isManaged,
    isDirty = isDirty,
    isMerged = isMerged,
    baseRef = baseRef,
    ahead = ahead,
    behind = behind,
    locked = locked,
    prunable = prunable,
)

private fun CoreWorktreeListResult.toUi(): WorktreeListResultUi = WorktreeListResultUi(
    isRepo = isRepo,
    mainRepoPath = mainRepoPath,
    defaultBaseRef = defaultBaseRef,
    worktrees = worktrees.map(CoreWorktreeInfo::toUi),
)

private fun CoreWorktreeCleanupResult.toUi(): WorktreeCleanupResultUi = WorktreeCleanupResultUi(
    removedPath = removedPath,
    mainRepoPath = mainRepoPath,
    deletedBranch = deletedBranch,
    pruned = pruned,
    branchDeleteWarning = branchDeleteWarning,
)

/**
 * Thin UniFFI facade over `redstart-core`'s `/api/worktrees` and `/workspace/worktrees` clients.
 */
internal object WorktreeClient {
    fun parseWorktreeInfo(obj: JSONObject): WorktreeInfoUi? =
        coreParseWorktreeInfo(obj.toString())?.toUi()

    fun parseWorktreeListResult(obj: JSONObject): WorktreeListResultUi =
        coreParseWorktreeListResult(obj.toString())?.toUi()
            ?: WorktreeListResultUi(isRepo = false, mainRepoPath = null, defaultBaseRef = null, worktrees = emptyList())

    fun parseCleanupResult(obj: JSONObject): WorktreeCleanupResultUi =
        coreParseWorktreeCleanupResult(obj.toString())?.toUi()
            ?: WorktreeCleanupResultUi(removedPath = "", mainRepoPath = "", deletedBranch = null, pruned = true, branchDeleteWarning = null)

    fun fetchAllWorktrees(wsUrl: String, token: String?, cwd: String?): List<WorktreeInfoUi>? =
        coreFetchAllWorktrees(wsUrl, token, cwd)?.map(CoreWorktreeInfo::toUi)

    fun fetchRepoWorktrees(wsUrl: String, token: String?, cwd: String): WorktreeListResultUi? =
        coreFetchRepoWorktrees(wsUrl, token, cwd)?.toUi()

    fun createWorktree(
        wsUrl: String,
        token: String?,
        repoCwd: String,
        branch: String?,
        baseRef: String?,
    ): Result<WorktreeInfoUi> = runCatching {
        coreCreateWorktree(wsUrl, token, repoCwd, branch, baseRef).toUi()
    }.recoverCatching { err ->
        if (err is RedstartException) throw IllegalStateException(formatRedstartError(err), err)
        throw err
    }

    fun cleanupWorktree(
        wsUrl: String,
        token: String?,
        path: String,
        mainRepoPath: String? = null,
        deleteBranch: Boolean,
        force: Boolean,
        archiveSessionId: String?,
    ): Result<WorktreeCleanupResultUi> = runCatching {
        coreCleanupWorktree(wsUrl, token, path, mainRepoPath, deleteBranch, force, archiveSessionId).toUi()
    }.recoverCatching { err ->
        if (err is RedstartException) throw IllegalStateException(formatRedstartError(err), err)
        throw err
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
