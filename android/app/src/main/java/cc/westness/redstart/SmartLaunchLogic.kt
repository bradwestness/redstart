package cc.westness.redstart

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
    }.distinct()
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
    if (hostAgents.isNotEmpty()) {
        return when {
            !selectedAgentId.isNullOrBlank() && hostAgents.any { it.id == selectedAgentId } -> selectedAgentId
            else -> hostAgents.firstOrNull { it.id == activeAgentId }?.id
                ?: hostAgents.firstOrNull { it.isDefault }?.id
                ?: hostAgents.firstOrNull()?.id
        }
    }
    if (selectedHost != null && !selectedHost.isSelf) return null
    val fallbackMatch = !selectedAgentId.isNullOrBlank() &&
        (fallbackAgents.isEmpty() || fallbackAgents.any { it.id == selectedAgentId })
    return if (fallbackMatch) {
        selectedAgentId
    } else {
        fallbackAgents.firstOrNull { it.id == activeAgentId }?.id
            ?: fallbackAgents.firstOrNull()?.id
            ?: activeAgentId
    }
}
