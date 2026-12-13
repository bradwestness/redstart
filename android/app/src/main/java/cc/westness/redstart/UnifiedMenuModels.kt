package cc.westness.redstart

enum class UnifiedFilterTab(val wireValue: String) {
    LIVE("live"),
    ALL("recent"),
    PINNED("pinned"),
    ;

    companion object {
        fun fromStored(raw: String?): UnifiedFilterTab = when (raw?.trim()?.lowercase()) {
            "recent", "all" -> ALL
            "pinned" -> PINNED
            else -> LIVE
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
    val tab: UnifiedFilterTab = UnifiedFilterTab.LIVE,
    val hostId: String? = null,
    val agentId: String? = null,
    val includeArchived: Boolean = false,
) {
    val advancedCount: Int
        get() = listOfNotNull(hostId, agentId).size + if (includeArchived) 1 else 0
}

internal data class UnifiedSessionPartition(
    val showDividers: Boolean,
    val live: List<UnifiedSessionUi>,
    val recent: List<UnifiedSessionUi>,
)

internal object UnifiedMenuLogic {
    fun sortSessions(sessions: List<UnifiedSessionUi>): List<UnifiedSessionUi> =
        sessions.sortedWith(
            compareByDescending<UnifiedSessionUi> { it.liveRank }
                .thenByDescending { it.pinned }
                .thenByDescending { it.updatedAt }
                .thenBy { it.sessionId },
        )

    fun partitionLiveAndRecent(
        sessions: List<UnifiedSessionUi>,
        tab: UnifiedFilterTab,
    ): UnifiedSessionPartition {
        val (live, recent) = sessions.partition { it.isLive }
        return UnifiedSessionPartition(
            showDividers = tab == UnifiedFilterTab.ALL && live.isNotEmpty() && recent.isNotEmpty(),
            live = live,
            recent = recent,
        )
    }

    fun emptyListMessage(searchQuery: String, activeTab: UnifiedFilterTab): String = when {
        searchQuery.isNotBlank() && activeTab == UnifiedFilterTab.LIVE -> "No matching live sessions."
        searchQuery.isNotBlank() && activeTab == UnifiedFilterTab.PINNED -> "No matching pinned sessions."
        searchQuery.isNotBlank() -> "No matching sessions."
        activeTab == UnifiedFilterTab.LIVE -> "No live sessions."
        activeTab == UnifiedFilterTab.PINNED -> "No pinned sessions."
        else -> "No sessions yet."
    }

    fun filterSessions(
        sessions: List<UnifiedSessionUi>,
        filters: UnifiedFilterState,
        query: String,
        searchSnippets: Map<String, String> = emptyMap(),
    ): List<UnifiedSessionUi> {
        val q = query.trim().lowercase()
        val filtered = sessions.filter { item ->
            val archivedOk = filters.includeArchived || !item.archived
            val tabOk = when (filters.tab) {
                UnifiedFilterTab.ALL -> true
                UnifiedFilterTab.LIVE -> item.isLive
                UnifiedFilterTab.PINNED -> item.pinned
            }
            val hostOk = filters.hostId == null || item.hostId == filters.hostId
            val agentOk = filters.agentId == null || item.agentId == filters.agentId
            val snippetMatch = q.isNotEmpty() && item.isSelf && !searchSnippets[item.sessionId].isNullOrBlank()
            val queryOk = q.isEmpty() || snippetMatch || listOfNotNull(
                item.title,
                item.cwd,
                item.hostName,
                item.agentLabel,
                item.agentId,
                item.sessionId,
            ).any { it.lowercase().contains(q) }
            archivedOk && tabOk && hostOk && agentOk && queryOk
        }
        return sortSessions(filtered)
    }

    fun filterDrawerRemoteSearchHits(
        fleetState: FleetUiState,
        query: String,
        filters: UnifiedFilterState,
        selfHostId: String?,
    ): List<FleetSearchHitUi> {
        if (filters.tab != UnifiedFilterTab.ALL || query.trim().length < 2) return emptyList()
        if (filters.hostId != null && filters.hostId == selfHostId) return emptyList()
        return fleetState.remoteSearchHitsFor(query).filter { hit ->
            (filters.hostId == null || hit.hostId == filters.hostId) &&
                (filters.agentId == null || hit.agentId == filters.agentId)
        }
    }

    fun pickRecommendedHost(
        repo: UnifiedLaunchRepoUi,
        preferredAgentId: String?,
    ): RepoHostLocationUi? = repo.locations.maxByOrNull { loc ->
        val agentBonus = if (!preferredAgentId.isNullOrBlank() && preferredAgentId in loc.agents) 25 else 0
        loc.score + agentBonus
    }

    fun folderName(cwd: String?): String {
        val clean = cwd?.trim()?.trimEnd('/', '\\').orEmpty()
        if (clean.isEmpty()) return ""
        return clean.split('/', '\\').lastOrNull { it.isNotBlank() } ?: clean
    }

    fun formatRowMetaLine(
        item: UnifiedSessionUi,
        showHostTag: Boolean,
        showAgentTag: Boolean,
    ): String = buildList {
        if (showAgentTag && item.agentLabel.isNotBlank()) add(item.agentLabel)
        if (showHostTag && item.hostName.isNotBlank()) add(item.hostName)
        folderName(item.cwd).takeIf { it.isNotBlank() }?.let(::add)
        formatShortAge(item.updatedAt).takeIf { it.isNotBlank() }?.let(::add)
    }.joinToString(" · ")

    private val RawUuidRegex = Regex(
        "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
        RegexOption.IGNORE_CASE,
    )

    fun formatDisplayTitle(title: String?, cwd: String?, sessionId: String): String {
        val clean = title?.trim().orEmpty()
        if (clean.isNotEmpty() && !RawUuidRegex.matches(clean)) return clean
        val folder = folderName(cwd)
        if (folder.isNotEmpty()) return folder
        val sid = sessionId.trim()
        if (sid.isNotEmpty() && !RawUuidRegex.matches(sid)) return sid
        return "Untitled session"
    }

    fun formatShortAge(epochSecs: Long, nowMs: Long = System.currentTimeMillis()): String {
        if (epochSecs <= 0L) return ""
        val diff = ((nowMs / 1000L) - epochSecs).coerceAtLeast(0L)
        return when {
            diff < 60L -> "now"
            diff < 3600L -> "${diff / 60L}m"
            diff < 86_400L -> "${diff / 3600L}h"
            else -> "${diff / 86_400L}d"
        }
    }
}
