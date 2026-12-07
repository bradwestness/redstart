package cc.westness.redstart

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.redstart_core.SessionInfo

internal data class SessionRefreshApi(
    val fetchCatalog: (url: String, token: String?, agentId: String?) -> SessionCatalogUi? = SessionHostApi::fetchCatalog,
    val fetchAgents: (url: String, token: String?) -> Pair<String?, List<ServerAgentInfo>>? = ServerAgentsApi::fetchServerAgents,
    val fetchQueue: (url: String, token: String?, sessionId: String) -> List<QueuedFollowUp>? = PromptQueueApi::fetchQueue,
    val fetchActiveTurns: (url: String, token: String?) -> List<ActiveTurnUi>? = WorkspaceClient::fetchActiveTurns,
    val fetchSnapshot: (url: String, token: String?, sessionId: String, agentId: String?) -> SessionSnapshotUi? = SessionHostApi::fetchSnapshot,
)

internal data class SessionRefreshCallbacks(
    val currentEpoch: () -> Long,
    val hasActiveLocalPromptFor: (String?) -> Boolean,
    val onTurnStateSynced: (wasGenerating: Boolean, isGenerating: Boolean) -> Unit,
)

/**
 * Coordinates epoch-guarded background refreshes for sessions, agents, prompt queues, active
 * turns, and silent session snapshots so stale Host A responses can never overwrite Host B state.
 */
