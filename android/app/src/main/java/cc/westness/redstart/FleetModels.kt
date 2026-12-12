package cc.westness.redstart

enum class FleetTab(val label: String) {
    INBOX("Inbox"),
    HEALTH("Health"),
    SCHEDULES("Schedules"),
    SEARCH("Search"),
}

data class FleetAttentionItemUi(
    val hostId: String,
    val hostName: String,
    val hostWebUrl: String,
    val hostWsUrl: String,
    val isSelf: Boolean,
    val item: AttentionItemUi,
) {
    val compositeKey: String get() = "$hostId:${item.id}"
    val hostAgentBadge: String
        get() = if (item.agentLabel.isNotBlank()) "$hostName · ${item.agentLabel}" else hostName
}

data class FleetHostHealthUi(
    val peerId: String,
    val hostId: String,
    val hostName: String,
    val webUrl: String,
    val wsUrl: String,
    val isSelf: Boolean,
    val online: Boolean,
    val latencyMs: Long? = null,
    val serverVersion: String? = null,
    val latestVersion: String? = null,
    val updateAvailable: Boolean = false,
    val canSelfUpdate: Boolean = false,
    val hostOs: String? = null,
    val cpuUsagePct: Double? = null,
    val memUsedMb: Long? = null,
    val memTotalMb: Long? = null,
    val gpuName: String? = null,
    val gpuMemUsedMb: Long? = null,
    val gpuMemTotalMb: Long? = null,
    val activeTurns: Int = 0,
    val installedAgents: List<String> = emptyList(),
    val runningAgents: List<String> = emptyList(),
    val canWake: Boolean = false,
    val macAddress: String? = null,
    val error: String? = null,
)

data class FleetScheduleItemUi(
    val hostId: String,
    val hostName: String,
    val hostWebUrl: String,
    val isSelf: Boolean,
    val task: ScheduledTaskUi,
) {
    val compositeKey: String get() = "$hostId:${task.id}"
    val hostAgentBadge: String
        get() = "$hostName · ${task.agentId?.takeIf { it.isNotBlank() } ?: "default"}"
}

data class FleetSearchHitUi(
    val hostId: String,
    val hostName: String,
    val hostWebUrl: String,
    val hostWsUrl: String,
    val isSelf: Boolean,
    val sessionId: String,
    val agentId: String? = null,
    val sessionTitle: String? = null,
    val cwd: String? = null,
    val snippet: String,
    val fromLocalIndex: Boolean = false,
) {
    val compositeKey: String get() = "$hostId:$sessionId"
}

data class FleetPeerUi(
    val id: String,
    val name: String,
    val webUrl: String,
    val wsUrl: String,
    val hostId: String? = null,
    val tailnetDnsName: String? = null,
    val hasToken: Boolean = false,
    val macAddress: String? = null,
    val wolBroadcast: String? = null,
    val canWake: Boolean = false,
    val enabled: Boolean = true,
    val source: String = "manual",
    val role: String? = null,
    val tailscaleTags: List<String> = emptyList(),
) {
    val isTailscaleMesh: Boolean get() = source == "tailscale_mesh"
}

data class LocalFleetSearchHit(
    val hostId: String,
    val sessionId: String,
    val snippet: String,
    val title: String? = null,
    val cwd: String? = null,
)

data class FleetUiState(
    val isOpen: Boolean = false,
    val activeTab: FleetTab = FleetTab.INBOX,
    val loading: Boolean = false,
    val feedback: String? = null,
    val inboxItems: List<FleetAttentionItemUi> = emptyList(),
    val inboxBusyKeys: Set<String> = emptySet(),
    val inboxHostCount: Int = 0,
    val inboxReachableHosts: Int = 0,
    val healthHosts: List<FleetHostHealthUi> = emptyList(),
    val wakingHostIds: Set<String> = emptySet(),
    val updatingHostIds: Set<String> = emptySet(),
    val trustedPeers: List<FleetPeerUi> = emptyList(),
    val schedules: List<FleetScheduleItemUi> = emptyList(),
    val searchQuery: String = "",
    val searchLoading: Boolean = false,
    val searchResultsQuery: String = "",
    val searchHits: List<FleetSearchHitUi> = emptyList(),
    val searchHostCount: Int = 0,
    val syncing: Boolean = false,
) {
    val inboxTotalCount: Int get() = inboxItems.size
    val outdatedHostCount: Int get() = healthHosts.count { it.online && it.updateAvailable }

    fun withClearedSearch(query: String): FleetUiState = copy(
        searchQuery = query,
        loading = if (activeTab == FleetTab.SEARCH) false else loading,
        searchLoading = false,
        searchResultsQuery = "",
        searchHits = emptyList(),
        searchHostCount = 0,
    )

    fun withPendingSearch(query: String): FleetUiState {
        val stale = searchResultsQuery != query.trim()
        return copy(
            searchQuery = query,
            loading = if (activeTab == FleetTab.SEARCH) true else loading,
            searchLoading = true,
            searchResultsQuery = if (stale) "" else searchResultsQuery,
            searchHits = if (stale) emptyList() else searchHits,
            searchHostCount = if (stale) 0 else searchHostCount,
        )
    }

    fun withSearchResults(trimmedQuery: String, hits: List<FleetSearchHitUi>, hostCount: Int): FleetUiState = copy(
        loading = if (activeTab == FleetTab.SEARCH) false else loading,
        searchLoading = false,
        searchResultsQuery = trimmedQuery,
        searchHits = hits,
        searchHostCount = hostCount,
    )

    fun remoteSearchHitsFor(query: String): List<FleetSearchHitUi> =
        if (searchResultsQuery == query.trim()) searchHits.filter { !it.isSelf } else emptyList()

    fun isSearchingFor(query: String): Boolean {
        val trimmed = query.trim()
        return trimmed.length >= 2 && (searchLoading || searchResultsQuery != trimmed)
    }
}
