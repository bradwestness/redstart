package cc.westness.redstart

/**
 * Coordinates Fleet Inbox item actions (permission, elicitation, unread, interrupted runs, parked waits).
 */
internal class FleetInboxActionController(
    private val launchAction: (FleetAttentionItemUi, suspend (RedstartUiState) -> String?) -> Unit,
) {
    fun respondPermission(entry: FleetAttentionItemUi, optionId: String?, cancelled: Boolean) {
        val perm = entry.item.permission ?: return
        launchAction(entry) { snap ->
            val ok = FleetInboxDispatch.dispatchPermission(snap, entry, perm.requestIdJson, optionId, cancelled)
            if (ok) {
                if (cancelled) "Denied on ${entry.hostName}." else "Approved on ${entry.hostName}."
            } else {
                "Could not send permission to ${entry.hostName}."
            }
        }
    }

    fun respondElicitation(entry: FleetAttentionItemUi, action: String) {
        val el = entry.item.elicitation ?: return
        launchAction(entry) { snap ->
            val ok = FleetInboxDispatch.dispatchElicitation(snap, entry, el.requestIdJson, action)
            if (ok) "Sent response to ${entry.hostName}." else "Failed on ${entry.hostName}."
        }
    }

    fun markRead(entry: FleetAttentionItemUi) = launchAction(entry) { snap ->
        FleetInboxDispatch.dispatchMarkRead(snap, entry)
        null
    }

    fun resolveInterruptedRun(entry: FleetAttentionItemUi, action: String) {
        val run = entry.item.interruptedRun ?: return
        launchAction(entry) { snap ->
            val ok = FleetInboxDispatch.dispatchInterruptedRun(snap, entry, run.runId, action)
            FleetInboxDispatch.formatInterruptedRunFeedback(entry.hostName, action, ok)
        }
    }

    fun resolveParkedWait(entry: FleetAttentionItemUi, request: ParkedWaitActionRequest) {
        val wait = entry.item.parkedWait ?: return
        launchAction(entry) { snap ->
            val ok = FleetInboxDispatch.dispatchParkedWait(snap, entry, wait.waitId, request)
            FleetInboxDispatch.formatParkedWaitFeedback(entry.hostName, request.action, ok)
        }
    }
}

/**
 * Direct-host vs. server-relayed fleet inbox action dispatchers backing [FleetInboxActionController].
 */
internal object FleetInboxDispatch {
    suspend fun dispatchPermission(
        snap: RedstartUiState,
        entry: FleetAttentionItemUi,
        requestIdJson: String,
        optionId: String?,
        cancelled: Boolean,
    ): Boolean {
        val directHost = FleetMergeHelpers.findSavedHost(snap, entry.hostId, entry.hostWsUrl, entry.hostWebUrl)
        return if (directHost != null && !entry.isSelf) {
            AttentionInboxApi.respondPermission(
                wsUrl = directHost.baseUrl,
                token = directHost.token,
                agentId = entry.item.agentId,
                sessionId = entry.item.sessionId,
                requestIdJson = requestIdJson,
                optionId = optionId,
                cancelled = cancelled,
            ) != AttentionActionOutcome.FAILED
        } else {
            FleetApiClient.respondFleetPermission(
                wsUrl = snap.url,
                token = snap.token,
                payload = FleetPermissionPayload(
                    hostId = entry.hostId,
                    agentId = entry.item.agentId,
                    sessionId = entry.item.sessionId,
                    requestIdJson = requestIdJson,
                    optionId = optionId,
                    cancelled = cancelled,
                ),
            ).isSuccess
        }
    }

    suspend fun dispatchElicitation(
        snap: RedstartUiState,
        entry: FleetAttentionItemUi,
        requestIdJson: String,
        action: String,
    ): Boolean {
        val directHost = FleetMergeHelpers.findSavedHost(snap, entry.hostId, entry.hostWsUrl, entry.hostWebUrl)
        return if (directHost != null && !entry.isSelf) {
            AttentionInboxApi.respondElicitation(
                wsUrl = directHost.baseUrl,
                token = directHost.token,
                agentId = entry.item.agentId,
                sessionId = entry.item.sessionId,
                requestIdJson = requestIdJson,
                action = action,
            ) != AttentionActionOutcome.FAILED
        } else {
            FleetApiClient.respondFleetElicitation(
                wsUrl = snap.url,
                token = snap.token,
                hostId = entry.hostId,
                agentId = entry.item.agentId,
                sessionId = entry.item.sessionId,
                requestIdJson = requestIdJson,
                action = action,
            ).isSuccess
        }
    }

    suspend fun dispatchMarkRead(snap: RedstartUiState, entry: FleetAttentionItemUi) {
        val directHost = FleetMergeHelpers.findSavedHost(snap, entry.hostId, entry.hostWsUrl, entry.hostWebUrl)
        if (directHost != null && !entry.isSelf) {
            AttentionInboxApi.markSessionRead(directHost.baseUrl, directHost.token, entry.item.sessionId)
        } else {
            FleetApiClient.markFleetRead(snap.url, snap.token, entry.hostId, entry.item.sessionId)
        }
    }

    suspend fun dispatchInterruptedRun(
        snap: RedstartUiState,
        entry: FleetAttentionItemUi,
        runId: String,
        action: String,
    ): Boolean {
        val directHost = FleetMergeHelpers.findSavedHost(snap, entry.hostId, entry.hostWsUrl, entry.hostWebUrl)
        return if (directHost != null && !entry.isSelf) {
            AttentionInboxApi.resolveInterruptedRun(directHost.baseUrl, directHost.token, runId, action) !=
                AttentionActionOutcome.FAILED
        } else {
            FleetApiClient.resolveFleetRun(snap.url, snap.token, entry.hostId, runId, action).isSuccess
        }
    }

    suspend fun dispatchParkedWait(
        snap: RedstartUiState,
        entry: FleetAttentionItemUi,
        waitId: String,
        request: ParkedWaitActionRequest,
    ): Boolean {
        val directHost = FleetMergeHelpers.findSavedHost(snap, entry.hostId, entry.hostWsUrl, entry.hostWebUrl)
        return if (directHost != null && !entry.isSelf) {
            AttentionInboxApi.resolveParkedWait(directHost.baseUrl, directHost.token, waitId, request) !=
                AttentionActionOutcome.FAILED
        } else {
            FleetApiClient.resolveFleetWait(snap.url, snap.token, entry.hostId, waitId, request).isSuccess
        }
    }

    fun formatInterruptedRunFeedback(hostName: String, action: String, ok: Boolean): String {
        val label = when (action) {
            "resume" -> "Resumed run"
            "rewind-retry" -> "Rewound & retried"
            else -> "Cancelled run"
        }
        return if (ok) "$label on $hostName." else "Run action failed on $hostName."
    }

    fun formatParkedWaitFeedback(hostName: String, action: String, ok: Boolean): String {
        val label = when (action.trim().lowercase()) {
            "respond" -> "Response sent; waking parked run"
            "wake" -> "Waking parked run"
            else -> "Cancelled parked run"
        }
        return if (ok) "$label on $hostName." else "Parked run action failed on $hostName."
    }
}