internal class SessionRefreshCoordinator<C : Any>(
    private val scope: CoroutineScope,
    private val state: MutableStateFlow<RedstartUiState>,
    private val clientProvider: () -> C?,
    private val listSessionsFromClient: suspend (C) -> List<SessionInfo>,
    private val promptQueueStore: PromptQueueStore,
    private val searchIndex: SessionSearchIndex,
    private val silentSnapshotGate: SilentSnapshotGate,
    private val callbacks: SessionRefreshCallbacks,
    private val api: SessionRefreshApi = SessionRefreshApi(),
) {
    private fun currentEpoch(): Long = callbacks.currentEpoch()
    private fun hasActiveLocalPromptFor(sessionId: String?): Boolean = callbacks.hasActiveLocalPromptFor(sessionId)
    private fun onTurnStateSynced(wasGenerating: Boolean, isGenerating: Boolean) =
        callbacks.onTurnStateSynced(wasGenerating, isGenerating)
    private fun resolveActiveEpoch(expectedEpoch: Long?): Long? {
        val myEpoch = expectedEpoch ?: currentEpoch()
        return myEpoch.takeIf { it == currentEpoch() }
    }

    private fun isCurrentHostUrl(cur: RedstartUiState, epoch: Long, hostId: String, url: String): Boolean =
        epoch == currentEpoch() && cur.activeHostId == hostId && cur.url.trim() == url

    private fun isCurrentHostSession(cur: RedstartUiState, epoch: Long, hostId: String, sid: String): Boolean =
        epoch == currentEpoch() && cur.activeHostId == hostId && cur.sessionId == sid

    fun syncActiveTurns(expectedEpoch: Long? = null) {
        val myEpoch = resolveActiveEpoch(expectedEpoch) ?: return
        val s = state.value
        val reqUrl = s.url.trim()
        val reqHostId = s.activeHostId
        val reqToken = s.token
        if (reqUrl.isEmpty() || myEpoch != currentEpoch()) return
        scope.launch(Dispatchers.IO) {
            val turns = api.fetchActiveTurns(reqUrl, reqToken) ?: return@launch
            val turnMap = turns.associateBy { it.sessionId }
            var shouldCatchUp = false
            var wasGenerating = false
            var isGenAfter = false
            var applied = false
            state.update { cur ->
                if (!isCurrentHostUrl(cur, myEpoch, reqHostId, reqUrl)) {
                    applied = false
                    cur
                } else {
                    applied = true
                    wasGenerating = cur.isGenerating
                    val res = SessionForegroundSync.applyActiveTurnsResult(cur, turnMap, hasActiveLocalPromptFor(cur.sessionId))
                    shouldCatchUp = res.shouldSilentCatchUp
                    isGenAfter = res.state.isGenerating
                    res.state
                }
            }
            if (!applied) return@launch
            onTurnStateSynced(wasGenerating, isGenAfter)
            if (shouldCatchUp && myEpoch == currentEpoch()) {
                refreshCurrentSessionSnapshotSilently(expectedEpoch = myEpoch)
            }
        }
    }

    private fun applySilentSnapshotIfCurrent(
        myEpoch: Long,
        reqHostId: String,
        sid: String,
        snap: SessionSnapshotUi,
        preFetchPending: Set<String>,
    ): Pair<Boolean, List<TimelineItem>>? {
        var wasGenerating = false
        var appliedItems: List<TimelineItem>? = null
        state.update { cur ->
            if (!isCurrentHostSession(cur, myEpoch, reqHostId, sid)) {
                appliedItems = null
                cur
            } else {
                wasGenerating = cur.isGenerating
                SessionForegroundSync.applySilentSnapshot(cur, snap, hasActiveLocalPromptFor(cur.sessionId), preFetchPending)
                    .also { appliedItems = it.items }
            }
        }
        return appliedItems?.let { wasGenerating to it }
    }

    fun refreshCurrentSessionSnapshotSilently(expectedEpoch: Long? = null) {
        val myEpoch = resolveActiveEpoch(expectedEpoch) ?: return
        val s = state.value
        val reqUrl = s.url.trim()
        val reqHostId = s.activeHostId
        val sid = s.sessionId?.trim().orEmpty()
        if (reqUrl.isEmpty() || sid.isEmpty() || s.isLoadingSession || myEpoch != currentEpoch()) return
        val isRefreshCurrent = {
            val cur = state.value
            isCurrentHostSession(cur, myEpoch, reqHostId, sid) && !cur.isLoadingSession
        }
        silentSnapshotGate.trigger(
            isStillCurrent = isRefreshCurrent,
            onStalePending = { refreshCurrentSessionSnapshotSilently() },
        ) { onFinally ->
            scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
                try {
                    if (!isRefreshCurrent()) return@launch
                    val preFetchPending = SessionForegroundSync.unresolvedInteractiveKeys(state.value.items)
                    val snap = api.fetchSnapshot(reqUrl, s.token, sid, s.activeAgentId) ?: return@launch
                    val (wasGenerating, itemsToIndex) = applySilentSnapshotIfCurrent(
                        myEpoch, reqHostId, sid, snap, preFetchPending,
                    ) ?: return@launch
                    onTurnStateSynced(wasGenerating, state.value.isGenerating)
                    if (myEpoch == currentEpoch() && state.value.activeHostId == reqHostId) {
                        searchIndex.indexSession(sid, itemsToIndex, reqHostId)
                    }
                } finally {
                    if (onFinally()) {
                        refreshCurrentSessionSnapshotSilently()
                    }
                }
            }
        }
    }

    private fun applyCatalogIfCurrent(myEpoch: Long, reqHostId: String, reqUrl: String, catalog: SessionCatalogUi) {
        state.update { cur ->
            if (!isCurrentHostUrl(cur, myEpoch, reqHostId, reqUrl)) cur
            else SessionHostApi.applyCatalogToState(
                cur,
                catalog,
                mergeSessionsPreservingActive(catalog.sessions, cur.sessions, cur.sessionId, cur.cwd),
            )
        }
    }

    private fun applyClientSessionsIfCurrent(myEpoch: Long, reqHostId: String, activeClient: C, list: List<SessionInfo>) {
        state.update { cur ->
            if (myEpoch != currentEpoch() || cur.activeHostId != reqHostId || activeClient !== clientProvider()) cur
            else cur.copy(sessions = mergeSessionsPreservingActive(list, cur.sessions, cur.sessionId, cur.cwd))
        }
    }

    fun refreshSessions(expectedEpoch: Long? = null) {
        val myEpoch = resolveActiveEpoch(expectedEpoch) ?: return
        refreshAvailableAgents(expectedEpoch = myEpoch)
        val s = state.value
        val reqHostId = s.activeHostId
        val reqUrl = s.url.trim()
        val reqToken = s.token
        val reqAgentId = s.activeAgentId
        val activeClient = clientProvider() ?: return
        if (myEpoch != currentEpoch()) return
        scope.launch(Dispatchers.IO) {
            val catalog = api.fetchCatalog(reqUrl, reqToken, reqAgentId)
            if (myEpoch != currentEpoch()) return@launch
            if (catalog != null) {
                applyCatalogIfCurrent(myEpoch, reqHostId, reqUrl, catalog)
                return@launch
            }
            if (activeClient !== clientProvider()) return@launch
            val list = runCatching { listSessionsFromClient(activeClient) }.getOrNull() ?: return@launch
            applyClientSessionsIfCurrent(myEpoch, reqHostId, activeClient, list)
        }
    }

    fun refreshAvailableAgents(expectedEpoch: Long? = null) {
        val myEpoch = resolveActiveEpoch(expectedEpoch) ?: return
        val snap = state.value
        val currentUrl = snap.url.trim()
        val reqHostId = snap.activeHostId
        val token = snap.token
        if (currentUrl.isEmpty() || myEpoch != currentEpoch()) return
        scope.launch(Dispatchers.IO) {
            val discovered = api.fetchAgents(currentUrl, token) ?: return@launch
            val inferredId = ServerUrlResolver.inferAgentIdFromUrl(currentUrl) ?: discovered.first
            state.update { cur ->
                if (!isCurrentHostUrl(cur, myEpoch, reqHostId, currentUrl)) cur
                else cur.copy(availableAgents = discovered.second, activeAgentId = inferredId)
            }
        }
    }

    fun refreshQueueForSession(sessionId: String?, expectedEpoch: Long? = null) {
        val sid = sessionId?.takeIf { it.isNotBlank() } ?: return
        val myEpoch = resolveActiveEpoch(expectedEpoch) ?: return
        val snap = state.value
        val url = snap.url.trim().takeIf { it.isNotEmpty() } ?: return
        val reqHostId = snap.activeHostId
        val tok = snap.token
        if (myEpoch != currentEpoch()) return
        val mySeq = promptQueueStore.beginFetchSeq(sid)
        scope.launch(Dispatchers.IO) {
            val remote = api.fetchQueue(url, tok, sid) ?: return@launch
            if (!isCurrentHostUrl(state.value, myEpoch, reqHostId, url)) return@launch
            val synced = promptQueueStore.replaceSessionIfSeqMatches(sid, mySeq, remote) ?: return@launch
            state.update { cur ->
                if (!isCurrentHostSession(cur, myEpoch, reqHostId, sid)) cur
                else cur.copy(queuedPrompts = synced)
            }
        }
    }
}
