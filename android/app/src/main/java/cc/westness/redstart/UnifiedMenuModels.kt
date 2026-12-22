package cc.westness.redstart

import uniffi.redstart_core.CoreLaunchRepoLocationInput
import uniffi.redstart_core.CoreUnifiedFilterState
import uniffi.redstart_core.CoreUnifiedFilterTab
import uniffi.redstart_core.CoreUnifiedMenuSessionInput
import uniffi.redstart_core.coreFilterAndSortUnifiedSessions
import uniffi.redstart_core.corePickRecommendedHostIndex
import uniffi.redstart_core.coreUnifiedEmptyListMessage
import uniffi.redstart_core.coreUnifiedFolderName
import uniffi.redstart_core.coreUnifiedFormatDisplayTitle
import uniffi.redstart_core.coreUnifiedFormatRowMetaLine
import uniffi.redstart_core.coreUnifiedFormatShortAge

enum class UnifiedFilterTab(val wireValue: String) {
    RECENT("recent"),
    ALL("all"),
    PINNED("pinned"),
    ;

    companion object {
        fun fromStored(raw: String?): UnifiedFilterTab = when (raw?.trim()?.lowercase()) {
            "all" -> ALL
            "pinned" -> PINNED
            else -> RECENT
        }
    }
}

internal data class UnifiedSessionUi(
    val hostId: String,
    val hostName: String,
    val hostWebUrl: String,
    val hostWsUrl: String,
    val isSelf: Boolean,
    val agentId: String,
    val agentLabel: String,
    val sessionId: String,
    val title: String?,
    val cwd: String?,
    val updatedAt: Long,
    val pinned: Boolean,
    val archived: Boolean,
    val activeTurnLabel: String?,
    val liveState: String?,
) {
    /** 3-tier live rank: 2 = active turn, 1 = live local/external process, 0 = idle. */
    val liveRank: Int
        get() = when {
            !activeTurnLabel.isNullOrBlank() || liveState == "active_turn" -> 2
            liveState == "live_local" || liveState == "live_external" -> 1
            else -> 0
        }

    val isLive: Boolean
        get() = liveRank > 0
}

internal data class FleetSessionHostUi(
    val hostId: String,
    val hostName: String,
    val isSelf: Boolean,
    val reachable: Boolean,
)

internal data class FleetSessionAgentUi(
    val id: String,
    val label: String,
)

internal data class FleetSessionHostErrorUi(
    val hostId: String,
    val hostName: String,
    val error: String,
)

internal data class FleetSessionsSnapshotUi(
    val selfHostId: String,
    val selfHostName: String,
    val hasMultipleHosts: Boolean,
    val hosts: List<FleetSessionHostUi>,
    val agents: List<FleetSessionAgentUi>,
    val sessions: List<UnifiedSessionUi>,
    val errors: List<FleetSessionHostErrorUi> = emptyList(),
    val catalogRev: Long = 0L,
)

internal data class LaunchAgentUi(
    val id: String,
    val name: String,
    val running: Boolean,
    val isDefault: Boolean,
    val remoteHostId: String? = null,
    val remoteHostName: String? = null,
    val remoteAgentId: String? = null,
)

internal data class LaunchHostUi(
    val hostId: String,
    val hostName: String,
    val isSelf: Boolean,
    val role: String,
    val online: Boolean,
    val canWake: Boolean,
    val webUrl: String,
    val wsUrl: String,
    val defaultCwd: String?,
    val agents: List<LaunchAgentUi>,
)

internal data class RepoHostLocationUi(
    val hostId: String,
    val hostName: String,
    val isSelf: Boolean,
    val path: String,
    val branch: String?,
    val online: Boolean,
    val canWake: Boolean,
    val score: Int,
    val agents: List<String>,
)

internal data class UnifiedLaunchRepoUi(
    val key: String,
    val name: String,
    val gitRemoteUrl: String?,
    val recommendedHostId: String,
    val locations: List<RepoHostLocationUi>,
)

internal data class LaunchTargetsSnapshotUi(
    val selfHostId: String,
    val selfHostName: String,
    val hasMultipleHosts: Boolean,
    val hosts: List<LaunchHostUi>,
    val repos: List<UnifiedLaunchRepoUi>,
)

internal data class FleetLaunchResultUi(
    val isSelf: Boolean,
    val hostId: String,
    val hostName: String,
    val hostWebUrl: String,
    val hostWsUrl: String,
    val agentId: String,
    val sessionId: String?,
    val cwd: String,
    val waking: Boolean,
)

internal data class UnifiedFilterState(
    val tab: UnifiedFilterTab = UnifiedFilterTab.RECENT,
    val hostId: String? = null,
    val agentId: String? = null,
    val includeArchived: Boolean = false,
) {
    val advancedCount: Int
        get() = listOfNotNull(
            hostId?.takeIf { it.isNotBlank() },
            agentId?.takeIf { it.isNotBlank() },
        ).size + if (includeArchived) 1 else 0
}

internal data class UnifiedSessionPartition(
    val showDividers: Boolean,
    val live: List<UnifiedSessionUi>,
    val recent: List<UnifiedSessionUi>,
)

private fun UnifiedFilterTab.toCore(): CoreUnifiedFilterTab = when (this) {
    UnifiedFilterTab.RECENT -> CoreUnifiedFilterTab.RECENT
    UnifiedFilterTab.ALL -> CoreUnifiedFilterTab.ALL
    UnifiedFilterTab.PINNED -> CoreUnifiedFilterTab.PINNED
}

