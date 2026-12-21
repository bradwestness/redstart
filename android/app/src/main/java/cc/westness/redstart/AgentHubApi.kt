package cc.westness.redstart

import uniffi.redstart_core.CoreAgentHubForkResult
import uniffi.redstart_core.CoreAgentHubSnapshot
import uniffi.redstart_core.coreCancelAgentHubTarget
import uniffi.redstart_core.coreFetchAgentHub
import uniffi.redstart_core.coreForkAgentHubSession
import uniffi.redstart_core.coreRewindRetryAgentHubRun
import uniffi.redstart_core.coreSteerAgentHubSession
import uniffi.redstart_core.coreWakeAgentHubDag

internal enum class AgentHubFilterTab(val apiKey: String, val label: String) {
    ALL("all", "All"),
    ACTIVE("active", "Live"),
    DAG("dag", "DAGs"),
    FORKS("forks", "Forks"),
}

internal object AgentHubApi {
    fun fetchSnapshot(
        wsUrl: String,
        token: String?,
        filter: AgentHubFilterTab,
        cwd: String? = null,
    ): CoreAgentHubSnapshot? = runCatching {
        coreFetchAgentHub(
            wsUrl = wsUrl.trim(),
            token = token?.takeIf { it.isNotBlank() },
            filter = filter.apiKey,
            cwd = cwd?.takeIf { it.isNotBlank() },
        )
    }.getOrNull()

    fun forkSession(
        wsUrl: String,
        token: String?,
        sessionId: String,
        agentId: String?,
        cwd: String?,
        title: String? = null,
    ): CoreAgentHubForkResult? = runCatching {
        coreForkAgentHubSession(
            wsUrl = wsUrl.trim(),
            token = token?.takeIf { it.isNotBlank() },
            sessionId = sessionId,
            agentId = agentId?.takeIf { it.isNotBlank() },
            cwd = cwd?.takeIf { it.isNotBlank() },
            title = title?.takeIf { it.isNotBlank() },
        )
    }.getOrNull()

    fun steerSession(
        wsUrl: String,
        token: String?,
        sessionId: String,
        agentId: String?,
        cwd: String?,
        text: String,
    ): String? = runCatching {
        coreSteerAgentHubSession(
            wsUrl = wsUrl.trim(),
            token = token?.takeIf { it.isNotBlank() },
            sessionId = sessionId,
            agentId = agentId?.takeIf { it.isNotBlank() },
            cwd = cwd?.takeIf { it.isNotBlank() },
            text = text,
        )
    }.getOrNull()

    fun cancelTarget(
        wsUrl: String,
        token: String?,
        sessionId: String?,
        runId: String?,
        agentId: String?,
    ): Boolean = runCatching {
        coreCancelAgentHubTarget(
            wsUrl = wsUrl.trim(),
            token = token?.takeIf { it.isNotBlank() },
            sessionId = sessionId?.takeIf { it.isNotBlank() },
            runId = runId?.takeIf { it.isNotBlank() },
            agentId = agentId?.takeIf { it.isNotBlank() },
        )
    }.getOrDefault(false)

    fun wakeDag(wsUrl: String, token: String?, runId: String): Boolean = runCatching {
        coreWakeAgentHubDag(wsUrl.trim(), token?.takeIf { it.isNotBlank() }, runId)
    }.getOrDefault(false)

    fun rewindRetryRun(wsUrl: String, token: String?, runId: String): Boolean = runCatching {
        coreRewindRetryAgentHubRun(wsUrl.trim(), token?.takeIf { it.isNotBlank() }, runId)
    }.getOrDefault(false)
}

internal fun agentHubKindLabel(kind: String): String = when (kind.lowercase()) {
    "fork" -> "Fork"
    "revision" -> "Revision"
    "subagent" -> "Subagent"
    "dag_run" -> "Run DAG"
    "dag_child" -> "DAG Child"
    else -> "Session"
}

internal fun agentHubStatusLabel(status: String): String = when (status.lowercase()) {
    "active_turn" -> "Active turn"
    "running" -> "Running"
    "waiting_children" -> "Waiting DAG"
    "parked" -> "Parked"
    "interrupted" -> "Interrupted"
    "live_local" -> "Live"
    "live_external" -> "External"
    "completed" -> "Completed"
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

internal fun executeAgentHubSteer(
    wsUrl: String,
    token: String?,
    sessionId: String,
    agentId: String?,
    cwd: String?,
    prompt: String,
): Pair<Boolean, String> {
    val mode = AgentHubApi.steerSession(wsUrl, token, sessionId, agentId, cwd, prompt)
    return when (mode) {
        "steered" -> true to "Steer delivered."
        null -> false to "Failed to send steer."
        else -> true to "Follow-up queued."
    }
}

internal fun executeAgentHubWakeDag(wsUrl: String, token: String?, runId: String): String =
    if (AgentHubApi.wakeDag(wsUrl, token, runId)) "Woke waiting DAG parent early."
    else "Failed to wake DAG."

internal fun executeAgentHubRewindRetry(wsUrl: String, token: String?, runId: String): String =
    if (AgentHubApi.rewindRetryRun(wsUrl, token, runId)) "Rewound & retried run."
    else "Failed to rewind run."

internal fun executeAgentHubCancel(
    wsUrl: String,
    token: String?,
    sessionId: String?,
    runId: String?,
    agentId: String?,
): String =
    if (AgentHubApi.cancelTarget(wsUrl, token, sessionId, runId, agentId)) "Cancellation requested."
    else "Failed to cancel."
