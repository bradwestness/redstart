package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import org.json.JSONObject
import uniffi.redstart_core.CoreGitActionResult
import uniffi.redstart_core.CoreGitBranchEntry
import uniffi.redstart_core.CoreGitFileChange
import uniffi.redstart_core.CoreGitRepoMeta
import uniffi.redstart_core.CoreGitStashEntry
import uniffi.redstart_core.CoreGitStatus
import uniffi.redstart_core.CoreGitStatusPollResult
import uniffi.redstart_core.CoreRemoteActionUrl
import uniffi.redstart_core.RedstartException
import uniffi.redstart_core.coreFetchGitRepoMeta
import uniffi.redstart_core.coreGitBranch
import uniffi.redstart_core.coreGitCommit
import uniffi.redstart_core.coreGitDiscard
import uniffi.redstart_core.coreGitPostAction
import uniffi.redstart_core.coreGitStage
import uniffi.redstart_core.coreGitStash
import uniffi.redstart_core.coreGitSync
import uniffi.redstart_core.coreGitUnstage
import uniffi.redstart_core.coreIsSafeRemoteActionUrl
import uniffi.redstart_core.coreParseGitActionResult
import uniffi.redstart_core.coreParseGitRepoMeta
import uniffi.redstart_core.coreParseGitStatus
import uniffi.redstart_core.corePollGitStatus

data class GitBranchEntryUi(
    val name: String,
    val isCurrent: Boolean,
    val upstream: String?,
    val ahead: Int,
    val behind: Int,
)

data class GitStashEntryUi(
    val refName: String,
    val index: Int,
    val message: String,
    val age: String,
)

data class GitRepoMetaUi(
    val isRepo: Boolean,
    val repoRoot: String?,
    val branch: String?,
    val detached: Boolean,
    val upstream: String?,
    val remotes: List<String>,
    val ahead: Int,
    val behind: Int,
    val branches: List<GitBranchEntryUi>,
    val stashes: List<GitStashEntryUi>,
    val stagedCount: Int,
    val unstagedCount: Int,
    val untrackedCount: Int,
)

data class RemoteActionUrlUi(
    val url: String,
    val label: String,
)

data class GitActionResultUi(
    val ok: Boolean,
    val action: String,
    val summary: String,
    val output: String,
    val remoteUrls: List<RemoteActionUrlUi>,
)

sealed interface GitStatusPollResult {
    data object NotModified : GitStatusPollResult
    data class Updated(val status: GitStatusUi, val etag: String?) : GitStatusPollResult
    data object Error : GitStatusPollResult
}

data class GitActionsApi(
    val fetchMeta: (wsUrl: String, token: String?, cwd: String) -> Result<GitRepoMetaUi> =
        GitActionsClient::fetchMeta,
    val stage: (wsUrl: String, token: String?, cwd: String, paths: List<String>, all: Boolean) -> Result<GitActionResultUi> =
        GitActionsClient::stage,
    val unstage: (wsUrl: String, token: String?, cwd: String, paths: List<String>, all: Boolean) -> Result<GitActionResultUi> =
        GitActionsClient::unstage,
    val discard: (wsUrl: String, token: String?, cwd: String, paths: List<String>) -> Result<GitActionResultUi> =
        GitActionsClient::discard,
    val commit: (wsUrl: String, token: String?, cwd: String, message: String, stageAll: Boolean) -> Result<GitActionResultUi> =
        GitActionsClient::commit,
    val stash: (
        wsUrl: String,
        token: String?,
        cwd: String,
        action: String,
        message: String?,
        includeUntracked: Boolean,
        stashRef: String?,
        confirmed: Boolean,
    ) -> Result<GitActionResultUi> = GitActionsClient::stash,
    val branch: (wsUrl: String, token: String?, cwd: String, action: String, name: String) -> Result<GitActionResultUi> =
        GitActionsClient::branch,
    val sync: (
        wsUrl: String,
        token: String?,
        cwd: String,
        action: String,
        remote: String?,
        setUpstream: Boolean,
        confirmed: Boolean,
    ) -> Result<GitActionResultUi> = GitActionsClient::sync,
    val pollGitStatus: (
        wsUrl: String,
        token: String?,
        cwd: String,
        lastEtag: String?,
    ) -> GitStatusPollResult = GitActionsClient::pollGitStatus,
)

data class GitActionsHost(
    val wsUrl: String,
    val token: String?,
    val cwd: String,
    val onRefresh: () -> Unit,
    val api: GitActionsApi = GitActionsApi(),
    val coordinator: GitActionsCoordinator? = null,
)

internal fun isSafeRemoteActionUrl(rawUrl: String): Boolean = coreIsSafeRemoteActionUrl(rawUrl)

private fun CoreGitBranchEntry.toUi(): GitBranchEntryUi = GitBranchEntryUi(
    name = name,
    isCurrent = isCurrent,
    upstream = upstream,
    ahead = ahead,
    behind = behind,
)

private fun CoreGitStashEntry.toUi(): GitStashEntryUi = GitStashEntryUi(
    refName = refName,
    index = index,
    message = message,
    age = age,
)

private fun CoreGitRepoMeta.toUi(): GitRepoMetaUi = GitRepoMetaUi(
    isRepo = isRepo,
    repoRoot = repoRoot,
    branch = branch,
    detached = detached,
    upstream = upstream,
    remotes = remotes,
    ahead = ahead,
    behind = behind,
    branches = branches.map(CoreGitBranchEntry::toUi),
    stashes = stashes.map(CoreGitStashEntry::toUi),
    stagedCount = stagedCount,
    unstagedCount = unstagedCount,
    untrackedCount = untrackedCount,
)

