package cc.westness.redstart

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

@Composable
@Suppress("LongParameterList")
internal fun SmartLaunchSection(
    targets: LaunchTargetsSnapshotUi?,
    fallbackAgents: List<ServerAgentInfo>,
    selectedHostId: String?,
    selectedAgentId: String?,
    selectedRepoKey: String?,
    enabled: Boolean,
    onSelectRepo: (UnifiedLaunchRepoUi) -> Unit,
    onSelectAgent: (String) -> Unit,
    onSelectHost: (LaunchHostUi) -> Unit,
) {
    val hosts = targets?.hosts.orEmpty()
    val repos = targets?.repos.orEmpty()
    val selectedHost = hosts.firstOrNull { it.hostId == selectedHostId }
        ?: hosts.firstOrNull { it.isSelf }
        ?: hosts.firstOrNull()
    val agents: List<LaunchAgentUi> = selectedHost?.agents?.takeIf { it.isNotEmpty() }
        ?: fallbackAgents.map {
            LaunchAgentUi(
                id = it.id,
                name = it.label,
                running = false,
                isDefault = false,
                remoteHostId = it.remoteHostId,
                remoteHostName = it.remoteHostName,
                remoteAgentId = it.remoteAgentId,
            )
        }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 20.dp, vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (repos.isNotEmpty()) {
            Text(
                text = "Projects",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                repos.take(10).forEach { repo ->
                    val hostHint = if (targets?.hasMultipleHosts == true) {
                        " · ${repo.locations.take(2).joinToString(", ") { it.hostName }}"
                    } else {
                        ""
                    }
                    FilterChip(
                        selected = selectedRepoKey == repo.key,
                        enabled = enabled,
                        onClick = { onSelectRepo(repo) },
                        label = { Text("${repo.name}$hostHint") },
                    )
                }
            }
        }

        if (agents.size > 1) {
            Text(
                text = "Agent",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                agents.forEach { agent ->
                    FilterChip(
                        selected = selectedAgentId == agent.id,
                        enabled = enabled,
                        onClick = { onSelectAgent(agent.id) },
                        label = { Text(formatAgentChipLabel(agent.name, agent.remoteHostName)) },
                    )
                }
            }
        }

        if (hosts.size > 1) {
            Text(
                text = "Host",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                hosts.forEach { host ->
                    val suffix = when {
                        host.isSelf -> " (this)"
                        !host.online && host.canWake -> " · Wake"
                        else -> ""
                    }
                    FilterChip(
                        selected = selectedHost?.hostId == host.hostId,
                        enabled = enabled,
                        onClick = { onSelectHost(host) },
                        leadingIcon = {
                            Surface(
                                shape = CircleShape,
                                color = if (host.online) Color(0xFF22C55E) else MaterialTheme.colorScheme.outline,
                                modifier = Modifier.size(7.dp),
                            ) {}
                        },

                        label = { Text("${host.hostName}$suffix") },
                    )
                }
            }
        }
    }
}
internal suspend fun executeSmartLaunchFromSheet(
    state: RedstartUiState,
    vm: RedstartViewModel,
    targetHostId: String?,
    targetAgentId: String?,
    targetCwd: String,
    onCloseDrawer: () -> Unit,
): Result<FleetLaunchResultUi> =
    UnifiedMenuApi.launchSession(state.url, state.token, targetHostId, targetAgentId, targetCwd)
        .onSuccess { res ->
            onCloseDrawer()
            if (res.waking) {
                vm.showBannerNotice("Sent Wake-on-LAN to ${res.hostName}. Retry once online.")
            } else if (!res.sessionId.isNullOrBlank()) {
                val jumped = vm.fleet.jumpToHostSession(
                    hostId = res.hostId,
                    hostWsUrl = res.hostWsUrl,
                    hostWebUrl = res.hostWebUrl,
                    isSelf = res.isSelf,
                    sessionId = res.sessionId,
                    agentId = res.agentId,
                )
                if (!jumped) vm.openHostManager()
            }
        }

