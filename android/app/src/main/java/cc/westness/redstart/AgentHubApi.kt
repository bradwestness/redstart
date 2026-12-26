package cc.westness.redstart

import uniffi.redstart_core.CoreAgentHubForkResult
import uniffi.redstart_core.CoreAgentHubNode
import uniffi.redstart_core.CoreAgentHubSnapshot
import uniffi.redstart_core.coreCancelAgentHubTarget
import uniffi.redstart_core.coreFetchAgentHub
import uniffi.redstart_core.coreForkAgentHubSession
import uniffi.redstart_core.coreRewindRetryAgentHubRun
import uniffi.redstart_core.coreSteerAgentHubSession
import uniffi.redstart_core.coreWakeAgentHubDag

internal const val AGENT_HUB_LOAD_ERROR = "Unable to load Agent Hub snapshot."

/**
 * Identity of the currently active Redstart host across both the client-side [SavedHostProfile.id]
 * and the server-reported `HostIdentity.host_id` (plus canonical WebSocket URL fallback).
 */
internal data class AgentHubSelfHostIdentity(
    val activeHostId: String,
    val activeServerHostId: String? = null,
    val activeWsUrl: String = "",
) {
    fun isSelfNode(
        nodeHostId: String?,
        nodeHostWsUrl: String? = null,
    ): Boolean {
        val hid = nodeHostId?.trim().orEmpty()
        if (hid.isEmpty() || hid.equals("self", ignoreCase = true) || hid.equals("local", ignoreCase = true)) {
            return true
        }
        val localId = activeHostId.trim()
        if (localId.isNotEmpty() && hid == localId) return true
        val serverId = activeServerHostId?.trim().orEmpty()
        if (serverId.isNotEmpty() && hid == serverId) return true
        val ws = nodeHostWsUrl?.trim().orEmpty()
        return activeWsUrl.isNotBlank() && ws.isNotEmpty() && ServerUrlResolver.isSameHostTarget(activeWsUrl, ws)
    }

    fun remoteHostIdFor(node: CoreAgentHubNode): String? {
        if (isSelfNode(node.hostId, node.hostWsUrl)) return null
        return node.hostId?.trim()?.takeIf { it.isNotEmpty() }
    }
}

internal fun resolveAgentHubSelfIdentity(state: RedstartUiState): AgentHubSelfHostIdentity {
    val activeServerId = state.serverHandshake?.hostId?.trim()?.takeIf { it.isNotEmpty() }
        ?: state.savedHosts.firstOrNull { it.id == state.activeHostId }
            ?.serverHostId?.trim()?.takeIf { it.isNotEmpty() }
    return AgentHubSelfHostIdentity(
        activeHostId = state.activeHostId,
        activeServerHostId = activeServerId,
        activeWsUrl = state.url,
    )
}

internal data class AgentHubSheetUiState(
    val filter: AgentHubFilterTab = AgentHubFilterTab.ALL,
    val scope: AgentHubScopeTab = AgentHubScopeTab.ALL,
    val snapshot: CoreAgentHubSnapshot? = null,
    val loading: Boolean = true,
    val busyNodeIds: Set<String> = emptySet(),
    val feedback: String? = null,
    val loadSeq: Int = 0,
    val navEpoch: Int = 0,
) {
    fun startReload(
        nextFilter: AgentHubFilterTab = filter,
        nextScope: AgentHubScopeTab = scope,
    ): Pair<AgentHubSheetUiState, Int> {
        val nextSeq = loadSeq + 1
        return copy(filter = nextFilter, scope = nextScope, loading = true, loadSeq = nextSeq) to nextSeq
    }

    fun applyReloadResult(seq: Int, fetched: CoreAgentHubSnapshot?): AgentHubSheetUiState {
        if (seq != loadSeq) return this
        val nextFeedback = when {
            fetched == null -> AGENT_HUB_LOAD_ERROR
            feedback == AGENT_HUB_LOAD_ERROR -> null
            else -> feedback
        }
        return copy(
            snapshot = fetched ?: snapshot,
            loading = false,
            feedback = nextFeedback,
        )
    }

    fun markNodeBusy(nodeId: String): AgentHubSheetUiState =
        copy(busyNodeIds = busyNodeIds + nodeId)

    fun clearNodeBusy(nodeId: String): AgentHubSheetUiState =
        copy(busyNodeIds = busyNodeIds - nodeId)

    fun bumpNavEpoch(): Pair<AgentHubSheetUiState, Int> {
        val nextEpoch = navEpoch + 1
        return copy(navEpoch = nextEpoch) to nextEpoch
    }

    fun invalidatePending(): AgentHubSheetUiState =
        copy(loadSeq = loadSeq + 1, navEpoch = navEpoch + 1, loading = false)
}

internal enum class AgentHubFilterTab(val apiKey: String, val label: String) {
    ALL("all", "All"),
    ACTIVE("active", "Live"),
    DAG("dag", "Tasks"),
    FORKS("forks", "Forks"),
}

internal enum class AgentHubScopeTab(val apiKey: String, val label: String) {
    ALL("all", "All Hosts"),
    LOCAL("local", "This Host"),
}

internal object AgentHubApi {
    fun fetchSnapshot(
        wsUrl: String,
        token: String?,
        filter: AgentHubFilterTab,
        cwd: String? = null,
        scope: AgentHubScopeTab = AgentHubScopeTab.ALL,
    ): CoreAgentHubSnapshot? = runCatching {
        coreFetchAgentHub(
            wsUrl = wsUrl.trim(),
            token = token?.takeIf { it.isNotBlank() },
            filter = filter.apiKey,
            cwd = cwd?.takeIf { it.isNotBlank() },
            scope = scope.apiKey,
        )
    }.getOrNull()

