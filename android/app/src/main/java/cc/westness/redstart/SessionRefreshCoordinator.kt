package cc.westness.redstart

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import uniffi.redstart_core.SessionInfo
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

internal data class SessionRefreshApi(
    val fetchCatalog: (url: String, token: String?, agentId: String?) -> SessionCatalogUi? = SessionHostApi::fetchCatalog,
    val fetchAgents: (url: String, token: String?) -> Pair<String?, List<ServerAgentInfo>>? = ServerAgentsApi::fetchServerAgents,
    val fetchQueue: (url: String, token: String?, sessionId: String) -> List<QueuedFollowUp>? = PromptQueueApi::fetchQueue,
    val fetchActiveTurns: (url: String, token: String?) -> List<ActiveTurnUi>? = WorkspaceClient::fetchActiveTurns,
    val fetchSnapshot: (url: String, token: String?, sessionId: String, agentId: String?) -> SessionSnapshotUi? = SessionHostApi::fetchSnapshot,
    val fetchTelemetry: (url: String, token: String?, sessionId: String) -> List<TurnTelemetryUi>? = TurnTelemetryApi::fetchSessionTelemetry,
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
    val catalogRevTracker: CatalogRevTracker = CatalogRevTracker(callbacks.currentEpoch),
) {
    private val refreshSessionsSeq = AtomicLong(0L)
    private val telemetryFetchSeq = ConcurrentHashMap<String, AtomicLong>()
    private val pendingTelemetryCatchUp = ConcurrentHashMap.newKeySet<String>()
    private val telemetryCacheLock = Any()
    private val telemetryCache = object : LinkedHashMap<String, List<TurnTelemetryUi>>(32, 0.75f, true) {
        override fun removeEldestEntry(
            eldest: MutableMap.MutableEntry<String, List<TurnTelemetryUi>>?,
        ): Boolean = size > MAX_CACHED_TELEMETRY_SESSIONS
    }

    private data class SilentSnapshotApplyResult(
        val wasGenerating: Boolean,
        val itemsToIndex: List<TimelineItem>,
        val needsTelemetryRefresh: Boolean,
    )

    private fun telemetryKey(hostId: String, sid: String): String = "$hostId\u0000$sid"

    private fun markPendingTelemetryCatchUp(hostId: String, sid: String) {
        if (pendingTelemetryCatchUp.size >= MAX_CACHED_TELEMETRY_SESSIONS) {
            pendingTelemetryCatchUp.clear()
        }
        pendingTelemetryCatchUp.add(telemetryKey(hostId, sid))
    }

    private fun hasUnmatchedSlotAfterAnchor(
        items: List<TimelineItem>,
        completedIndices: List<Int>,
    ): Boolean {
        val firstMatchedPos = completedIndices.indexOfFirst {
            (items[it] as? TimelineItem.Chat)?.stats?.telemetry != null
        }
        if (firstMatchedPos < 0) return false
        return ((firstMatchedPos + 1) until completedIndices.size).any { pos ->
            (items[completedIndices[pos]] as? TimelineItem.Chat)?.stats?.telemetry == null
        }
    }

    private fun getCachedTelemetry(hostId: String, sid: String): List<TurnTelemetryUi> =
        synchronized(telemetryCacheLock) { telemetryCache[telemetryKey(hostId, sid)].orEmpty() }

    private fun mergeFetchedIntoTelemetryCache(
        hostId: String,
        sid: String,
        fetched: List<TurnTelemetryUi>,
    ): List<TurnTelemetryUi> = synchronized(telemetryCacheLock) {
        val key = telemetryKey(hostId, sid)
        val merged = TurnTelemetryApi.mergeTurnTelemetryLists(fetched, telemetryCache[key].orEmpty())
        telemetryCache[key] = merged
        merged
    }

    private fun upsertLiveIntoTelemetryCache(
        hostId: String,
        sid: String,
        record: TurnTelemetryUi,
    ): List<TurnTelemetryUi> = synchronized(telemetryCacheLock) {
        val key = telemetryKey(hostId, sid)
        val updated = TurnTelemetryApi.upsertLiveTurnTelemetry(telemetryCache[key].orEmpty(), record)
        telemetryCache[key] = updated
        updated
    }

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
            var curSid: String? = null
            state.update { cur ->
                if (!isCurrentHostUrl(cur, myEpoch, reqHostId, reqUrl)) {
                    applied = false
                    cur
                } else {
                    applied = true
                    curSid = cur.sessionId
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
                val cleanSid = curSid?.trim().orEmpty()
                if (wasGenerating && !isGenAfter && cleanSid.isNotEmpty()) {
                    markPendingTelemetryCatchUp(reqHostId, cleanSid)
                }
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
        hadPendingActiveCatchUp: Boolean,
    ): SilentSnapshotApplyResult? {
        var result: SilentSnapshotApplyResult? = null
        val cachedTurns = getCachedTelemetry(reqHostId, sid)
        state.update { cur ->
            if (!isCurrentHostSession(cur, myEpoch, reqHostId, sid)) {
                result = null
                cur
            } else {
                val prevCompleted = TurnTelemetryApi.completedAssistantTurnIndices(cur.items, cur.isGenerating)
                val snapped = SessionForegroundSync.applySilentSnapshot(
                    cur,
                    snap,
                    hasActiveLocalPromptFor(cur.sessionId),
                    preFetchPending,
                )
                val nextCompleted = TurnTelemetryApi.completedAssistantTurnIndices(snapped.items, snapped.isGenerating)
                val addedCompleted = (nextCompleted.size - prevCompleted.size).coerceAtLeast(0)
                val activeTurnFinished = hadPendingActiveCatchUp || (cur.isGenerating && !snapped.isGenerating)
                val hasAnchoredSlot = nextCompleted.any {
                    (snapped.items[it] as? TimelineItem.Chat)?.stats?.telemetry != null
                }
                val canMergeCached = cachedTurns.isNotEmpty() && (
                    hasAnchoredSlot ||
                        cachedTurns.size >= nextCompleted.size ||
                        (addedCompleted == 0 && !activeTurnFinished)
                    )
                val finalState = if (canMergeCached) {
                    snapped.copy(
                        items = TurnTelemetryApi.mergeTurnTelemetryIntoTimeline(
                            snapped.items,
                            cachedTurns,
                            isGenerating = snapped.isGenerating,
                        ),
                    )
                } else {
                    snapped
                }
                val lastSlotMissingTelemetry = nextCompleted.isNotEmpty() &&
                    (finalState.items[nextCompleted.last()] as? TimelineItem.Chat)?.stats?.telemetry == null
                val needsRefresh = (addedCompleted > 0 || activeTurnFinished) &&
                    (lastSlotMissingTelemetry || hasUnmatchedSlotAfterAnchor(finalState.items, nextCompleted))
                result = SilentSnapshotApplyResult(
                    wasGenerating = cur.isGenerating,
                    itemsToIndex = finalState.items,
                    needsTelemetryRefresh = needsRefresh,
                )
                finalState
            }
        }
        return result
    }

    private fun runSilentSnapshotFetch(
        myEpoch: Long,
        reqHostId: String,
        reqUrl: String,
        token: String?,
        sid: String,
        activeAgentId: String?,
        isRefreshCurrent: () -> Boolean,
    ) {
        if (!isRefreshCurrent()) return
        val preFetchPending = SessionForegroundSync.unresolvedInteractiveKeys(state.value.items)
        val hadPendingCatchUp = pendingTelemetryCatchUp.remove(telemetryKey(reqHostId, sid))
        val snap = api.fetchSnapshot(reqUrl, token, sid, activeAgentId)
        if (snap == null) {
            if (hadPendingCatchUp && isRefreshCurrent()) {
                markPendingTelemetryCatchUp(reqHostId, sid)
            }
            return
        }
        if (!isRefreshCurrent() || !catalogRevTracker.acceptSnapshotRev(sid, snap.catalogRev, expectedEpoch = myEpoch)) return
        val applied = applySilentSnapshotIfCurrent(
            myEpoch,
            reqHostId,
            sid,
            snap,
            preFetchPending,
            hadPendingCatchUp,
        ) ?: return
        onTurnStateSynced(applied.wasGenerating, state.value.isGenerating)
        if (myEpoch == currentEpoch() && state.value.activeHostId == reqHostId) {
            val cur = state.value
            val meta = cur.sessions.firstOrNull { it.id == sid }
            searchIndex.indexSession(sid, applied.itemsToIndex, reqHostId, title = meta?.title, cwd = snap.cwd ?: meta?.cwd ?: cur.cwd)
            if (applied.needsTelemetryRefresh) {
                refreshTelemetryForSession(sid, expectedEpoch = myEpoch)
            }
        }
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
                    runSilentSnapshotFetch(
                        myEpoch,
                        reqHostId,
                        reqUrl,
                        s.token,
                        sid,
                        s.activeAgentId,
                        isRefreshCurrent,
                    )
                } finally {
                    if (onFinally()) {
                        refreshCurrentSessionSnapshotSilently()
                    }
                }
            }
        }
    }

    private fun applyCatalogIfCurrent(
        myEpoch: Long,
        reqSeq: Long,
        reqHostId: String,
        reqUrl: String,
        catalog: SessionCatalogUi,
    ) {
        if (!isCurrentHostUrl(state.value, myEpoch, reqHostId, reqUrl) || reqSeq != refreshSessionsSeq.get()) return
        if (!catalogRevTracker.acceptCatalogRev(catalog.catalogRev, expectedEpoch = myEpoch)) return
        state.update { cur ->
            if (!isCurrentHostUrl(cur, myEpoch, reqHostId, reqUrl) || reqSeq != refreshSessionsSeq.get()) cur
            else SessionHostApi.applyCatalogToState(
                cur,
                catalog,
                mergeSessionsPreservingActive(catalog.sessions, cur.sessions, cur.sessionId, cur.cwd),
            )
        }
    }

    private fun applyClientSessionsIfCurrent(
        myEpoch: Long,
        reqSeq: Long,
        reqHostId: String,
        activeClient: C,
        list: List<SessionInfo>,
    ) {
        state.update { cur ->
            if (
                myEpoch != currentEpoch() ||
                reqSeq != refreshSessionsSeq.get() ||
                cur.activeHostId != reqHostId ||
                activeClient !== clientProvider()
            ) {
                cur
            } else {
                cur.copy(
                    sessions = mergeSessionsPreservingActive(list, cur.sessions, cur.sessionId, cur.cwd),
                    sessionCatalogMeta = emptyMap(),
                )
            }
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
        val reqSeq = refreshSessionsSeq.incrementAndGet()
        scope.launch(Dispatchers.IO) {
            val catalog = api.fetchCatalog(reqUrl, reqToken, reqAgentId)
            if (myEpoch != currentEpoch() || reqSeq != refreshSessionsSeq.get()) return@launch
            if (catalog != null) {
                applyCatalogIfCurrent(myEpoch, reqSeq, reqHostId, reqUrl, catalog)
                return@launch
            }
            if (activeClient !== clientProvider()) return@launch
            val list = runCatching { listSessionsFromClient(activeClient) }.getOrNull() ?: return@launch
            if (myEpoch != currentEpoch() || reqSeq != refreshSessionsSeq.get()) return@launch
            applyClientSessionsIfCurrent(myEpoch, reqSeq, reqHostId, activeClient, list)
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

    private fun applyFetchedTelemetryIfCurrent(
        myEpoch: Long,
        reqHostId: String,
        url: String,
        sid: String,
        myTelemSeq: Long,
        turns: List<TurnTelemetryUi>,
    ) {
        val cacheKey = telemetryKey(reqHostId, sid)
        if (turns.isEmpty() || telemetryFetchSeq[cacheKey]?.get() != myTelemSeq) return
        if (!isCurrentHostUrl(state.value, myEpoch, reqHostId, url)) return
        val mergedTurns = mergeFetchedIntoTelemetryCache(reqHostId, sid, turns)
        state.update { cur ->
            if (!isCurrentHostSession(cur, myEpoch, reqHostId, sid) ||
                telemetryFetchSeq[cacheKey]?.get() != myTelemSeq
            ) {
                cur
            } else {
                cur.copy(
                    items = TurnTelemetryApi.mergeTurnTelemetryIntoTimeline(
                        cur.items,
                        mergedTurns,
                        isGenerating = cur.isGenerating,
                    ),
                )
            }
        }
    }

    private fun refreshTelemetryForSession(sessionId: String, expectedEpoch: Long? = null) {
        val sid = sessionId.trim().takeIf { it.isNotEmpty() } ?: return
        val myEpoch = resolveActiveEpoch(expectedEpoch) ?: return
        val snap = state.value
        val url = snap.url.trim().takeIf { it.isNotEmpty() } ?: return
        val reqHostId = snap.activeHostId
        val tok = snap.token
        if (myEpoch != currentEpoch()) return
        val cacheKey = telemetryKey(reqHostId, sid)
        val myTelemSeq = telemetryFetchSeq.computeIfAbsent(cacheKey) { AtomicLong(0L) }.incrementAndGet()
        scope.launch(Dispatchers.IO) {
            val turns = api.fetchTelemetry(url, tok, sid) ?: return@launch
            applyFetchedTelemetryIfCurrent(myEpoch, reqHostId, url, sid, myTelemSeq, turns)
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
        val cacheKey = telemetryKey(reqHostId, sid)
        val myTelemSeq = telemetryFetchSeq.computeIfAbsent(cacheKey) { AtomicLong(0L) }.incrementAndGet()
        scope.launch(Dispatchers.IO) {
            val remote = api.fetchQueue(url, tok, sid)
            if (remote != null && isCurrentHostUrl(state.value, myEpoch, reqHostId, url)) {
                val synced = promptQueueStore.replaceSessionIfSeqMatches(sid, mySeq, remote)
                if (synced != null) {
                    state.update { cur ->
                        if (!isCurrentHostSession(cur, myEpoch, reqHostId, sid)) cur
                        else cur.copy(queuedPrompts = synced)
                    }
                }
            }
            val turns = api.fetchTelemetry(url, tok, sid) ?: return@launch
            applyFetchedTelemetryIfCurrent(myEpoch, reqHostId, url, sid, myTelemSeq, turns)
        }
    }

    fun applyLiveTurnTelemetry(epoch: Long, params: JSONObject) {
        if (epoch != currentEpoch()) return
        val sid = params.optString("sessionId").trim()
        val raw = params.optJSONObject("telemetry") ?: return
        val record = TurnTelemetryApi.parseTurnTelemetryRecord(raw) ?: return
        val targetSid = sid.ifEmpty { record.sessionId }
        if (targetSid.isEmpty()) return
        val hostId = state.value.activeHostId
        if (epoch != currentEpoch()) return
        val updatedTurns = upsertLiveIntoTelemetryCache(hostId, targetSid, record)
        state.update { cur ->
            if (epoch != currentEpoch() || cur.activeHostId != hostId || cur.sessionId != targetSid) {
                cur
            } else {
                cur.copy(
                    items = TurnTelemetryApi.mergeTurnTelemetryIntoTimeline(
                        cur.items,
                        updatedTurns,
                        isGenerating = cur.isGenerating,
                    ),
                )
            }
        }
    }

    private companion object {
        const val MAX_CACHED_TELEMETRY_SESSIONS = 32
    }
}
