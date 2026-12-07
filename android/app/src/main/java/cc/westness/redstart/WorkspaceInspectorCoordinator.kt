package cc.westness.redstart

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.redstart_core.PromptResourceAttachment
import java.util.Collections
import java.util.concurrent.ConcurrentHashMap

internal data class SaveScheduleRequest(
    val id: String?,
    val name: String,
    val prompt: String,
    val cronExpr: String,
    val agentId: String?,
    val cwd: String,
    val reuseSession: Boolean,
    val enabled: Boolean,
)

/**
 * Coordinates workspace/git inspector queries, file/diff previews, and server schedule CRUD
 * on behalf of [RedstartViewModel], owning background jobs and guarding every async callback
 * against host switches via `(connectionEpoch, activeHostId)`.
 */
internal class WorkspaceInspectorCoordinator(
    private val scope: CoroutineScope,
    private val state: MutableStateFlow<RedstartUiState>,
    private val currentEpoch: () -> Long,
    private val onHostMetaSynced: (hostId: String, pinned: Set<String>, archived: Set<String>, expectedEpoch: Long) -> Unit,
) {
    private val jobsLock = Any()
    private var cancelGen = 0L
    private var refreshJob: Job? = null
    private var fileSearchJob: Job? = null
    private var previewJob: Job? = null
    private var schedulesJob: Job? = null
    private val scheduleMutationJobs = Collections.newSetFromMap(ConcurrentHashMap<Job, Boolean>())

    fun cancelAll() {
        val toCancel = synchronized(jobsLock) {
            cancelGen++
            buildList {
                refreshJob?.let(::add); refreshJob = null
                fileSearchJob?.let(::add); fileSearchJob = null
                previewJob?.let(::add); previewJob = null
                schedulesJob?.let(::add); schedulesJob = null
                addAll(scheduleMutationJobs)
                scheduleMutationJobs.clear()
            }
        }
        toCancel.forEach { it.cancel() }
    }

    private fun currentCancelGen(): Long = synchronized(jobsLock) { cancelGen }

    private fun launchSingleJob(
        expectedGen: Long,
        expectedEpoch: Long,
        swapSlot: (Job?) -> Job?,
        block: suspend CoroutineScope.() -> Unit,
    ): Boolean {
        val job = scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY, block = block)
        val prev = synchronized(jobsLock) {
            if (cancelGen != expectedGen || expectedEpoch != currentEpoch()) {
                job.cancel()
                return false
            }
            swapSlot(job)
        }
        prev?.cancel()
        job.start()
        return true
    }

    private fun launchScheduleMutation(expectedGen: Long, expectedEpoch: Long, block: suspend () -> Unit) {
        val job = scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) { block() }
        val registered = synchronized(jobsLock) {
            if (cancelGen != expectedGen || expectedEpoch != currentEpoch()) {
                job.cancel()
                false
            } else {
                scheduleMutationJobs.add(job)
                true
            }
        }
        if (!registered) return
        job.invokeOnCompletion { synchronized(jobsLock) { scheduleMutationJobs.remove(job) } }
        job.start()
    }

    private fun isStateCurrent(cur: RedstartUiState, reqEpoch: Long, reqHostId: String, reqUrl: String): Boolean =
        reqEpoch == currentEpoch() &&
            cur.activeHostId == reqHostId &&
            ServerUrlResolver.isSameHostTarget(cur.url, reqUrl)

    private fun isStillCurrent(reqEpoch: Long, reqHostId: String, reqUrl: String): Boolean =
        isStateCurrent(state.value, reqEpoch, reqHostId, reqUrl)

    private fun setLoadingIfCurrent(gen: Long, myEpoch: Long, reqHostId: String, reqUrl: String): Boolean {
        var applied = false
        state.update { cur ->
            if (!isStateCurrent(cur, myEpoch, reqHostId, reqUrl) || currentCancelGen() != gen) {
                applied = false
                cur
            } else {
                applied = true
                cur.copy(workspaceLoading = true)
            }
        }
        return applied
    }

    private fun applyRefreshedWorkspace(
        cur: RedstartUiState,
        git: GitStatusUi?,
        history: GitHistoryUi?,
        files: List<String>?,
        host: HostStatsUi?,
        remoteMeta: Pair<Set<String>, Set<String>>?,
    ): RedstartUiState = cur.copy(
        pinnedSessionIds = remoteMeta?.first ?: cur.pinnedSessionIds,
        archivedSessionIds = remoteMeta?.second ?: cur.archivedSessionIds,
        gitStatus = git ?: cur.gitStatus,
        gitHistory = history ?: cur.gitHistory,
        workspaceFiles = files ?: cur.workspaceFiles,
        hostStats = host ?: cur.hostStats,
        workspaceLoading = false,
    )

    private fun resolveActiveEpoch(expectedEpoch: Long?): Long? {
        val myEpoch = expectedEpoch ?: currentEpoch()
        return myEpoch.takeIf { it == currentEpoch() }
    }

    fun refreshWorkspace(expectedEpoch: Long? = null) {
        val gen = currentCancelGen()
        val myEpoch = resolveActiveEpoch(expectedEpoch) ?: return
        val s = state.value
        val reqUrl = s.url.trim()
        val reqHostId = s.activeHostId
        val reqCwd = s.cwd
        val reqToken = s.token
        val reqFileQuery = s.workspaceFileQuery
        val reqGitPath = s.gitHistoryPath
        if (reqUrl.isEmpty() || !setLoadingIfCurrent(gen, myEpoch, reqHostId, reqUrl)) return
        val launched = launchSingleJob(gen, myEpoch, { next -> refreshJob.also { refreshJob = next } }) {
            val git = WorkspaceClient.fetchGitStatus(reqUrl, reqToken, reqCwd)
            val files = WorkspaceClient.fetchFiles(reqUrl, reqToken, reqCwd, reqFileQuery)
            val history = WorkspaceClient.fetchGitHistory(reqUrl, reqToken, reqCwd, reqGitPath)
            val host = WorkspaceClient.fetchHostStats(reqUrl, reqToken, reqCwd)
            val remoteMeta = WorkspaceClient.fetchSessionMeta(reqUrl, reqToken)
            if (!isActive || !isStillCurrent(myEpoch, reqHostId, reqUrl) || state.value.cwd != reqCwd) {
                return@launchSingleJob
            }
            remoteMeta?.let { (remotePinned, remoteArchived) ->
                onHostMetaSynced(reqHostId, remotePinned, remoteArchived, myEpoch)
            }
            state.update { cur ->
                if (!isStateCurrent(cur, myEpoch, reqHostId, reqUrl) || cur.cwd != reqCwd) cur
                else applyRefreshedWorkspace(cur, git, history, files, host, remoteMeta)
            }
        }
        if (!launched) {
            state.update { cur ->
                if (isStateCurrent(cur, myEpoch, reqHostId, reqUrl)) cur.copy(workspaceLoading = false) else cur
            }
        }
    }

    fun searchWorkspaceFiles(query: String) {
        val gen = currentCancelGen()
        val myEpoch = currentEpoch()
        state.update { it.copy(workspaceFileQuery = query) }
        val s = state.value
        val reqUrl = s.url.trim()
        val reqHostId = s.activeHostId
        val reqCwd = s.cwd
        val reqToken = s.token
        if (reqUrl.isEmpty()) return
        launchSingleJob(gen, myEpoch, { next -> fileSearchJob.also { fileSearchJob = next } }) {
            delay(150)
            if (!isActive || !isStillCurrent(myEpoch, reqHostId, reqUrl)) return@launchSingleJob
            val files = WorkspaceClient.fetchFiles(reqUrl, reqToken, reqCwd, query)
            if (files != null && isActive) {
                state.update { cur ->
                    if (isStateCurrent(cur, myEpoch, reqHostId, reqUrl) &&
                        cur.workspaceFileQuery == query &&
                        cur.cwd == reqCwd
                    ) {
                        cur.copy(workspaceFiles = files)
                    } else {
                        cur
                    }
                }
            }
        }
    }

    fun openGitHistory(path: String? = null) {
        val gen = currentCancelGen()
        val myEpoch = currentEpoch()
        val cleanPath = path?.trim()?.takeIf { it.isNotEmpty() }
        val s = state.value
        val reqUrl = s.url.trim()
        val reqHostId = s.activeHostId
        val reqCwd = s.cwd
        val reqToken = s.token
        if (reqUrl.isEmpty()) return
        var started = false
        state.update { cur ->
            if (!isStateCurrent(cur, myEpoch, reqHostId, reqUrl) || currentCancelGen() != gen) {
                started = false; cur
            } else {
                started = true; cur.copy(gitHistoryPath = cleanPath, activeFilePreview = null, workspaceLoading = true)
            }
        }
        if (!started) return
        val launched = launchSingleJob(gen, myEpoch, { next -> previewJob.also { previewJob = next } }) {
            val history = WorkspaceClient.fetchGitHistory(reqUrl, reqToken, reqCwd, cleanPath)
            if (!isActive) return@launchSingleJob
            state.update { cur ->
                if (!isStateCurrent(cur, myEpoch, reqHostId, reqUrl)) cur
                else cur.copy(gitHistory = history ?: cur.gitHistory, workspaceLoading = false)
            }
        }
        if (!launched) {
            state.update { cur ->
                if (isStateCurrent(cur, myEpoch, reqHostId, reqUrl)) cur.copy(workspaceLoading = false) else cur
            }
        }
    }

    suspend fun browseDirectories(path: String): DirectoryListUi? {
        val s = state.value
        if (s.url.isBlank()) return null
        return withContext(Dispatchers.IO) {
            WorkspaceClient.fetchDirectories(s.url, s.token, s.cwd, path)
        }
    }

    private fun loadPreview(fetcher: (RedstartUiState) -> FilePreviewUi?) {
        val gen = currentCancelGen()
        val myEpoch = currentEpoch()
        val s = state.value
        val reqUrl = s.url.trim()
        val reqHostId = s.activeHostId
        if (reqUrl.isEmpty() || !setLoadingIfCurrent(gen, myEpoch, reqHostId, reqUrl)) return
        val launched = launchSingleJob(gen, myEpoch, { next -> previewJob.also { previewJob = next } }) {
            val preview = fetcher(s)
            if (!isActive) return@launchSingleJob
            state.update { cur ->
                if (!isStateCurrent(cur, myEpoch, reqHostId, reqUrl)) cur
                else cur.copy(activeFilePreview = preview, workspaceLoading = false)
            }
        }
        if (!launched) {
            state.update { cur ->
                if (isStateCurrent(cur, myEpoch, reqHostId, reqUrl)) cur.copy(workspaceLoading = false) else cur
            }
        }
    }

    fun openCommitDiff(hash: String) = loadPreview { s ->
        WorkspaceClient.fetchCommitDiff(s.url, s.token, s.cwd, hash, s.gitHistoryPath)
    }

    fun openGitDiff(path: String) = loadPreview { s ->
        WorkspaceClient.fetchGitDiff(s.url, s.token, s.cwd, path)
    }

    fun openWorkspaceFile(path: String) = loadPreview { s ->
        WorkspaceClient.fetchFileContent(s.url, s.token, s.cwd, path)
    }

    fun closeFilePreview() {
        state.update { it.copy(activeFilePreview = null) }
    }

    fun attachWorkspaceFileToPrompt(relPath: String) {
        val cleanCwd = state.value.cwd.trimEnd('/')
        val fullPath = "$cleanCwd/$relPath"
        val uri = runCatching {
            java.net.URI("file", null, if (fullPath.startsWith("/")) fullPath else "/$fullPath", null).toASCIIString()
        }.getOrDefault("file://$fullPath")
        val resource = PromptResourceAttachment(
            uri = uri,
            name = relPath,
            mimeType = null,
            text = null,
        )
        state.update { cur ->
            val deduped = (cur.pendingResources.filterNot { it.uri == uri } + resource).take(6)
            cur.copy(pendingResources = deduped, activeFilePreview = null)
        }
    }

    fun refreshSchedules(expectedEpoch: Long? = null) {
        val gen = currentCancelGen()
        val myEpoch = resolveActiveEpoch(expectedEpoch) ?: return
        val s = state.value
        val reqUrl = s.url.trim()
        val reqHostId = s.activeHostId
        val reqToken = s.token
        if (reqUrl.isEmpty() || myEpoch != currentEpoch()) return
        launchSingleJob(gen, myEpoch, { next -> schedulesJob.also { schedulesJob = next } }) {
            val fetched = WorkspaceClient.fetchSchedules(reqUrl, reqToken)
            if (!isActive || fetched == null) return@launchSingleJob
            state.update { cur ->
                if (!isStateCurrent(cur, myEpoch, reqHostId, reqUrl)) cur
                else cur.copy(schedules = fetched, scheduleError = null)
            }
        }
    }

    fun saveSchedule(req: SaveScheduleRequest) {
        val gen = currentCancelGen()
        val myEpoch = currentEpoch()
        val s = state.value
        val reqUrl = s.url.trim()
        val reqHostId = s.activeHostId
        val reqToken = s.token
        if (reqUrl.isEmpty()) return
        launchScheduleMutation(gen, myEpoch) {
            val res = WorkspaceClient.saveSchedule(
                wsUrl = reqUrl,
                token = reqToken,
                id = req.id,
                name = req.name,
                prompt = req.prompt,
                cronExpr = req.cronExpr,
                agentId = req.agentId,
                cwd = req.cwd,
                reuseSession = req.reuseSession,
                enabled = req.enabled,
            )
            if (!isStillCurrent(myEpoch, reqHostId, reqUrl)) return@launchScheduleMutation
            res.onSuccess {
                state.update { cur ->
                    if (!isStateCurrent(cur, myEpoch, reqHostId, reqUrl)) cur
                    else cur.copy(scheduleError = null, bannerMessage = "Saved schedule \"${req.name}\"")
                }
                if (isStillCurrent(myEpoch, reqHostId, reqUrl)) refreshSchedules(expectedEpoch = myEpoch)
            }.onFailure { err ->
                state.update { cur ->
                    if (!isStateCurrent(cur, myEpoch, reqHostId, reqUrl)) cur
                    else cur.copy(scheduleError = err.message ?: "Failed saving schedule")
                }
            }
        }
    }

    fun deleteSchedule(id: String) {
        val gen = currentCancelGen()
        val myEpoch = currentEpoch()
        val s = state.value
        val reqUrl = s.url.trim()
        val reqHostId = s.activeHostId
        val reqToken = s.token
        if (reqUrl.isEmpty()) return
        launchScheduleMutation(gen, myEpoch) {
            val ok = WorkspaceClient.deleteSchedule(reqUrl, reqToken, id)
            if (!isStillCurrent(myEpoch, reqHostId, reqUrl)) return@launchScheduleMutation
            if (ok) {
                refreshSchedules(expectedEpoch = myEpoch)
            } else {
                state.update { cur ->
                    if (!isStateCurrent(cur, myEpoch, reqHostId, reqUrl)) cur
                    else cur.copy(scheduleError = "Failed deleting schedule")
                }
            }
        }
    }

    fun runScheduleNow(id: String) {
        val gen = currentCancelGen()
        val myEpoch = currentEpoch()
        val s = state.value
        val reqUrl = s.url.trim()
        val reqHostId = s.activeHostId
        val reqToken = s.token
        if (reqUrl.isEmpty()) return
        launchScheduleMutation(gen, myEpoch) {
            val res = WorkspaceClient.runScheduleNow(reqUrl, reqToken, id)
            if (!isStillCurrent(myEpoch, reqHostId, reqUrl)) return@launchScheduleMutation
            res.onSuccess { task ->
                state.update { cur ->
                    if (!isStateCurrent(cur, myEpoch, reqHostId, reqUrl)) cur
                    else cur.copy(scheduleError = null, bannerMessage = "Running \"${task.name}\"…")
                }
                if (isStillCurrent(myEpoch, reqHostId, reqUrl)) refreshSchedules(expectedEpoch = myEpoch)
            }.onFailure { err ->
                state.update { cur ->
                    if (!isStateCurrent(cur, myEpoch, reqHostId, reqUrl)) cur
                    else cur.copy(scheduleError = err.message ?: "Failed running schedule")
                }
            }
        }
    }
}