@Suppress("LongParameterList")
internal fun handleSmartLaunchOrFallback(
    isSelfTarget: Boolean,
    worktreeMode: Boolean,
    selectedHost: LaunchHostUi?,
    selectedAgentId: String?,
    activeAgentId: String?,
    customCwd: String,
    onSmartLaunch: (suspend (hostId: String?, agentId: String?, cwd: String) -> Result<FleetLaunchResultUi>)?,
    sheetScope: CoroutineScope,
    onSetBusy: (Boolean) -> Unit,
    onSetError: (String?) -> Unit,
    onDismiss: () -> Unit,
): Boolean {
    if (onSmartLaunch == null) return false
    val switchingLocalAgent = !selectedAgentId.isNullOrBlank() && selectedAgentId != activeAgentId
    if (isSelfTarget && (worktreeMode || !switchingLocalAgent)) return false
    onSetBusy(true)
    onSetError(null)
    sheetScope.launch {
        val res = onSmartLaunch(if (isSelfTarget) null else selectedHost?.hostId, selectedAgentId, customCwd.trim())
        onSetBusy(false)
        res.onSuccess { onDismiss() }
            .onFailure { onSetError(it.message ?: "Failed to launch session") }
    }
    return true
}

internal fun resolveAutoBaseRefUpdate(
    info: WorktreeListResultUi?,
    currentBase: String,
    lastAutoBase: String,
): Pair<String, String> = when {
    info?.isRepo == true -> {
        val nextDefault = info.defaultBaseRef.orEmpty().trim()
        if (currentBase.isBlank() || currentBase.trim() == lastAutoBase) {
            nextDefault to nextDefault
        } else {
            currentBase to lastAutoBase
        }
    }
    info != null && currentBase.trim() == lastAutoBase -> "" to ""
    else -> currentBase to lastAutoBase
}

@Suppress("LongParameterList")
internal fun submitNewSessionOrWorktree(
    worktreeMode: Boolean,
    onCreateWorktree: (suspend (repoCwd: String, branch: String?, baseRef: String?, targetAgentId: String?) -> Result<WorktreeInfoUi>)?,
    customCwd: String,
    branchInput: String,
    baseRefInput: String,
    selectedAgentId: String?,
    sheetScope: CoroutineScope,
    onStartInCwd: (String) -> Unit,
    onDismiss: () -> Unit,
    onSetBusy: (Boolean) -> Unit,
    onSetError: (String?) -> Unit,
) {
    if (worktreeMode && onCreateWorktree != null) {
        onSetBusy(true)
        onSetError(null)
        sheetScope.launch {
            val res = onCreateWorktree(customCwd.trim(), branchInput.trim(), baseRefInput.trim(), selectedAgentId)
            onSetBusy(false)
            res.onSuccess { onDismiss() }
                .onFailure { onSetError(it.message ?: "Failed to create worktree") }
        }
    } else {
        onStartInCwd(customCwd.trim())
        onDismiss()
    }
}

internal fun resolveRepoHostSelection(
    repo: UnifiedLaunchRepoUi,
    preferredAgentId: String?,
    currentHostId: String?,
    currentCwd: String,
    currentWorktree: Boolean,
): Triple<String?, String, Boolean> {
    val best = UnifiedMenuLogic.pickRecommendedHost(repo, preferredAgentId)
        ?: return Triple(currentHostId, currentCwd, currentWorktree)
    return Triple(best.hostId, best.path, if (best.isSelf) currentWorktree else false)
}

internal fun resolveHostOverrideSelection(
    host: LaunchHostUi,
    targets: LaunchTargetsSnapshotUi?,
    selectedRepoKey: String?,
    currentCwd: String,
): String {
    val activeRepo = targets?.repos?.firstOrNull { it.key == selectedRepoKey }
    val loc = activeRepo?.locations?.firstOrNull { it.hostId == host.hostId }
    return loc?.path ?: host.defaultCwd?.takeIf { !host.isSelf && it.isNotBlank() } ?: currentCwd
}