    @Suppress("LongParameterList")
    fun forkSession(
        wsUrl: String,
        token: String?,
        sessionId: String,
        agentId: String?,
        cwd: String?,
        title: String? = null,
        hostId: String? = null,
    ): CoreAgentHubForkResult? = runCatching {
        coreForkAgentHubSession(
            wsUrl = wsUrl.trim(),
            token = token?.takeIf { it.isNotBlank() },
            sessionId = sessionId,
            agentId = agentId?.takeIf { it.isNotBlank() },
            cwd = cwd?.takeIf { it.isNotBlank() },
            title = title?.takeIf { it.isNotBlank() },
            hostId = hostId?.takeIf { it.isNotBlank() },
        )
    }.getOrNull()

    @Suppress("LongParameterList")
    fun steerSession(
        wsUrl: String,
        token: String?,
        sessionId: String,
        agentId: String?,
        cwd: String?,
        text: String,
        hostId: String? = null,
    ): String? = runCatching {
        coreSteerAgentHubSession(
            wsUrl = wsUrl.trim(),
            token = token?.takeIf { it.isNotBlank() },
            sessionId = sessionId,
            agentId = agentId?.takeIf { it.isNotBlank() },
            cwd = cwd?.takeIf { it.isNotBlank() },
            text = text,
            hostId = hostId?.takeIf { it.isNotBlank() },
        )
    }.getOrNull()

    @Suppress("LongParameterList")
    fun cancelTarget(
        wsUrl: String,
        token: String?,
        sessionId: String?,
        runId: String?,
        agentId: String?,
        hostId: String? = null,
    ): Boolean = runCatching {
        coreCancelAgentHubTarget(
            wsUrl = wsUrl.trim(),
            token = token?.takeIf { it.isNotBlank() },
            sessionId = sessionId?.takeIf { it.isNotBlank() },
            runId = runId?.takeIf { it.isNotBlank() },
            agentId = agentId?.takeIf { it.isNotBlank() },
            hostId = hostId?.takeIf { it.isNotBlank() },
        )
    }.getOrDefault(false)

    fun wakeDag(wsUrl: String, token: String?, runId: String, hostId: String? = null): Boolean = runCatching {
        coreWakeAgentHubDag(
            wsUrl.trim(),
            token?.takeIf { it.isNotBlank() },
            runId,
            hostId?.takeIf { it.isNotBlank() },
        )
    }.getOrDefault(false)

    fun rewindRetryRun(wsUrl: String, token: String?, runId: String, hostId: String? = null): Boolean = runCatching {
        coreRewindRetryAgentHubRun(
            wsUrl.trim(),
            token?.takeIf { it.isNotBlank() },
            runId,
            hostId?.takeIf { it.isNotBlank() },
        )
    }.getOrDefault(false)
}

internal fun agentHubKindLabel(kind: String): String = when (kind.lowercase()) {
    "fork" -> "Fork"
    "revision" -> "Revision"
    "subagent" -> "Sub-agent"
    "dag_run" -> "Task"
    "dag_child" -> "Sub-task"
    else -> "Session"
}

internal fun agentHubStatusLabel(status: String): String = when (status.lowercase()) {
    "active_turn" -> "Working"
    "running" -> "Running"
    "waiting_children" -> "Waiting on sub-tasks"
    "parked" -> "Waiting"
    "interrupted" -> "Interrupted"
    "live_local" -> "Live"
    "live_external" -> "External"
    "completed" -> "Done"
    "failed" -> "Failed"
    "cancelled" -> "Cancelled"
    else -> "Idle"
}

internal fun agentHubFilterCount(snapshot: CoreAgentHubSnapshot?, tab: AgentHubFilterTab): Int {
    val c = snapshot?.counts ?: return 0
    return when (tab) {
        AgentHubFilterTab.ALL -> c.total.toInt()
        AgentHubFilterTab.ACTIVE -> c.active.toInt()
        AgentHubFilterTab.DAG -> c.dagRuns.toInt()
        AgentHubFilterTab.FORKS -> c.forks.toInt()
    }
}

@Suppress("LongParameterList")
internal fun executeAgentHubSteer(
    wsUrl: String,
    token: String?,
    sessionId: String,
    agentId: String?,
    cwd: String?,
    prompt: String,
    hostId: String? = null,
): Pair<Boolean, String> {
    val mode = AgentHubApi.steerSession(wsUrl, token, sessionId, agentId, cwd, prompt, hostId)
    return when (mode) {
        "steered" -> true to "Steer delivered."
        null -> false to "Failed to send steer."
        else -> true to "Follow-up queued."
    }
}

internal fun executeAgentHubWakeDag(wsUrl: String, token: String?, runId: String, hostId: String? = null): String =
    if (AgentHubApi.wakeDag(wsUrl, token, runId, hostId)) "Resumed waiting task early."
    else "Failed to resume task."

internal fun executeAgentHubRewindRetry(wsUrl: String, token: String?, runId: String, hostId: String? = null): String =
    if (AgentHubApi.rewindRetryRun(wsUrl, token, runId, hostId)) "Rewound & retried run."
    else "Failed to rewind run."

@Suppress("LongParameterList")
internal fun executeAgentHubCancel(
    wsUrl: String,
    token: String?,
    sessionId: String?,
    runId: String?,
    agentId: String?,
    hostId: String? = null,
): String =
    if (AgentHubApi.cancelTarget(wsUrl, token, sessionId, runId, agentId, hostId)) "Cancellation requested."
    else "Failed to cancel."
