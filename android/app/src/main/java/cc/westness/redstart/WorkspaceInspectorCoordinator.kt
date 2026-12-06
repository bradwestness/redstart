package cc.westness.redstart

import android.content.SharedPreferences
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.redstart_core.PromptResourceAttachment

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
 * on behalf of [RedstartViewModel], owning the associated background jobs and cancellation.
 */
internal class WorkspaceInspectorCoordinator(
    private val scope: CoroutineScope,
    private val state: MutableStateFlow<RedstartUiState>,
    private val prefs: SharedPreferences,
    private val currentEpoch: () -> Long,
) {
    private var refreshJob: Job? = null
    private var fileSearchJob: Job? = null
    private var previewJob: Job? = null

    fun cancelAll() {
        refreshJob?.cancel()
        fileSearchJob?.cancel()
        previewJob?.cancel()
    }

    fun refreshWorkspace() {
        val s = state.value
        val reqUrl = s.url.trim()
        val reqCwd = s.cwd
        if (reqUrl.isEmpty()) return
        val myEpoch = currentEpoch()
        refreshJob?.cancel()
        state.update { it.copy(workspaceLoading = true) }
        refreshJob = scope.launch(Dispatchers.IO) {
            val git = WorkspaceClient.fetchGitStatus(reqUrl, s.token, reqCwd)
            val files = WorkspaceClient.fetchFiles(reqUrl, s.token, reqCwd, state.value.workspaceFileQuery)
            val history = WorkspaceClient.fetchGitHistory(reqUrl, s.token, reqCwd, state.value.gitHistoryPath)
            val host = WorkspaceClient.fetchHostStats(reqUrl, s.token, reqCwd)
            val remoteMeta = WorkspaceClient.fetchSessionMeta(reqUrl, s.token)
            if (!isActive || myEpoch != currentEpoch() || state.value.url.trim() != reqUrl || state.value.cwd != reqCwd) {
                return@launch
            }
            if (remoteMeta != null) {
                val (remotePinned, remoteArchived) = remoteMeta
                prefs.edit()
                    .putStringSet("pinned_session_ids", remotePinned)
                    .putStringSet("archived_session_ids", remoteArchived)
                    .apply()
                state.update { it.copy(pinnedSessionIds = remotePinned, archivedSessionIds = remoteArchived) }
            }
            state.update {
                it.copy(
                    gitStatus = git ?: it.gitStatus,
                    gitHistory = history ?: it.gitHistory,
                    workspaceFiles = files ?: it.workspaceFiles,
                    hostStats = host ?: it.hostStats,
                    workspaceLoading = false,
                )
            }
        }
    }

    fun searchWorkspaceFiles(query: String) {
        state.update { it.copy(workspaceFileQuery = query) }
        val s = state.value
        val reqUrl = s.url.trim()
        val reqCwd = s.cwd
        if (reqUrl.isEmpty()) return
        fileSearchJob?.cancel()
        fileSearchJob = scope.launch(Dispatchers.IO) {
            delay(150)
            val files = WorkspaceClient.fetchFiles(reqUrl, s.token, reqCwd, query)
            if (files != null && isActive && state.value.workspaceFileQuery == query && state.value.cwd == reqCwd) {
                state.update { it.copy(workspaceFiles = files) }
            }
        }
    }

    fun openGitHistory(path: String? = null) {
        val cleanPath = path?.trim()?.takeIf { it.isNotEmpty() }
        state.update { it.copy(gitHistoryPath = cleanPath, activeFilePreview = null, workspaceLoading = true) }
        val s = state.value
        if (s.url.isBlank()) return
        previewJob?.cancel()
        previewJob = scope.launch(Dispatchers.IO) {
            val history = WorkspaceClient.fetchGitHistory(s.url, s.token, s.cwd, cleanPath)
            state.update {
                it.copy(
                    gitHistory = history ?: it.gitHistory,
                    workspaceLoading = false,
                )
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
        val s = state.value
        if (s.url.isBlank()) return
        previewJob?.cancel()
        state.update { it.copy(workspaceLoading = true) }
        previewJob = scope.launch(Dispatchers.IO) {
            val preview = fetcher(s)
            state.update { it.copy(activeFilePreview = preview, workspaceLoading = false) }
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

    fun refreshSchedules() {
        val s = state.value
        if (s.url.isBlank()) return
        scope.launch(Dispatchers.IO) {
            val fetched = WorkspaceClient.fetchSchedules(s.url, s.token)
            if (fetched != null) {
                state.update { it.copy(schedules = fetched, scheduleError = null) }
            }
        }
    }

    fun saveSchedule(req: SaveScheduleRequest) {
        val s = state.value
        if (s.url.isBlank()) return
        scope.launch(Dispatchers.IO) {
            val res = WorkspaceClient.saveSchedule(
                wsUrl = s.url,
                token = s.token,
                id = req.id,
                name = req.name,
                prompt = req.prompt,
                cronExpr = req.cronExpr,
                agentId = req.agentId,
                cwd = req.cwd,
                reuseSession = req.reuseSession,
                enabled = req.enabled,
            )
            res.onSuccess {
                state.update { it.copy(scheduleError = null, bannerMessage = "Saved schedule \"${req.name}\"") }
                refreshSchedules()
            }.onFailure { err ->
                state.update { it.copy(scheduleError = err.message ?: "Failed saving schedule") }
            }
        }
    }

    fun deleteSchedule(id: String) {
        val s = state.value
        if (s.url.isBlank()) return
        scope.launch(Dispatchers.IO) {
            val ok = WorkspaceClient.deleteSchedule(s.url, s.token, id)
            if (ok) {
                refreshSchedules()
            } else {
                state.update { it.copy(scheduleError = "Failed deleting schedule") }
            }
        }
    }

    fun runScheduleNow(id: String) {
        val s = state.value
        if (s.url.isBlank()) return
        scope.launch(Dispatchers.IO) {
            val res = WorkspaceClient.runScheduleNow(s.url, s.token, id)
            res.onSuccess { task ->
                state.update { it.copy(scheduleError = null, bannerMessage = "Running \"${task.name}\"…") }
                refreshSchedules()
            }.onFailure { err ->
                state.update { it.copy(scheduleError = err.message ?: "Failed running schedule") }
            }
        }
    }
}