@Composable
@Suppress("LongParameterList")
internal fun NewSessionSelfHostSections(
    currentCwd: String,
    customCwd: String,
    knownCwds: List<String>,
    dirListing: DirectoryListUi?,
    isBrowsing: Boolean,
    worktreeMode: Boolean,
    hasCreateWorktree: Boolean,
    branchInput: String,
    baseRefInput: String,
    repoInfo: WorktreeListResultUi?,
    worktreeError: String?,
    isBusy: Boolean,
    onToggleWorktree: (Boolean) -> Unit,
    onBranchChange: (String) -> Unit,
    onBaseRefChange: (String) -> Unit,
    onSelectCwd: (String) -> Unit,
    onStartRecentCwd: (String) -> Unit,
) {
    if (hasCreateWorktree) {
        WorktreeOptionSection(
            worktreeMode = worktreeMode,
            enabled = !isBusy,
            onToggle = onToggleWorktree,
            branchInput = branchInput,
            onBranchChange = onBranchChange,
            baseRefInput = baseRefInput,
            onBaseRefChange = onBaseRefChange,
            repoInfo = repoInfo,
            errorMessage = worktreeError,
            isSubmitting = isBusy,
        )
    }
    DirectoryBrowserCard(
        customCwd = customCwd,
        dirListing = dirListing,
        isBrowsing = isBrowsing,
        onSelectCwd = { if (!isBusy) onSelectCwd(it) },
    )
    if (knownCwds.isNotEmpty()) {
        RecentDirectoriesSection(
            selectedCwd = if (worktreeMode) customCwd else currentCwd,
            knownCwds = knownCwds,
            enabled = !isBusy,
            onSelectCwd = onStartRecentCwd,
        )
    }
}

@Suppress("LongParameterList")
internal suspend fun createWorktreeForSelectedAgent(
    state: RedstartUiState,
    vm: RedstartViewModel,
    repoCwd: String,
    branch: String?,
    baseRef: String?,
    targetAgentId: String?,
    onCloseDrawer: () -> Unit,
): Result<WorktreeInfoUi> {
    val switchingAgent = !targetAgentId.isNullOrBlank() && targetAgentId != state.activeAgentId
    val customStarter: (suspend (String) -> Result<Unit>)? = if (switchingAgent) {
        { wtPath ->
            executeSmartLaunchFromSheet(state, vm, null, targetAgentId, wtPath, onCloseDrawer).map { }
        }
    } else {
        null
    }
    return vm.worktrees.createAndStartSession(repoCwd, branch, baseRef, customStarter).also { res ->
        if (res.isSuccess) onCloseDrawer()
    }
}

internal fun resolveSelectedLaunchHost(
    targets: LaunchTargetsSnapshotUi?,
    selectedHostId: String?,
): LaunchHostUi? = targets?.hosts?.firstOrNull { it.hostId == selectedHostId }
    ?: targets?.hosts?.firstOrNull { it.isSelf }

internal fun isSelfLaunchHost(host: LaunchHostUi?): Boolean = host == null || host.isSelf