private fun CoreRemoteActionUrl.toUi(): RemoteActionUrlUi = RemoteActionUrlUi(url = url, label = label)

private fun CoreGitActionResult.toUi(): GitActionResultUi = GitActionResultUi(
    ok = ok,
    action = action,
    summary = summary,
    output = output,
    remoteUrls = remoteUrls.map(CoreRemoteActionUrl::toUi),
)

private fun CoreGitFileChange.toUiChange(): GitFileChangeUi = GitFileChangeUi(
    path = path,
    status = status,
    staged = staged,
    added = added,
    removed = removed,
    binary = binary,
    generated = generated,
    vendored = vendored,
    oldPath = oldPath,
    indexStatus = indexStatus,
    worktreeStatus = worktreeStatus,
)

private fun CoreGitStatus.toUiStatus(): GitStatusUi = GitStatusUi(
    isRepo = isRepo,
    branch = branch,
    ahead = ahead,
    behind = behind,
    files = files.map(CoreGitFileChange::toUiChange),
)

private inline fun <T> mapGitCoreResult(block: () -> T): Result<T> = runCatching(block).fold(
    onSuccess = { Result.success(it) },
    onFailure = { err ->
        if (err is CancellationException) throw err
        val mapped = if (err is RedstartException) {
            IllegalStateException(formatRedstartError(err), err)
        } else {
            err
        }
        Result.failure(mapped)
    },
)

/**
 * Thin UniFFI facade over `redstart-core`'s `/workspace/git*` actions & ETag polling client.
 */
internal object GitActionsClient {
    fun parseRepoMeta(obj: JSONObject): GitRepoMetaUi =
        coreParseGitRepoMeta(obj.toString())?.toUi()
            ?: GitRepoMetaUi(false, null, null, false, null, emptyList(), 0, 0, emptyList(), emptyList(), 0, 0, 0)

    fun parseActionResult(obj: JSONObject): GitActionResultUi =
        coreParseGitActionResult(obj.toString())?.toUi()
            ?: GitActionResultUi(ok = true, action = "", summary = "Git action completed.", output = "", remoteUrls = emptyList())

    fun parseGitStatusJson(obj: JSONObject): GitStatusUi =
        coreParseGitStatus(obj.toString())?.toUiStatus()
            ?: GitStatusUi(isRepo = false, branch = null, ahead = 0, behind = 0, files = emptyList())

    fun pollGitStatus(
        wsUrl: String,
        token: String?,
        cwd: String,
        lastEtag: String?,
    ): GitStatusPollResult = when (val res = corePollGitStatus(wsUrl, token, cwd, lastEtag)) {
        is CoreGitStatusPollResult.NotModified -> GitStatusPollResult.NotModified
        is CoreGitStatusPollResult.Updated -> GitStatusPollResult.Updated(res.status.toUiStatus(), res.etag)
        is CoreGitStatusPollResult.Error -> GitStatusPollResult.Error
    }

    fun fetchMeta(wsUrl: String, token: String?, cwd: String): Result<GitRepoMetaUi> = mapGitCoreResult {
        coreFetchGitRepoMeta(wsUrl, token, cwd).toUi()
    }

    fun stage(wsUrl: String, token: String?, cwd: String, paths: List<String>, all: Boolean): Result<GitActionResultUi> =
        mapGitCoreResult { coreGitStage(wsUrl, token, cwd, paths, all).toUi() }

    fun unstage(wsUrl: String, token: String?, cwd: String, paths: List<String>, all: Boolean): Result<GitActionResultUi> =
        mapGitCoreResult { coreGitUnstage(wsUrl, token, cwd, paths, all).toUi() }

    fun discard(wsUrl: String, token: String?, cwd: String, paths: List<String>): Result<GitActionResultUi> =
        mapGitCoreResult { coreGitDiscard(wsUrl, token, cwd, paths).toUi() }

    fun commit(wsUrl: String, token: String?, cwd: String, message: String, stageAll: Boolean): Result<GitActionResultUi> =
        mapGitCoreResult { coreGitCommit(wsUrl, token, cwd, message, stageAll).toUi() }

    @Suppress("LongParameterList")
    fun stash(
        wsUrl: String,
        token: String?,
        cwd: String,
        action: String,
        message: String? = null,
        includeUntracked: Boolean = true,
        stashRef: String? = null,
        confirmed: Boolean = false,
    ): Result<GitActionResultUi> = mapGitCoreResult {
        coreGitStash(wsUrl, token, cwd, action, message, includeUntracked, stashRef, confirmed).toUi()
    }

    fun branch(wsUrl: String, token: String?, cwd: String, action: String, name: String): Result<GitActionResultUi> =
        mapGitCoreResult { coreGitBranch(wsUrl, token, cwd, action, name).toUi() }

    @Suppress("LongParameterList")
    fun sync(
        wsUrl: String,
        token: String?,
        cwd: String,
        action: String,
        remote: String? = null,
        setUpstream: Boolean = false,
        confirmed: Boolean = false,
    ): Result<GitActionResultUi> = mapGitCoreResult {
        coreGitSync(wsUrl, token, cwd, action, remote, setUpstream, confirmed).toUi()
    }

    internal fun postAction(
        wsUrl: String,
        token: String?,
        endpoint: String,
        payload: JSONObject,
        readTimeoutMs: Int,
    ): Result<GitActionResultUi> = mapGitCoreResult {
        coreGitPostAction(wsUrl, token, endpoint, payload.toString(), readTimeoutMs.coerceAtLeast(100).toULong()).toUi()
    }
}
