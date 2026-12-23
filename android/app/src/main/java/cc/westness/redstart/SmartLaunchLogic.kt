package cc.westness.redstart

import uniffi.redstart_core.coreReconcileSelectedAgentId
import uniffi.redstart_core.coreResolveAutoBaseRefUpdate

internal fun resolveSelectedLaunchHost(
    targets: LaunchTargetsSnapshotUi?,
    selectedHostId: String?,
): LaunchHostUi? = targets?.hosts?.firstOrNull { it.hostId == selectedHostId }
    ?: targets?.hosts?.firstOrNull { it.isSelf }

internal fun isSelfLaunchHost(host: LaunchHostUi?): Boolean = host == null || host.isSelf

internal fun resolveAutoBaseRefUpdate(
    info: WorktreeListResultUi?,
    currentBase: String,
    lastAutoBase: String,
): Pair<String, String> {
    val res = coreResolveAutoBaseRefUpdate(
        hasInfo = info != null,
        isRepo = info?.isRepo == true,
        defaultBaseRef = info?.defaultBaseRef,
        currentBase = currentBase,
        lastAutoBase = lastAutoBase,
    )
    return res.baseRef to res.lastAutoBase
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
    selfCwd: String,
): String {
    val activeRepo = targets?.repos?.firstOrNull { it.key == selectedRepoKey }
    val loc = activeRepo?.locations?.firstOrNull { it.hostId == host.hostId }
    return when {
        loc != null -> loc.path
        host.isSelf -> selfCwd
        else -> host.defaultCwd.orEmpty()
    }
}

internal fun collectRecentDirectoriesForHost(
    isSelfTarget: Boolean,
    selectedHost: LaunchHostUi?,
    targets: LaunchTargetsSnapshotUi?,
    selfKnownCwds: List<String>,
): List<String> {
    if (isSelfTarget || selectedHost == null) return selfKnownCwds
    return buildList {
        selectedHost.defaultCwd?.takeIf { it.isNotBlank() }?.let(::add)
        targets?.repos.orEmpty()
            .flatMap { it.locations }
            .filter { it.hostId == selectedHost.hostId && it.path.isNotBlank() }
            .map { it.path }
            .forEach(::add)
    }.distinctBy(HostProfileStore::canonicalCwdKey)
}

internal fun resolveLaunchAgentsForHost(
    selectedHost: LaunchHostUi?,
    fallbackAgents: List<ServerAgentInfo>,
): List<LaunchAgentUi> = selectedHost?.agents?.takeIf { it.isNotEmpty() }
    ?: if (isSelfLaunchHost(selectedHost)) {
        fallbackAgents.map {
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
    } else {
        emptyList()
    }

internal fun reconcileSelectedAgentId(
    selectedAgentId: String?,
    selectedHost: LaunchHostUi?,
    activeAgentId: String?,
    fallbackAgents: List<ServerAgentInfo> = emptyList(),
): String? {
    val hostAgents = selectedHost?.agents.orEmpty()
    return coreReconcileSelectedAgentId(
        selectedAgentId = selectedAgentId,
        hostAgentIds = hostAgents.map { it.id },
        hostDefaultAgentId = hostAgents.firstOrNull { it.isDefault }?.id,
        isRemoteHost = selectedHost != null && !selectedHost.isSelf,
        activeAgentId = activeAgentId,
        fallbackAgentIds = fallbackAgents.map { it.id },
    )
}