private fun UnifiedSessionUi.toCoreInput(): CoreUnifiedMenuSessionInput = CoreUnifiedMenuSessionInput(
    hostId = hostId,
    hostName = hostName,
    isSelf = isSelf,
    agentId = agentId,
    agentLabel = agentLabel,
    sessionId = sessionId,
    title = title,
    cwd = cwd,
    updatedAt = updatedAt,
    pinned = pinned,
    archived = archived,
    hasActiveTurn = !activeTurnLabel.isNullOrBlank(),
    liveState = liveState,
)

internal object UnifiedMenuLogic {
    fun sortSessions(sessions: List<UnifiedSessionUi>): List<UnifiedSessionUi> {
        if (sessions.size <= 1) return sessions
        val order = coreFilterAndSortUnifiedSessions(
            sessions = sessions.map(UnifiedSessionUi::toCoreInput),
            filters = CoreUnifiedFilterState(
                tab = CoreUnifiedFilterTab.ALL,
                hostId = null,
                agentId = null,
                includeArchived = true,
                activeSessionId = null,
                activeAgentId = null,
                recentLimit = null,
            ),
            query = "",
            searchSnippetSessionIds = emptyList(),
        )
        return order.map { sessions[it.toInt()] }
    }

    fun partitionLiveAndRecent(
        sessions: List<UnifiedSessionUi>,
        tab: UnifiedFilterTab,
    ): UnifiedSessionPartition {
        val (live, recent) = sessions.partition { it.isLive }
        return UnifiedSessionPartition(
            showDividers = (tab == UnifiedFilterTab.RECENT || tab == UnifiedFilterTab.ALL) &&
                live.isNotEmpty() && recent.isNotEmpty(),
            live = live,
            recent = recent,
        )
    }

    fun emptyListMessage(searchQuery: String, activeTab: UnifiedFilterTab): String =
        coreUnifiedEmptyListMessage(searchQuery, activeTab.toCore())

    @Suppress("LongParameterList")
    fun filterSessions(
        sessions: List<UnifiedSessionUi>,
        filters: UnifiedFilterState,
        query: String,
        searchSnippets: Map<String, String> = emptyMap(),
        activeSessionId: String? = null,
        activeAgentId: String? = null,
        recentLimit: Int? = null,
    ): List<UnifiedSessionUi> {
        if (sessions.isEmpty()) return emptyList()
        val snippetIds = searchSnippets.entries.mapNotNull { (k, v) -> k.takeIf { v.isNotBlank() } }
        val order = coreFilterAndSortUnifiedSessions(
            sessions = sessions.map(UnifiedSessionUi::toCoreInput),
            filters = CoreUnifiedFilterState(
                tab = filters.tab.toCore(),
                hostId = filters.hostId,
                agentId = filters.agentId,
                includeArchived = filters.includeArchived,
                activeSessionId = activeSessionId,
                activeAgentId = activeAgentId,
                recentLimit = recentLimit?.coerceAtLeast(0)?.toUInt(),
            ),
            query = query,
            searchSnippetSessionIds = snippetIds,
        )
        return order.map { sessions[it.toInt()] }
    }

    fun filterDrawerRemoteSearchHits(
        fleetState: FleetUiState,
        query: String,
        filters: UnifiedFilterState,
        selfHostId: String?,
    ): List<FleetSearchHitUi> {
        if (filters.tab == UnifiedFilterTab.PINNED || query.trim().length < 2) return emptyList()
        if (filters.hostId != null && filters.hostId == selfHostId) return emptyList()
        return fleetState.remoteSearchHitsFor(query).filter { hit ->
            (filters.hostId == null || hit.hostId == filters.hostId) &&
                (filters.agentId == null || hit.agentId == filters.agentId)
        }
    }

    fun pickRecommendedHost(
        repo: UnifiedLaunchRepoUi,
        preferredAgentId: String?,
    ): RepoHostLocationUi? {
        if (repo.locations.isEmpty()) return null
        val idx = corePickRecommendedHostIndex(
            locations = repo.locations.map { CoreLaunchRepoLocationInput(it.hostId, it.score, it.agents) },
            preferredAgentId = preferredAgentId,
        )?.toInt() ?: return null
        return repo.locations.getOrNull(idx)
    }

    fun folderName(cwd: String?): String = coreUnifiedFolderName(cwd)

    fun formatRowMetaLine(
        item: UnifiedSessionUi,
        showHostTag: Boolean,
        showAgentTag: Boolean,
        nowMs: Long = System.currentTimeMillis(),
    ): String = coreUnifiedFormatRowMetaLine(
        agentLabel = item.agentLabel,
        hostName = item.hostName,
        cwd = item.cwd,
        updatedAt = item.updatedAt,
        nowMs = nowMs,
        showHostTag = showHostTag,
        showAgentTag = showAgentTag,
    )

    fun formatDisplayTitle(title: String?, cwd: String?, sessionId: String): String =
        coreUnifiedFormatDisplayTitle(title, cwd, sessionId)

    fun formatShortAge(epochSecs: Long, nowMs: Long = System.currentTimeMillis()): String =
        coreUnifiedFormatShortAge(epochSecs, nowMs)
}
