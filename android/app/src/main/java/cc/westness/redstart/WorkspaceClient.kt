package cc.westness.redstart

import java.net.URLEncoder
import kotlinx.coroutines.CancellationException
import org.json.JSONObject
import uniffi.redstart_core.CoreActiveTurn
import uniffi.redstart_core.CoreClientState
import uniffi.redstart_core.CoreCommitDetail
import uniffi.redstart_core.CoreDirectoryList
import uniffi.redstart_core.CoreFilePreview
import uniffi.redstart_core.CoreGitGraphCommit
import uniffi.redstart_core.CoreGitHistory
import uniffi.redstart_core.CoreGitStatus
import uniffi.redstart_core.CoreRailNodeKind
import uniffi.redstart_core.CoreRailTrackKind
import uniffi.redstart_core.CoreScheduledTask
import uniffi.redstart_core.CoreSemanticHighlight
import uniffi.redstart_core.CoreSemanticRailRow
import uniffi.redstart_core.CoreWorkspaceFiles
import uniffi.redstart_core.coreDeleteSchedule
import uniffi.redstart_core.coreFetchActiveTurns
import uniffi.redstart_core.coreFetchClientState
import uniffi.redstart_core.coreFetchCommitDiff
import uniffi.redstart_core.coreFetchDirectories
import uniffi.redstart_core.coreFetchFileContent
import uniffi.redstart_core.coreFetchFiles
import uniffi.redstart_core.coreFetchGitDiff
import uniffi.redstart_core.coreFetchGitHistory
import uniffi.redstart_core.coreFetchGitStatus
import uniffi.redstart_core.coreFetchHostStats
import uniffi.redstart_core.coreFetchRawMedia
import uniffi.redstart_core.coreFetchSchedules
import uniffi.redstart_core.coreFetchSessionMeta
import uniffi.redstart_core.coreFetchWorkspaceFilesWithOptions
import uniffi.redstart_core.coreHttpGetJson
import uniffi.redstart_core.coreHttpPostJson
import uniffi.redstart_core.coreRunScheduleNow
import uniffi.redstart_core.coreSaveClientState
import uniffi.redstart_core.coreSaveSchedule
import uniffi.redstart_core.coreSearchServerSessions
import uniffi.redstart_core.coreUpsertSessionMeta

internal fun CoreSemanticHighlight.toUi(): SemanticHighlightUi = SemanticHighlightUi(
    language = language,
    lines = lines.map { row -> row.map { SemanticSpan(it.start, it.length, it.kind) } },
    intraline = intraline.map { row -> row.map { IntralineRange(it.start, it.length) } },
    folds = folds.map { FoldRangeUi(it.start, it.end, it.kind) },
)

private fun CoreRailNodeKind.toUi(): RailNodeKindUi = when (this) {
    CoreRailNodeKind.COMMIT -> RailNodeKindUi.COMMIT
    CoreRailNodeKind.MERGE -> RailNodeKindUi.MERGE
    CoreRailNodeKind.ROOT -> RailNodeKindUi.ROOT
    CoreRailNodeKind.TIP -> RailNodeKindUi.TIP
}

private fun CoreRailTrackKind.toUi(): RailTrackKindUi = when (this) {
    CoreRailTrackKind.PASS_THROUGH -> RailTrackKindUi.PASS_THROUGH
    CoreRailTrackKind.IN_STRAIGHT -> RailTrackKindUi.IN_STRAIGHT
    CoreRailTrackKind.IN_MERGE -> RailTrackKindUi.IN_MERGE
    CoreRailTrackKind.OUT_STRAIGHT -> RailTrackKindUi.OUT_STRAIGHT
    CoreRailTrackKind.OUT_FORK -> RailTrackKindUi.OUT_FORK
    CoreRailTrackKind.OUT_JOIN -> RailTrackKindUi.OUT_JOIN
}

private fun CoreSemanticRailRow.toUi(): SemanticRailRowUi = SemanticRailRowUi(
    lanes = lanes,
    node = RailNodeUi(node.lane, node.colorIdx, node.kind.toUi()),
    tracks = tracks.map { RailTrackUi(it.kind.toUi(), it.fromLane, it.toLane, it.colorIdx) },
)

private fun CoreGitStatus.toUi(): GitStatusUi = GitStatusUi(
    isRepo = isRepo,
    branch = branch,
    ahead = ahead,
    behind = behind,
    files = files.map {
        GitFileChangeUi(
            path = it.path,
            status = it.status,
            staged = it.staged,
            added = it.added,
            removed = it.removed,
            binary = it.binary,
            generated = it.generated,
            vendored = it.vendored,
            oldPath = it.oldPath,
            indexStatus = it.indexStatus,
            worktreeStatus = it.worktreeStatus,
        )
    },
)

private fun CoreGitGraphCommit.toUi(): GitGraphCommitUi = GitGraphCommitUi(
    hash = hash,
    shortHash = shortHash,
    parents = parents,
    author = author,
    timestamp = timestamp,
    subject = subject,
    refs = refs,
    col = col,
    colorIdx = colorIdx,
    passThrough = passThrough,
    inEdges = inEdges.map { GraphEdgeUi(it.fromCol, it.toCol, it.colorIdx) },
    outEdges = outEdges.map { GraphEdgeUi(it.fromCol, it.toCol, it.colorIdx) },
    rail = rail?.toUi(),
)

