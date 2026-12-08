package cc.westness.redstart

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

internal data class GitActionsRequestContext(
    val epoch: Long,
    val hostId: String,
    val wsUrl: String,
    val token: String?,
    val cwd: String,
)

internal data class GitActionsUiState(
    val busyCwds: Set<String> = emptySet(),
    val banner: GitBannerState? = null,
    val activeDialog: GitActionDialogState? = null,
    val activeDialogCwd: String? = null,
    val dialogError: String? = null,
) {
    fun isBusyFor(cwd: String): Boolean = cwd in busyCwds
    fun bannerFor(cwd: String): GitBannerState? = banner?.takeIf { it.cwd == cwd }
    fun dialogFor(cwd: String): GitActionDialogState? = activeDialog?.takeIf { activeDialogCwd == cwd }
    fun dialogErrorFor(cwd: String): String? = dialogError?.takeIf { activeDialogCwd == cwd }
}

/**
 * Owns Quick Git Action execution, busy locking, dialogs, and result banners in a scope that
 * outlives individual tab compositions (such as `viewModelScope`), so switching inspector tabs
 * or opening a diff preview never cancels an in-flight git mutation or drops PR/MR links.
 */
class GitActionsCoordinator internal constructor(
    private val scope: CoroutineScope,
    private val currentContext: () -> GitActionsRequestContext?,
    private val onRefresh: (expectedEpoch: Long) -> Unit,
    private val api: GitActionsApi = GitActionsApi(),
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val onGitStatusPolled: ((GitActionsRequestContext, GitStatusUi) -> Unit)? = null,
    private val isGeneratingProvider: () -> Boolean = { false },
    private val currentGitStatusProvider: (() -> GitStatusUi?)? = null,
) {
    private data class CachedPollEtag(
        val hostId: String,
        val wsUrl: String,
        val token: String,
        val cwd: String,
        val etag: String,
        val status: GitStatusUi,
    )

    private data class PollWindow(
        val hostGen: Long,
        val pollGen: Long,
        val ifNoneMatch: String?,
    )

    private val lock = Any()
    private var hostGen = 0L
    private var pollGen = 0L
    private var cachedPollEtag: CachedPollEtag? = null
    private val inFlightCwds = LinkedHashSet<String>()
    private val activeJobs = LinkedHashSet<Job>()

    private val _uiState = MutableStateFlow(GitActionsUiState())
    internal val uiState: StateFlow<GitActionsUiState> = _uiState.asStateFlow()

    internal fun invalidatePendingPoll() {
        synchronized(lock) {
            pollGen += 1
            cachedPollEtag = null
        }
    }

    internal fun resetForHostChange() {
        val toCancel = synchronized(lock) {
            hostGen += 1
            pollGen += 1
            cachedPollEtag = null
            inFlightCwds.clear()
            _uiState.value = GitActionsUiState()
            activeJobs.toList().also { activeJobs.clear() }
        }
        toCancel.forEach { it.cancel() }
    }

    internal fun openDialog(cwd: String, dialog: GitActionDialogState) {
        val preGen = synchronized(lock) { hostGen }
        val ctx = currentContext() ?: return
        if (ctx.cwd != cwd) return
        synchronized(lock) {
            if (hostGen != preGen || cwd in inFlightCwds) return
            pollGen += 1
            _uiState.update { cur ->
                if (cur.activeDialog != null && cur.activeDialogCwd == cwd) {
                    cur
                } else {
                    cur.copy(activeDialog = dialog, activeDialogCwd = cwd, dialogError = null)
                }
            }
        }
    }

    internal fun dismissDialog() {
        synchronized(lock) {
            val curCwd = _uiState.value.activeDialogCwd
            if (curCwd != null && curCwd in inFlightCwds) return
            _uiState.update { it.copy(activeDialog = null, activeDialogCwd = null, dialogError = null) }
        }
    }

    internal fun dismissBanner(cwd: String) {
        _uiState.update { cur ->
            if (cur.banner?.cwd == cwd) cur.copy(banner = null) else cur
        }
    }

    internal fun runAction(
        cwd: String,
        closeDialogOnSuccess: Boolean = false,
        op: (GitActionsRequestContext, GitActionsApi) -> Result<GitActionResultUi>,
    ) {
        val preGen = synchronized(lock) { hostGen }
        val ctx = currentContext() ?: return
        if (ctx.cwd != cwd || ctx.wsUrl.isBlank()) return
        acquireAndLaunchTracked(preGen, cwd, clearDialogError = true, requireNoDialog = false) { gen ->
            val res = withContext(ioDispatcher) { runCatching { op(ctx, api) }.fold({ it }, { Result.failure(it) }) }
            releaseCwd(gen, cwd)
            val curCtx = currentHostContextIfSame(ctx, gen) ?: return@acquireAndLaunchTracked
            res.onSuccess { out -> applyActionSuccess(gen, ctx, curCtx, out, closeDialogOnSuccess) }
                .onFailure { err -> applyActionFailure(gen, ctx, curCtx, err, closeDialogOnSuccess) }
        }
    }

    private fun applyActionSuccess(
        gen: Long,
        ctx: GitActionsRequestContext,
        curCtx: GitActionsRequestContext,
        out: GitActionResultUi,
        closeDialogOnSuccess: Boolean,
    ) {
        val applied = synchronized(lock) {
            if (hostGen != gen) return@synchronized false
            pollGen += 1
            cachedPollEtag = null
            _uiState.update { cur ->
                val keepBanner = curCtx.cwd == ctx.cwd || cur.banner?.cwd == ctx.cwd
                val nextBanner = if (keepBanner) {
                    GitBannerState(
                        cwd = ctx.cwd,
                        summary = out.summary,
                        isError = false,
                        remoteUrls = out.remoteUrls,
                    )
                } else {
                    cur.banner
                }
                val closeDlg = closeDialogOnSuccess && cur.activeDialogCwd == ctx.cwd
                cur.copy(
                    banner = nextBanner,
                    activeDialog = if (closeDlg) null else cur.activeDialog,
                    activeDialogCwd = if (closeDlg) null else cur.activeDialogCwd,
                    dialogError = if (closeDlg) null else cur.dialogError,
                )
            }
            true
        }
        if (applied && curCtx.cwd == ctx.cwd) onRefresh(curCtx.epoch)
    }

    private fun applyActionFailure(
        gen: Long,
        ctx: GitActionsRequestContext,
        curCtx: GitActionsRequestContext,
        err: Throwable,
        closeDialogOnSuccess: Boolean,
    ) {
        val msg = err.message?.takeIf { it.isNotBlank() } ?: "Git action failed."
        synchronized(lock) {
            if (hostGen != gen) return@synchronized
            cachedPollEtag = null
            _uiState.update { cur ->
                val showInDialog = closeDialogOnSuccess &&
                    cur.activeDialog != null &&
                    cur.activeDialogCwd == ctx.cwd
                when {
                    showInDialog -> cur.copy(dialogError = msg)
                    curCtx.cwd == ctx.cwd ->
                        cur.copy(banner = GitBannerState(cwd = ctx.cwd, summary = msg, isError = true))
                    else -> cur
                }
            }
        }
    }

    internal fun currentPollIntervalMs(): Long =
        if (isGeneratingProvider()) POLL_INTERVAL_ACTIVE_MS else POLL_INTERVAL_IDLE_MS

    internal suspend fun pollChangesOnce(
        cwd: String,
        displayedStatus: GitStatusUi? = null,
    ): GitStatusUi? {
        val ctx = currentContext()?.takeIf { it.cwd == cwd && it.wsUrl.isNotBlank() }
            ?: return null
        val window = capturePollWindow(ctx, displayedStatus) ?: return null
        val result = withContext(ioDispatcher) {
            runCatching { api.pollGitStatus(ctx.wsUrl, ctx.token, ctx.cwd, window.ifNoneMatch) }
                .getOrDefault(GitStatusPollResult.Error)
        }
        val curCtx = currentHostContextIfSame(ctx, window.hostGen)?.takeIf { it.cwd == ctx.cwd }
            ?: return null
        val fresh = commitPollResult(curCtx, window, result) ?: return null
        onGitStatusPolled?.invoke(curCtx, fresh)
        return fresh
    }

    private fun isBusyOrDialogOpenLocked(cwd: String): Boolean {
        val active = _uiState.value
        return cwd in inFlightCwds || (active.activeDialog != null && active.activeDialogCwd == cwd)
    }

    private fun capturePollWindow(
        ctx: GitActionsRequestContext,
        displayedStatus: GitStatusUi?,
    ): PollWindow? {
        val hasProvider = currentGitStatusProvider != null
        val providerStatus = currentGitStatusProvider?.invoke()
        val normToken = ctx.token?.trim().orEmpty()
        return synchronized(lock) {
            if (isBusyOrDialogOpenLocked(ctx.cwd)) return@synchronized null
            val cached = cachedPollEtag
            val matchesCached = cached != null &&
                cached.hostId == ctx.hostId &&
                cached.cwd == ctx.cwd &&
                cached.token == normToken &&
                ServerUrlResolver.isSameHostTarget(cached.wsUrl, ctx.wsUrl) &&
                (!hasProvider || cached.status == providerStatus) &&
                (displayedStatus == null || cached.status == displayedStatus)
            if (!matchesCached && cached != null) {
                cachedPollEtag = null
            }
            PollWindow(
                hostGen = hostGen,
                pollGen = pollGen,
                ifNoneMatch = if (matchesCached) cached?.etag else null,
            )
        }
    }

    private fun commitPollResult(
        curCtx: GitActionsRequestContext,
        window: PollWindow,
        result: GitStatusPollResult,
    ): GitStatusUi? = synchronized(lock) {
        if (hostGen != window.hostGen || pollGen != window.pollGen || isBusyOrDialogOpenLocked(curCtx.cwd)) {
            return@synchronized null
        }
        when (result) {
            is GitStatusPollResult.Updated -> {
                cachedPollEtag = result.etag?.trim()?.takeIf { it.isNotEmpty() }?.let { cleanEtag ->
                    CachedPollEtag(
                        hostId = curCtx.hostId,
                        wsUrl = curCtx.wsUrl,
                        token = curCtx.token?.trim().orEmpty(),
                        cwd = curCtx.cwd,
                        etag = cleanEtag,
                        status = result.status,
                    )
                }
                result.status
            }
            GitStatusPollResult.NotModified, GitStatusPollResult.Error -> null
        }
    }

    internal fun openMetaDialog(
        cwd: String,
        buildDialog: (GitRepoMetaUi) -> GitActionDialogState,
    ) {
        val preGen = synchronized(lock) { hostGen }
        val ctx = currentContext() ?: return
        if (ctx.cwd != cwd || ctx.wsUrl.isBlank()) return
        acquireAndLaunchTracked(preGen, cwd, clearDialogError = true, requireNoDialog = true) { gen ->
            val res = withContext(ioDispatcher) {
                runCatching { api.fetchMeta(ctx.wsUrl, ctx.token, ctx.cwd) }.fold({ it }, { Result.failure(it) })
            }
            releaseCwd(gen, cwd)
            val curCtx = currentHostContextIfSame(ctx, gen)
            if (curCtx == null || curCtx.cwd != ctx.cwd) return@acquireAndLaunchTracked
            applyMetaDialogResult(gen, ctx.cwd, res, buildDialog)
        }
    }

    private fun applyMetaDialogResult(
        gen: Long,
        cwd: String,
        res: Result<GitRepoMetaUi>,
        buildDialog: (GitRepoMetaUi) -> GitActionDialogState,
    ) {
        res.onSuccess { meta ->
            val dialog = buildDialog(meta)
            synchronized(lock) {
                if (hostGen != gen) return@synchronized
                pollGen += 1
                _uiState.update { cur ->
                    if (cur.activeDialog != null && cur.activeDialogCwd == cwd) {
                        cur
                    } else {
                        cur.copy(activeDialog = dialog, activeDialogCwd = cwd, dialogError = null)
                    }
                }
            }
        }.onFailure { err ->
            val msg = err.message?.takeIf { it.isNotBlank() } ?: "Could not inspect repository."
            synchronized(lock) {
                if (hostGen != gen) return@synchronized
                _uiState.update { cur ->
                    cur.copy(banner = GitBannerState(cwd = cwd, summary = msg, isError = true))
                }
            }
        }
    }

    private fun releaseCwd(gen: Long, cwd: String) {
        synchronized(lock) {
            if (hostGen == gen && inFlightCwds.remove(cwd)) {
                pollGen += 1
                _uiState.update { cur -> cur.copy(busyCwds = cur.busyCwds - cwd) }
            }
        }
    }

    private fun currentHostContextIfSame(
        req: GitActionsRequestContext,
        gen: Long,
    ): GitActionsRequestContext? {
        val sameGen = synchronized(lock) { hostGen == gen }
        if (!sameGen) return null
        val cur = currentContext() ?: return null
        val sameHost = cur.hostId == req.hostId &&
            cur.token?.trim().orEmpty() == req.token?.trim().orEmpty() &&
            ServerUrlResolver.isSameHostTarget(cur.wsUrl, req.wsUrl)
        return cur.takeIf { sameHost }
    }

    private fun acquireAndLaunchTracked(
        expectedGen: Long,
        cwd: String,
        clearDialogError: Boolean,
        requireNoDialog: Boolean,
        block: suspend (gen: Long) -> Unit,
    ) {
        var startedJob: Job? = null
        val job = scope.launch(start = CoroutineStart.LAZY) {
            try {
                block(expectedGen)
            } finally {
                releaseCwd(expectedGen, cwd)
                startedJob?.let { j -> synchronized(lock) { activeJobs.remove(j) } }
            }
        }
        startedJob = job
        val registered = synchronized(lock) {
            val active = _uiState.value
            val blockedByDialog = requireNoDialog && active.activeDialog != null && active.activeDialogCwd == cwd
            if (hostGen != expectedGen || cwd in inFlightCwds || blockedByDialog) {
                false
            } else {
                inFlightCwds.add(cwd)
                pollGen += 1
                activeJobs.add(job)
                _uiState.update { cur ->
                    cur.copy(
                        busyCwds = cur.busyCwds + cwd,
                        dialogError = if (clearDialogError && cur.activeDialogCwd == cwd) null else cur.dialogError,
                    )
                }
                true
            }
        }
        if (registered) {
            job.start()
        } else {
            job.cancel()
        }
    }

    internal companion object {
        internal const val POLL_INTERVAL_ACTIVE_MS = 3_000L
        internal const val POLL_INTERVAL_IDLE_MS = 6_000L

        fun fromState(
            scope: CoroutineScope,
            state: MutableStateFlow<RedstartUiState>,
            currentEpoch: () -> Long,
            onRefresh: (expectedEpoch: Long) -> Unit,
            api: GitActionsApi = GitActionsApi(),
            ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
        ): GitActionsCoordinator = GitActionsCoordinator(
            scope = scope,
            currentContext = {
                val s = state.value
                val url = s.url.trim()
                if (url.isEmpty() || s.cwd.isBlank()) {
                    null
                } else {
                    GitActionsRequestContext(
                        epoch = currentEpoch(),
                        hostId = s.activeHostId,
                        wsUrl = url,
                        token = s.token,
                        cwd = s.cwd,
                    )
                }
            },
            onRefresh = onRefresh,
            api = api,
            ioDispatcher = ioDispatcher,
            onGitStatusPolled = { ctx, fresh ->
                state.update { cur ->
                    val same = cur.activeHostId == ctx.hostId &&
                        cur.cwd == ctx.cwd &&
                        ServerUrlResolver.isSameHostTarget(cur.url, ctx.wsUrl)
                    if (same && cur.gitStatus != fresh) cur.copy(gitStatus = fresh) else cur
                }
            },
            isGeneratingProvider = { state.value.isGenerating },
            currentGitStatusProvider = { state.value.gitStatus },
        )

        fun forStandaloneHost(
            scope: CoroutineScope,
            hostProvider: () -> GitActionsHost,
            ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
        ): GitActionsCoordinator = GitActionsCoordinator(
            scope = scope,
            currentContext = {
                val h = hostProvider()
                GitActionsRequestContext(
                    epoch = 0L,
                    hostId = "",
                    wsUrl = h.wsUrl,
                    token = h.token,
                    cwd = h.cwd,
                )
            },
            onRefresh = { hostProvider().onRefresh() },
            api = hostProvider().api,
            ioDispatcher = ioDispatcher,
        )
    }
}
