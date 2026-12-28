package cc.westness.redstart

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.redstart_core.CoreDomainSlots
import uniffi.redstart_core.PromptResourceAttachment
import java.util.Collections
import java.util.concurrent.ConcurrentHashMap

/**
 * Coordinates workspace/git inspector queries, file/diff previews, and server schedule CRUD
 * on behalf of [RedstartViewModel], owning background jobs and guarding every async callback
 * against host switches via `(connectionEpoch, activeHostId)`.
 */
internal class WorkspaceInspectorCoordinator(
    private val scope: CoroutineScope,
    private val state: MutableStateFlow<RedstartUiState>,
    private val currentEpoch: () -> Long,
    private val slots: CoreDomainSlots = CoreDomainSlots("inspector"),
    private val onHostMetaSynced: (hostId: String, pinned: Set<String>, archived: Set<String>, expectedEpoch: Long) -> Unit,
) {
    private val jobsLock = Any()
    private var refreshJob: Job? = null
    private var diagnosticsJob: Job? = null
    private var fileSearchJob: Job? = null
    private var historyJob: Job? = null
    private var previewJob: Job? = null
    private var schedulesJob: Job? = null
    private val scheduleMutationJobs = Collections.newSetFromMap(ConcurrentHashMap<Job, Boolean>())

    fun cancelAll() {
        val toCancel = synchronized(jobsLock) {
            slots.resetHost()
            buildList {
                refreshJob?.let(::add); refreshJob = null
                diagnosticsJob?.let(::add); diagnosticsJob = null
                fileSearchJob?.let(::add); fileSearchJob = null
                historyJob?.let(::add); historyJob = null
                previewJob?.let(::add); previewJob = null
                schedulesJob?.let(::add); schedulesJob = null
                addAll(scheduleMutationJobs)
                scheduleMutationJobs.clear()
            }
        }
        toCancel.forEach { it.cancel() }
    }

    private fun currentCancelGen(): Long = slots.hostGen()

    private fun isPreviewCurrent(gen: Long, seq: Long): Boolean = slots.isSlotCurrent("preview", gen, seq)

    private fun cancelPreviewJob() {
        val prev = synchronized(jobsLock) {
            slots.invalidateSlot("preview")
            previewJob.also { previewJob = null }
        }
        prev?.cancel()
    }

    private fun createPreviewJob(
        expectedGen: Long,
        expectedEpoch: Long,
        block: suspend CoroutineScope.(Long) -> Unit,
    ): Pair<Job, Long>? {
        var assignedSeq = 0L
        val job = scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            block(assignedSeq)
        }
        val prev = synchronized(jobsLock) {
            if (expectedEpoch != currentEpoch()) { job.cancel(); return null }
            val ticket = slots.beginSlot("preview", expectedGen) ?: run { job.cancel(); return null }
            assignedSeq = ticket.opSeq
            previewJob.also { previewJob = job }
        }
        prev?.cancel()
        return job to assignedSeq
    }

    private fun abandonPreviewJob(job: Job) {
        synchronized(jobsLock) {
            if (previewJob === job) previewJob = null
        }
        job.cancel()
    }

    private fun launchSingleJob(
        expectedGen: Long,
        expectedEpoch: Long,
        swapSlot: (Job?) -> Job?,
        block: suspend CoroutineScope.() -> Unit,
    ): Boolean {
        val job = scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY, block = block)
        val prev = synchronized(jobsLock) {
            if (!slots.isHostCurrent(expectedGen) || expectedEpoch != currentEpoch()) {
                job.cancel(); return false
            }
            swapSlot(job)
        }
        prev?.cancel(); job.start(); return true
    }

    private fun launchScheduleMutation(expectedGen: Long, expectedEpoch: Long, block: suspend () -> Unit): Boolean {
        val job = scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) { block() }
        val registered = synchronized(jobsLock) {
            if (!slots.isHostCurrent(expectedGen) || expectedEpoch != currentEpoch()) {
                job.cancel(); false
            } else {
                scheduleMutationJobs.add(job); true
            }
        }
        if (!registered) return false
        job.invokeOnCompletion { synchronized(jobsLock) { scheduleMutationJobs.remove(job) } }
        job.start(); return true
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
            if (!isStateCurrent(cur, myEpoch, reqHostId, reqUrl) || !slots.isHostCurrent(gen)) cur
            else { applied = true; cur.copy(workspaceLoading = true) }
        }
        return applied
    }

    private fun applyRefreshedWorkspace(
        cur: RedstartUiState,
        git: GitStatusUi?,
        history: GitHistoryUi?,
        files: WorkspaceFilesUi?,
        host: HostStatsUi?,
        remoteMeta: Pair<Set<String>, Set<String>>?,
    ): RedstartUiState = cur.copy(
        pinnedSessionIds = remoteMeta?.first ?: cur.pinnedSessionIds,
        archivedSessionIds = remoteMeta?.second ?: cur.archivedSessionIds,
        gitStatus = git ?: cur.gitStatus,
        gitHistory = history ?: cur.gitHistory,
        workspaceFiles = files?.files ?: cur.workspaceFiles,
        workspaceNestedFiles = files?.nestedChildren ?: cur.workspaceNestedFiles,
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
        val reqCheckpoints = s.gitHistoryIncludeCheckpoints
        if (reqUrl.isEmpty() || !setLoadingIfCurrent(gen, myEpoch, reqHostId, reqUrl)) return
        val launched = launchSingleJob(gen, myEpoch, { next -> refreshJob.also { refreshJob = next } }) {
            val git = WorkspaceClient.fetchGitStatus(reqUrl, reqToken, reqCwd)
            val files = WorkspaceClient.fetchWorkspaceFiles(reqUrl, reqToken, reqCwd, reqFileQuery)
            val history = WorkspaceClient.fetchGitHistory(reqUrl, reqToken, reqCwd, reqGitPath, reqCheckpoints)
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
                else {
                    val freshHist = history.takeIf { cur.gitHistoryPath == reqGitPath && cur.gitHistoryIncludeCheckpoints == reqCheckpoints }
                    applyRefreshedWorkspace(cur, git, freshHist, files, host, remoteMeta)
                }
            }
        }
        if (!launched) {
            state.update { cur ->
                if (isStateCurrent(cur, myEpoch, reqHostId, reqUrl)) cur.copy(workspaceLoading = false) else cur
            }
        } else {
            refreshDiagnosticsAsync(gen, myEpoch, reqUrl, reqToken, reqHostId, reqCwd)
        }
    }

    private fun refreshDiagnosticsAsync(gen: Long, myEpoch: Long, reqUrl: String, reqToken: String?, reqHostId: String, reqCwd: String) {
        launchSingleJob(gen, myEpoch, { next -> diagnosticsJob.also { diagnosticsJob = next } }) {
            val diag = WorkspaceDiagnosticsApi.fetch(reqUrl, reqToken, reqCwd) ?: return@launchSingleJob
            if (!isActive) return@launchSingleJob
            state.update { cur ->
                if (!isStateCurrent(cur, myEpoch, reqHostId, reqUrl) || cur.cwd != reqCwd) cur
                else cur.copy(workspaceDiagnostics = diag)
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
            val files = WorkspaceClient.fetchWorkspaceFiles(reqUrl, reqToken, reqCwd, query)
            if (files != null && isActive) {
                state.update { cur ->
                    if (isStateCurrent(cur, myEpoch, reqHostId, reqUrl) &&
                        cur.workspaceFileQuery == query &&
                        cur.cwd == reqCwd
                    ) {
                        cur.copy(
                            workspaceFiles = files.files,
                            workspaceNestedFiles = files.nestedChildren,
                        )
                    } else {
                        cur
                    }
                }
            }
        }
    }

    private fun clearStrandedPreviewLoading(cur: RedstartUiState, reqHostId: String, reqUrl: String): RedstartUiState {
        if (cur.activeHostId != reqHostId || !ServerUrlResolver.isSameHostTarget(cur.url, reqUrl)) return cur
        if (cur.loadingFilePreviewTitle == null && !cur.workspaceLoading) return cur
        val clearWorkspaceLoading = synchronized(jobsLock) { refreshJob?.isActive != true }
        return cur.copy(
            loadingFilePreviewTitle = null,
            workspaceLoading = if (clearWorkspaceLoading) false else cur.workspaceLoading,
        )
    }

    private fun <T> runPreviewTask(
        beginState: (RedstartUiState) -> RedstartUiState,
        fetch: (RedstartUiState) -> T,
        applyResult: (RedstartUiState, T) -> RedstartUiState,
    ) {
        val gen = currentCancelGen()
        val myEpoch = currentEpoch()
        val s = state.value
        val reqUrl = s.url.trim()
        val reqHostId = s.activeHostId
        val reqCwd = s.cwd
        if (reqUrl.isEmpty()) return
        val (job, myPreviewSeq) = createPreviewJob(gen, myEpoch) { seq ->
            val result = fetch(s)
            if (!isActive) return@createPreviewJob
            state.update { cur ->
                when {
                    !isPreviewCurrent(gen, seq) -> cur
                    !isStateCurrent(cur, myEpoch, reqHostId, reqUrl) || cur.cwd != reqCwd ->
                        clearStrandedPreviewLoading(cur, reqHostId, reqUrl)
                    else -> applyResult(cur, result)
                }
            }
        } ?: return
        var started = false
        state.update { cur ->
            if (!isStateCurrent(cur, myEpoch, reqHostId, reqUrl) ||
                cur.cwd != reqCwd || !isPreviewCurrent(gen, myPreviewSeq)
            ) {
                started = false; cur
            } else {
                started = true; beginState(cur)
            }
        }
        if (!started) {
            abandonPreviewJob(job)
            return
        }
        job.start()
    }

    fun openGitHistory(path: String? = null, includeCheckpoints: Boolean? = null) {
        val gen = currentCancelGen(); val myEpoch = currentEpoch(); val s = state.value
        val reqUrl = s.url.trim(); val reqHostId = s.activeHostId; val reqCwd = s.cwd
        if (reqUrl.isEmpty()) return
        val cleanPath = path?.trim()?.takeIf { it.isNotEmpty() }
        val nextCp = includeCheckpoints ?: s.gitHistoryIncludeCheckpoints
        if (!launchSingleJob(gen, myEpoch, { next -> historyJob.also { historyJob = next } }) {
                val history = WorkspaceClient.fetchGitHistory(reqUrl, s.token, reqCwd, cleanPath, nextCp)
                if (!isActive || !isStillCurrent(myEpoch, reqHostId, reqUrl)) return@launchSingleJob
                state.update { cur ->
                    if (!isStateCurrent(cur, myEpoch, reqHostId, reqUrl) || cur.cwd != reqCwd) cur
                    else if (history != null) cur.copy(gitHistory = history, gitHistoryPath = cleanPath, gitHistoryIncludeCheckpoints = history.includeCheckpoints, workspaceLoading = false)
                    else cur.copy(workspaceLoading = false)
                }
            }) return
        state.update { cur ->
            if (!isStateCurrent(cur, myEpoch, reqHostId, reqUrl) || cur.cwd != reqCwd) cur
            else cur.copy(activeFilePreview = null, loadingFilePreviewTitle = null, filePreviewError = null, workspaceLoading = true)
        }
    }

    suspend fun browseDirectories(path: String, hostId: String? = null): DirectoryListUi? {
        val s = state.value
        if (s.url.isBlank()) return null
        val targetHost = hostId?.trim()?.takeIf { it.isNotEmpty() }
        return if (targetHost == null) withContext(Dispatchers.IO) { WorkspaceClient.fetchDirectories(s.url, s.token, s.cwd, path) }
        else UnifiedMenuApi.fetchHostDirectories(s.url, s.token, targetHost, path)
    }

    private fun loadPreview(
        title: String,
        errorLabel: String,
        fetcher: (RedstartUiState) -> FilePreviewUi?,
    ) {
        runPreviewTask(
            beginState = { cur ->
                cur.copy(activeFilePreview = null, filePreviewError = null, loadingFilePreviewTitle = title, workspaceLoading = true)
            },
            fetch = fetcher,
            applyResult = { cur, preview ->
                if (preview != null) {
                    cur.copy(activeFilePreview = preview, filePreviewError = null, loadingFilePreviewTitle = null, workspaceLoading = false)
                } else {
                    val msg = "Failed to load $errorLabel: $title"
                    cur.copy(
                        activeFilePreview = null,
                        loadingFilePreviewTitle = null,
                        filePreviewError = FilePreviewErrorUi(title = title, message = msg),
                        workspaceLoading = false,
                    )
                }
            },
        )
    }

    fun openCommitDiff(hash: String) = loadPreview("Commit ${hash.take(7)}", "commit") { s ->
        WorkspaceClient.fetchCommitDiff(s.url, s.token, s.cwd, hash, s.gitHistoryPath)
    }

    fun openAllChangesDiff(mode: String = "working", filterPaths: List<String>? = null) {
        val isTurnFiltered = mode == "working" && !filterPaths.isNullOrEmpty()
        val label = if (mode == "branch") "Branch compare" else if (isTurnFiltered) "Current turn changes" else "All changes"
        loadPreview(label, "diff") { s ->
            GitReviewClient.fetchAllChangesDiff(s.url, s.token, s.cwd, mode, filterPaths = filterPaths)
        }
    }

    suspend fun loadDiffContext(
        path: String,
        gitRef: String?,
        startLine: Int,
        endLine: Int,
        repoRelative: Boolean = false,
    ): DiffContextSliceUi? {
        val s = state.value
        val expectedEpoch = currentEpoch()
        val expectedHost = s.activeHostId
        val expectedCwd = s.cwd
        val res = withContext(Dispatchers.IO) {
            GitReviewClient.fetchDiffContext(s.url, s.token, expectedCwd, path, gitRef, startLine, endLine, repoRelative)
        }
        val cur = state.value
        return if (currentEpoch() == expectedEpoch && cur.activeHostId == expectedHost && cur.cwd == expectedCwd) res else null
    }

    fun openGitDiff(path: String) = loadPreview(path, "diff") { s ->
        WorkspaceClient.fetchGitDiff(s.url, s.token, s.cwd, path)
    }

    fun openWorkspaceFile(path: String) = loadPreview(path, "file") { s ->
        WorkspaceClient.fetchFileContent(s.url, s.token, s.cwd, path)
    }

    fun closeFilePreview() {
        cancelPreviewJob()
        state.update { it.copy(activeFilePreview = null, loadingFilePreviewTitle = null, filePreviewError = null, workspaceLoading = false) }
    }

    fun attachWorkspaceFileToPrompt(relPath: String) {
        cancelPreviewJob()
        val cleanCwd = state.value.cwd.trimEnd('/')
        val fullPath = "$cleanCwd/$relPath"
        val uri = runCatching {
            java.net.URI("file", null, if (fullPath.startsWith("/")) fullPath else "/$fullPath", null).toASCIIString()
        }.getOrDefault("file://$fullPath")
        val resource = PromptResourceAttachment(uri = uri, name = relPath, mimeType = null, text = null)
        state.update { cur ->
            val deduped = (cur.pendingResources.filterNot { it.uri == uri } + resource).take(6)
            cur.copy(
                pendingResources = deduped,
                activeFilePreview = null,
                loadingFilePreviewTitle = null,
                filePreviewError = null,
                workspaceLoading = false,
            )
        }
    }

    fun refreshSchedules(expectedEpoch: Long? = null) {
        val gen = currentCancelGen(); val myEpoch = resolveActiveEpoch(expectedEpoch) ?: return
        val s = state.value; val reqUrl = s.url.trim()
        if (reqUrl.isEmpty() || myEpoch != currentEpoch()) return
        launchSingleJob(gen, myEpoch, { next -> schedulesJob.also { schedulesJob = next } }) {
            val fetched = WorkspaceClient.fetchSchedules(reqUrl, s.token)
            if (!isActive || fetched == null) return@launchSingleJob
            updateIfHostCurrent(myEpoch, s.activeHostId, reqUrl) { it.copy(schedules = fetched, scheduleError = null) }
        }
    }

    private inline fun updateIfHostCurrent(
        myEpoch: Long,
        reqHostId: String,
        reqUrl: String,
        crossinline transform: (RedstartUiState) -> RedstartUiState,
    ) {
        state.update { cur -> if (isStateCurrent(cur, myEpoch, reqHostId, reqUrl)) transform(cur) else cur }
    }

    private fun launchScheduleAction(
        block: suspend (epoch: Long, hostId: String, url: String, token: String?) -> Unit,
    ): Boolean {
        val gen = currentCancelGen(); val myEpoch = currentEpoch(); val s = state.value
        val reqUrl = s.url.trim()
        if (reqUrl.isEmpty()) return false
        return launchScheduleMutation(gen, myEpoch) { block(myEpoch, s.activeHostId, reqUrl, s.token) }
    }

    fun saveSchedule(req: SaveScheduleRequest, onResult: ((Boolean) -> Unit)? = null) {
        val launched = launchScheduleAction { myEpoch, reqHostId, reqUrl, reqToken ->
            var ok = false
            try {
                val res = WorkspaceClient.saveSchedule(
                    wsUrl = reqUrl, token = reqToken, id = req.id, name = req.name, prompt = req.prompt,
                    cronExpr = req.cronExpr, agentId = req.agentId, cwd = req.cwd,
                    reuseSession = req.reuseSession, enabled = req.enabled,
                )
                if (!isStillCurrent(myEpoch, reqHostId, reqUrl)) return@launchScheduleAction
                res.onSuccess {
                    ok = true
                    updateIfHostCurrent(myEpoch, reqHostId, reqUrl) {
                        it.withBanner("Saved schedule \"${req.name}\"").copy(scheduleError = null)
                    }
                    if (isStillCurrent(myEpoch, reqHostId, reqUrl)) refreshSchedules(expectedEpoch = myEpoch)
                }.onFailure { err ->
                    updateIfHostCurrent(myEpoch, reqHostId, reqUrl) {
                        it.copy(scheduleError = err.message ?: "Failed saving schedule")
                    }
                }
            } finally {
                if (onResult != null) withContext(NonCancellable + Dispatchers.Main.immediate) { onResult(ok) }
            }
        }
        if (!launched) onResult?.invoke(false)
    }

    fun deleteSchedule(id: String) {
        launchScheduleAction { myEpoch, reqHostId, reqUrl, reqToken ->
            val ok = WorkspaceClient.deleteSchedule(reqUrl, reqToken, id)
            if (!isStillCurrent(myEpoch, reqHostId, reqUrl)) return@launchScheduleAction
            if (ok) refreshSchedules(expectedEpoch = myEpoch)
            else updateIfHostCurrent(myEpoch, reqHostId, reqUrl) { it.copy(scheduleError = "Failed deleting schedule") }
        }
    }

    fun runScheduleNow(id: String) {
        launchScheduleAction { myEpoch, reqHostId, reqUrl, reqToken ->
            val res = WorkspaceClient.runScheduleNow(reqUrl, reqToken, id)
            if (!isStillCurrent(myEpoch, reqHostId, reqUrl)) return@launchScheduleAction
            res.onSuccess { task ->
                updateIfHostCurrent(myEpoch, reqHostId, reqUrl) {
                    it.withBanner("Running \"${task.name}\"…").copy(scheduleError = null)
                }
                if (isStillCurrent(myEpoch, reqHostId, reqUrl)) refreshSchedules(expectedEpoch = myEpoch)
            }.onFailure { err ->
                updateIfHostCurrent(myEpoch, reqHostId, reqUrl) {
                    it.copy(scheduleError = err.message ?: "Failed running schedule")
                }
            }
        }
    }
}