private fun CoreGitHistory.toUi(): GitHistoryUi = GitHistoryUi(
    isRepo = isRepo,
    path = path,
    includeCheckpoints = includeCheckpoints,
    maxLanes = maxLanes,
    commits = commits.map(CoreGitGraphCommit::toUi),
    railPalette = railPalette,
)

private fun CoreCommitDetail.toUi(): CommitDetailUi = CommitDetailUi(
    hash = hash,
    shortHash = shortHash,
    parents = parents,
    author = author,
    authorEmail = authorEmail,
    timestamp = timestamp,
    subject = subject,
    body = body,
    files = files.map {
        CommitFileStatUi(it.path, it.added, it.removed, it.binary, it.status, it.oldPath)
    },
)

private fun CoreFilePreview.toUi(): FilePreviewUi = FilePreviewUi(
    path = path,
    content = content,
    isDiff = isDiff,
    truncated = truncated,
    isBinary = isBinary,
    mimeType = mimeType,
    sizeBytes = sizeBytes,
    rawBytes = rawBytes,
    commitDetail = commitDetail?.toUi(),
    highlight = highlight?.toUi(),
    tabSize = tabSize,
)

private fun CoreDirectoryList.toUi(): DirectoryListUi = DirectoryListUi(
    currentDir = currentDir,
    parentDir = parentDir,
    filter = filter,
    exists = exists,
    entries = entries.map { DirectoryEntryUi(it.name, it.path, it.isGitRepo) },
)

private fun CoreScheduledTask.toUi(): ScheduledTaskUi = ScheduledTaskUi(
    id = id,
    name = name,
    prompt = prompt,
    cronExpr = cronExpr,
    agentId = agentId,
    cwd = cwd,
    reuseSession = reuseSession,
    enabled = enabled,
    lastRunAt = lastRunAt,
    lastStatus = lastStatus,
    lastError = lastError,
    lastSessionId = lastSessionId,
    lastPreview = lastPreview,
    nextRunAt = nextRunAt,
)

private fun CoreClientState.toUi(): ClientStateUi = ClientStateUi(
    activeAgentId = activeAgentId,
    activeSessionId = activeSessionId,
    activeCwd = activeCwd,
    lastSessionsByAgent = lastSessionsByAgent.associateTo(LinkedHashMap()) { it.key to it.value },
    busySendMode = busySendMode,
)

private fun CoreWorkspaceFiles.toUi(): WorkspaceFilesUi = WorkspaceFilesUi(
    files = files,
    truncated = truncated,
    nestedChildren = nestedChildren.associateTo(LinkedHashMap()) { it.parent to it.children },
    compactFolders = compactFolders,
    nestedExpandDefault = nestedExpandDefault,
    excludedCount = excludedCount,
)

private fun CoreActiveTurn.toUi(): ActiveTurnUi = ActiveTurnUi(agentId, sessionId, label, startedAt)

private inline fun <T> withCancellableCore(block: () -> T): T {
    if (CancellableHttp.isCancelled()) throw CancellationException()
    val res = block()
    if (CancellableHttp.isCancelled()) throw CancellationException()
    return res
}

/**
 * Thin Kotlin facade delegating workspace, git, schedules, and session-state HTTP/JSON calls
 * to the shared Rust `redstart-core` (`reqwest` + `rustls`) UniFFI client.
 */
object WorkspaceClient {
    internal const val PREVIEW_READ_TIMEOUT_MS = 8_000

    internal fun JSONObject.optNonBlankString(key: String): String? =
        if (isNull(key)) null else optString(key).takeIf { it.isNotBlank() }

    private fun enc(raw: String): String = URLEncoder.encode(raw, "UTF-8")

    fun fetchGitStatus(wsUrl: String, token: String?, cwd: String): GitStatusUi? =
        withCancellableCore { coreFetchGitStatus(wsUrl, token, cwd)?.toUi() }

    fun fetchGitHistory(
        wsUrl: String,
        token: String?,
        cwd: String,
        path: String? = null,
        includeCheckpoints: Boolean = false,
    ): GitHistoryUi? =
        withCancellableCore { coreFetchGitHistory(wsUrl, token, cwd, path, includeCheckpoints)?.toUi() }

    fun fetchCommitDiff(wsUrl: String, token: String?, cwd: String, hash: String, path: String? = null): FilePreviewUi? =
        withCancellableCore { coreFetchCommitDiff(wsUrl, token, cwd, hash, path)?.toUi() }

    fun fetchDirectories(wsUrl: String, token: String?, cwd: String, path: String? = null): DirectoryListUi? =
        withCancellableCore { coreFetchDirectories(wsUrl, token, cwd, path)?.toUi() }

    fun fetchGitDiff(wsUrl: String, token: String?, cwd: String, path: String): FilePreviewUi? =
        withCancellableCore { coreFetchGitDiff(wsUrl, token, cwd, path)?.toUi() }