@Composable
@Suppress("LongParameterList")
internal fun NewSessionSheetEffects(
    customCwd: String,
    isSelfTarget: Boolean,
    worktreeMode: Boolean,
    baseRefInput: String,
    lastAutoBaseRef: String,
    onLoadLaunchTargets: (suspend () -> LaunchTargetsSnapshotUi?)?,
    onBrowseDirs: suspend (String) -> DirectoryListUi?,
    onProbeWorktrees: (suspend (String) -> WorktreeListResultUi?)?,
    onTargetsLoaded: (LaunchTargetsSnapshotUi) -> Unit,
    onBrowsingChanged: (Boolean) -> Unit,
    onDirListingLoaded: (DirectoryListUi?) -> Unit,
    onRepoProbed: (WorktreeListResultUi?, String, String) -> Unit,
) {
    LaunchedEffect(Unit) {
        onLoadLaunchTargets?.invoke()?.let(onTargetsLoaded)
    }
    LaunchedEffect(customCwd, isSelfTarget) {
        if (!isSelfTarget) return@LaunchedEffect
        delay(140)
        onBrowsingChanged(true)
        onDirListingLoaded(onBrowseDirs(customCwd))
        onBrowsingChanged(false)
    }
    LaunchedEffect(customCwd, worktreeMode, isSelfTarget) {
        if (!isSelfTarget || !worktreeMode || onProbeWorktrees == null) return@LaunchedEffect
        delay(160)
        val info = onProbeWorktrees(customCwd)
        val (nextBase, nextAuto) = resolveAutoBaseRefUpdate(info, baseRefInput, lastAutoBaseRef)
        onRepoProbed(info, nextBase, nextAuto)
    }
}

@Composable
@Suppress("LongParameterList")
internal fun NewSessionSheetBody(
    currentCwd: String,
    customCwd: String,
    knownCwds: List<String>,
    launchTargets: LaunchTargetsSnapshotUi?,
    availableAgents: List<ServerAgentInfo>,
    selectedHostId: String?,
    selectedAgentId: String?,
    selectedRepoKey: String?,
    isSelfTarget: Boolean,
    dirListing: DirectoryListUi?,
    isBrowsing: Boolean,
    worktreeMode: Boolean,
    hasCreateWorktree: Boolean,
    branchInput: String,
    baseRefInput: String,
    repoInfo: WorktreeListResultUi?,
    worktreeError: String?,
    isBusy: Boolean,
    onCwdChange: (String) -> Unit,
    onSelectRepo: (UnifiedLaunchRepoUi) -> Unit,
    onSelectAgent: (String) -> Unit,
    onSelectHost: (LaunchHostUi) -> Unit,
    onToggleWorktree: (Boolean) -> Unit,
    onBranchChange: (String) -> Unit,
    onBaseRefChange: (String) -> Unit,
    onSubmitCwd: (String) -> Unit,
    onStartRecentCwd: (String) -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(bottom = 24.dp),
    ) {
        Text(
            text = "New Session",
            style = MaterialTheme.typography.titleMedium,
            modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
        )
        SmartLaunchSection(
            targets = launchTargets,
            fallbackAgents = availableAgents,
            selectedHostId = selectedHostId,
            selectedAgentId = selectedAgentId,
            selectedRepoKey = selectedRepoKey,
            enabled = !isBusy,
            onSelectRepo = onSelectRepo,
            onSelectAgent = onSelectAgent,
            onSelectHost = onSelectHost,
        )
        NewSessionPathInputRow(
            customCwd = customCwd,
            onCwdChange = onCwdChange,
            worktreeMode = worktreeMode && isSelfTarget,
            isSubmitting = isBusy,
            onSubmit = { onSubmitCwd(customCwd) },
        )
        val showTopError = !worktreeError.isNullOrBlank() && (!worktreeMode || !isSelfTarget)
        if (showTopError) {
            Text(
                text = worktreeError.orEmpty(),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp),
            )
        }
        if (isSelfTarget) {
            NewSessionSelfHostSections(
                currentCwd = currentCwd,
                customCwd = customCwd,
                knownCwds = knownCwds,
                dirListing = dirListing,
                isBrowsing = isBrowsing,
                worktreeMode = worktreeMode,
                hasCreateWorktree = hasCreateWorktree,
                branchInput = branchInput,
                baseRefInput = baseRefInput,
                repoInfo = repoInfo,
                worktreeError = worktreeError,
                isBusy = isBusy,
                onToggleWorktree = onToggleWorktree,
                onBranchChange = onBranchChange,
                onBaseRefChange = onBaseRefChange,
                onSelectCwd = onCwdChange,
                onStartRecentCwd = onStartRecentCwd,
            )
        }
    }
}