    fun fetchWorkspaceFiles(
        wsUrl: String,
        token: String?,
        cwd: String,
        query: String,
        includeExcluded: Boolean = false,
    ): WorkspaceFilesUi? =
        withCancellableCore { coreFetchWorkspaceFilesWithOptions(wsUrl, token, cwd, query, includeExcluded)?.toUi() }

    fun fetchFiles(wsUrl: String, token: String?, cwd: String, query: String): List<String>? =
        withCancellableCore { coreFetchFiles(wsUrl, token, cwd, query) }

    fun fetchFileContent(wsUrl: String, token: String?, cwd: String, path: String): FilePreviewUi? =
        withCancellableCore { coreFetchFileContent(wsUrl, token, cwd, path)?.toUi() }

    fun fetchRawMedia(wsUrl: String, token: String?, cwd: String, path: String): ByteArray? =
        withCancellableCore { coreFetchRawMedia(wsUrl, token, cwd, path) }

    fun fetchSchedules(wsUrl: String, token: String?): List<ScheduledTaskUi>? =
        withCancellableCore { coreFetchSchedules(wsUrl, token)?.map(CoreScheduledTask::toUi) }

    @Suppress("LongParameterList")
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
    ): Result<ScheduledTaskUi> = runCatching {
        coreSaveSchedule(wsUrl, token, id, name, prompt, cronExpr, agentId, cwd, reuseSession, enabled).toUi()
    }

    fun deleteSchedule(wsUrl: String, token: String?, id: String): Boolean =
        coreDeleteSchedule(wsUrl, token, id)

    fun runScheduleNow(wsUrl: String, token: String?, id: String): Result<ScheduledTaskUi> = runCatching {
        coreRunScheduleNow(wsUrl, token, id).toUi()
    }

    fun fetchHostStats(
        wsUrl: String,
        token: String?,
        cwd: String,
        isDark: Boolean = true,
        window: String = "3m",
    ): HostStatsUi? = withCancellableCore {
        coreFetchHostStats(wsUrl, token, cwd, isDark, window)?.toUi()
    }

    fun fetchSessionMeta(wsUrl: String, token: String?): Pair<Set<String>, Set<String>>? =
        withCancellableCore { coreFetchSessionMeta(wsUrl, token)?.let { it.pinned.toSet() to it.archived.toSet() } }

    fun upsertSessionMeta(
        wsUrl: String,
        token: String?,
        sessionId: String,
        pinned: Boolean? = null,
        archived: Boolean? = null,
        title: String? = null,
    ): Boolean = coreUpsertSessionMeta(wsUrl, token, sessionId, pinned, archived, title)

    fun fetchClientState(wsUrl: String, token: String?): ClientStateUi? =
        withCancellableCore { coreFetchClientState(wsUrl, token)?.toUi() }

    fun saveClientState(
        wsUrl: String,
        token: String?,
        activeAgentId: String? = null,
        activeSessionId: String? = null,
        activeCwd: String? = null,
        busySendMode: String? = null,
    ): Boolean = coreSaveClientState(wsUrl, token, activeAgentId, activeSessionId, activeCwd, busySendMode)

    fun searchServerSessions(wsUrl: String, token: String?, query: String): Map<String, String>? =
        withCancellableCore {
            coreSearchServerSessions(wsUrl, token, query)?.associateTo(LinkedHashMap()) { it.key to it.value }
        }

    fun fetchSessionHistory(wsUrl: String, token: String?, sessionId: String): SessionHistoryUi? {
        if (sessionId.isBlank()) return null
        val endpoint = "/api/sessions/${ServerUrlResolver.encodePathSegment(sessionId)}/history"
        val raw = withCancellableCore { coreHttpGetJson(wsUrl, token, endpoint, "", 4500uL) }
            ?: return null
        return SessionHistoryReconciler.parseSessionHistoryJson(raw, sessionId)
    }

    fun fetchActiveTurns(wsUrl: String, token: String?): List<ActiveTurnUi>? =
        withCancellableCore { coreFetchActiveTurns(wsUrl, token)?.map(CoreActiveTurn::toUi) }

    internal fun postJson(
        wsUrl: String,
        token: String?,
        endpoint: String,
        body: String,
        readTimeoutMs: Int = 4500,
    ): JSONObject? = withCancellableCore {
        val raw = coreHttpPostJson(wsUrl, token, endpoint, body, readTimeoutMs.coerceAtLeast(500).toULong())
            ?: return@withCancellableCore null
        runCatching { JSONObject(raw) }.getOrNull()
    }

    internal fun getJson(
        wsUrl: String,
        token: String?,
        endpoint: String,
        queryString: String,
        readTimeoutMs: Int = 4500,
    ): JSONObject? = withCancellableCore {
        val raw = coreHttpGetJson(wsUrl, token, endpoint, queryString, readTimeoutMs.coerceAtLeast(500).toULong())
            ?: return@withCancellableCore null
        runCatching { JSONObject(raw) }.getOrNull()
    }
}
