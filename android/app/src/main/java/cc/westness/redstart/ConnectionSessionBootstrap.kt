package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withContext
import uniffi.redstart_core.McpServerConfig
import uniffi.redstart_core.RedstartClient
import uniffi.redstart_core.ServerHandshakeEventInfo
import uniffi.redstart_core.SessionInfo
import uniffi.redstart_core.evaluateInitializeCompatibility

/**
 * Handles the post-handshake session bootstrap inside a connection attempt:
 * metadata/catalog fetch, target session open or creation, replay commit, and post-connect refresh.
 */
internal class ConnectionSessionBootstrap(
    private val rt: ViewModelRuntime,
    private val onAbortHardIncompatible: suspend (Long, RedstartClient, String, Boolean) -> Unit,
    private val onTeardownDisconnected: suspend (Long, RedstartClient) -> Unit,
    private val onDispatchLateAction: suspend (Long, PendingPostConnectAction, String?) -> Unit,
) {
    @Suppress("LongParameterList")
    suspend fun completeClientConnect(
        p: HostConnectParams,
        trimmedUrl: String,
        reqToken: String?,
        connHostId: String,
        isAutoReconnect: Boolean,
        epoch: Long,
        mySelectGen: Long,
        nextClient: RedstartClient,
    ) {
        nextClient.connect()
        if (epoch != rt.connectionEpoch.get()) throw CancellationException()
        val initJson = nextClient.initialize()
        if (epoch != rt.connectionEpoch.get()) throw CancellationException()
        if (resolveInitializeHandshake(epoch, connHostId, initJson)?.isHardIncompatible() == true) {
            onAbortHardIncompatible(epoch, nextClient, trimmedUrl, isAutoReconnect)
            return
        }
        val currentAgentId = ServerUrlResolver.inferAgentIdFromUrl(trimmedUrl) ?: rt.state.value.activeAgentId
        val preserveSession = isAutoReconnect || p.preserveSession
        val (remoteState, connectCatalog) = fetchConnectRemoteMetadata(trimmedUrl, reqToken, currentAgentId, preserveSession)
        checkConnectStillActive(epoch, mySelectGen)
        val effectiveArchivedIds = resolveConnectArchivedIds(connectCatalog, trimmedUrl, reqToken, connHostId, isAutoReconnect, epoch, mySelectGen)
        val sessions = connectCatalog?.sessions ?: runCatching { nextClient.listSessionsParsed() }
            .onFailure { if (it is CancellationException) throw it }
            .getOrDefault(emptyList())
        checkConnectStillActive(epoch, mySelectGen)
        rt.bus.applyRemoteBusySendMode(remoteState?.busySendMode, epoch, connHostId)
        val (targetSession, effectiveCwd) = HostTargetResolver.resolveConnectTargetSession(
            sessions,
            remoteState,
            currentAgentId,
            p.preferredSessionId,
            p.explicitSessionTarget,
            rt.pendingConnectActions.takePendingBeforeSessionOpen(epoch),
            rt.state.value.cwd,
            effectiveArchivedIds,
            preservePreferredSession = preserveSession,
        )
        checkConnectStillActive(epoch, mySelectGen)
        if (effectiveCwd != rt.state.value.cwd) {
            rt.state.update {
                if (rt.isSelectionCurrent(mySelectGen, epoch) && it.activeHostId == connHostId) {
                    SessionHistoryReconciler.withWorkspaceCwd(it, effectiveCwd)
                } else {
                    it
                }
            }
        }
        val activeSession = openOrCreateSessionForConnect(
            nextClient, targetSession, sessions, trimmedUrl, reqToken, connHostId, currentAgentId, effectiveCwd, preserveSession, epoch, mySelectGen,
        )
        checkConnectStillActive(epoch, mySelectGen)
        val updatedSessions = mergeSessionsPreservingActive(sessions, rt.state.value.sessions, activeSession, rt.state.value.cwd)
        checkConnectStillActive(epoch, mySelectGen)
        if (!commitConnectSuccess(epoch, mySelectGen, nextClient, activeSession, updatedSessions)) return
        finalizeConnectedSession(p, trimmedUrl, reqToken, connHostId, currentAgentId, effectiveCwd, activeSession, epoch, isAutoReconnect)
    }

    private suspend fun fetchConnectRemoteMetadata(
        trimmedUrl: String,
        reqToken: String?,
        currentAgentId: String?,
        isAutoReconnect: Boolean,
    ): Pair<ClientStateUi?, SessionCatalogUi?> = coroutineScope {
        val stateDef = async {
            if (isAutoReconnect) null else CancellableHttp.runCatchingOrNull { WorkspaceClient.fetchClientState(trimmedUrl, reqToken) }
        }
        val catDef = async {
            CancellableHttp.runCatchingOrNull { SessionHostApi.fetchCatalog(trimmedUrl, reqToken, currentAgentId) }
        }
        stateDef.await() to catDef.await()
    }

    @Suppress("LongParameterList")
    private suspend fun fetchConnectArchivedIds(
        trimmedUrl: String,
        reqToken: String?,
        connHostId: String,
        isAutoReconnect: Boolean,
        epoch: Long,
        mySelectGen: Long,
    ): Set<String> {
        val remoteMeta = if (!isAutoReconnect) {
            runCatching { CancellableHttp.run { WorkspaceClient.fetchSessionMeta(trimmedUrl, reqToken) } }
                .onFailure { if (it is CancellationException) throw it }
                .getOrNull()
        } else {
            null
        }
        if (epoch != rt.connectionEpoch.get()) throw CancellationException()
        if (remoteMeta != null) {
            rt.hostManager.applyConnectSessionMeta(connHostId, remoteMeta.first, remoteMeta.second, epoch) {
                rt.isSelectionCurrent(mySelectGen, epoch)
            }
        }
        return remoteMeta?.second ?: rt.state.value.takeIf { it.activeHostId == connHostId }?.archivedSessionIds.orEmpty()
    }

    @Suppress("LongParameterList")
    private suspend fun resolveConnectArchivedIds(
        connectCatalog: SessionCatalogUi?,
        trimmedUrl: String,
        reqToken: String?,
        connHostId: String,
        isAutoReconnect: Boolean,
        epoch: Long,
        mySelectGen: Long,
    ): Set<String> {
        if (connectCatalog == null) {
            return fetchConnectArchivedIds(trimmedUrl, reqToken, connHostId, isAutoReconnect, epoch, mySelectGen)
        }
        rt.catalogRevTracker.acceptCatalogRev(connectCatalog.catalogRev, expectedEpoch = epoch)
        rt.hostManager.applyConnectSessionMeta(connHostId, connectCatalog.pinnedIds, connectCatalog.archivedIds, epoch) {
            rt.isSelectionCurrent(mySelectGen, epoch)
        }
        return connectCatalog.archivedIds
    }

    @Suppress("LongParameterList")
    private suspend fun openOrCreateSessionForConnect(
        nextClient: RedstartClient,
        targetSession: SessionInfo?,
        sessions: List<SessionInfo>,
        trimmedUrl: String,
        reqToken: String?,
        connHostId: String,
        currentAgentId: String?,
        effectiveCwd: String,
        preserveSession: Boolean,
        epoch: Long,
        mySelectGen: Long,
    ): String {
        val extraDirs = rt.parsedAdditionalDirs()
        val mcpServers = rt.parsedMcpServers()
        val tid = targetSession?.id
            ?: return createFreshConnectSession(nextClient, effectiveCwd, extraDirs, mcpServers, epoch, mySelectGen, null)
        rt.catalogRevTracker.beginSnapshotSession(tid, expectedEpoch = epoch)
        beginConnectReplayForSession(tid, epoch, mySelectGen)
        val openSnap = openUsableSessionSnapshot(trimmedUrl, reqToken, tid, currentAgentId, effectiveCwd, mcpServers)
        checkConnectStillActive(epoch, mySelectGen, tid)
        if (openSnap != null) {
            val committed = rt.commitSnapshotFromReplay(tid, openSnap, mySelectGen, epoch)
                ?: run { checkConnectStillActive(epoch, mySelectGen, tid); throw SessionSwitchSupersededException() }
            rt.searchIndex.indexSession(tid, committed, connHostId, title = targetSession.title, cwd = openSnap.cwd ?: targetSession.cwd ?: effectiveCwd)
            return tid
        }
        val catalogHasSession = sessions.any { it.id == tid }
        return loadOrCreateConnectSession(
            nextClient, tid, trimmedUrl, reqToken, connHostId, effectiveCwd, extraDirs, mcpServers,
            preserveSession, catalogHasSession, epoch, mySelectGen,
        )
    }

    @Suppress("LongParameterList")
    private suspend fun loadOrCreateConnectSession(
        nextClient: RedstartClient,
        tid: String,
        trimmedUrl: String,
        reqToken: String?,
        connHostId: String,
        effectiveCwd: String,
        extraDirs: List<String>,
        mcpServers: List<McpServerConfig>,
        preserveSession: Boolean,
        catalogHasSession: Boolean,
        epoch: Long,
        mySelectGen: Long,
    ): String {
        val loadResult = runCatching { nextClient.loadSessionFull(tid, effectiveCwd, extraDirs, mcpServers) }
            .onFailure { if (it is CancellationException) { rt.replayBuffer.discard(tid); throw it } }
        checkConnectStillActive(epoch, mySelectGen, tid)
        val persistedHistory = CancellableHttp.run { WorkspaceClient.fetchSessionHistory(trimmedUrl, reqToken, tid) }
        checkConnectStillActive(epoch, mySelectGen, tid)
        if (loadResult.isSuccess || !persistedHistory?.items.isNullOrEmpty()) {
            val reconciled = rt.commitReconciledFromReplay(tid, loadResult.isSuccess, persistedHistory, mySelectGen, epoch)
                ?: run { checkConnectStillActive(epoch, mySelectGen, tid); throw SessionSwitchSupersededException() }
            val sessionMeta = rt.state.value.sessions.firstOrNull { it.id == tid }
            rt.searchIndex.indexSession(tid, reconciled, connHostId, title = sessionMeta?.title, cwd = sessionMeta?.cwd ?: effectiveCwd)
            return tid
        }
        rt.replayBuffer.discard(tid)
        val hasLocalTimeline = rt.state.value.sessionId == tid && rt.state.value.items.isNotEmpty()
        if (preserveSession && (hasLocalTimeline || catalogHasSession)) {
            rt.state.update { cur ->
                if (rt.isSelectionCurrent(mySelectGen, epoch) && cur.sessionId == tid) {
                    cur.copy(isLoadingSession = false)
                } else {
                    cur
                }
            }
            return tid
        }
        return createFreshConnectSession(nextClient, effectiveCwd, extraDirs, mcpServers, epoch, mySelectGen, "Started a fresh session here")
    }

    @Suppress("LongParameterList")
    private suspend fun createFreshConnectSession(
        nextClient: RedstartClient,
        effectiveCwd: String,
        extraDirs: List<String>,
        mcpServers: List<McpServerConfig>,
        epoch: Long,
        mySelectGen: Long,
        banner: String?,
    ): String {
        checkConnectStillActive(epoch, mySelectGen)
        val freshId = nextClient.newSessionWithSystemPrompt(effectiveCwd, extraDirs, mcpServers, rt.currentSystemPromptAppend())
        checkConnectStillActive(epoch, mySelectGen)
        var outgoingState: RedstartUiState? = null
        rt.state.update { prev ->
            if (!rt.isSelectionCurrent(mySelectGen, epoch)) {
                outgoingState = null
                prev
            } else {
                outgoingState = prev.takeIf { it.sessionId != null && it.sessionId != freshId }
                val next = SessionHistoryReconciler.resetForFreshSession(prev, freshId, effectiveCwd, prev.sessions, banner)
                rt.cachedConfigOptions(epoch, freshId)?.let { opts -> next.copy(configOptions = opts) } ?: next
            }
        }
        outgoingState?.let(rt.draftStore::saveFromState)
        return freshId
    }

    @Suppress("LongParameterList")
    private suspend fun finalizeConnectedSession(
        p: HostConnectParams,
        trimmedUrl: String,
        reqToken: String?,
        connHostId: String,
        currentAgentId: String?,
        effectiveCwd: String,
        activeSession: String,
        epoch: Long,
        isAutoReconnect: Boolean,
    ) {
        if (epoch != rt.connectionEpoch.get()) return
        RedstartNotifications.clearSessionNotification(rt.application, activeSession, connHostId.ifBlank { null })
        rt.reconnectCoordinator.resetAttempts()
        val lateAction = rt.pendingConnectActions.finishConnectAndDrain(epoch)
        if (epoch != rt.connectionEpoch.get()) return
        rt.bus.persistConnection(
            trimmedUrl,
            rt.state.value.hostName,
            effectiveCwd,
            reqToken,
            activeSession,
            epoch,
            currentAgentId,
            !isAutoReconnect && !p.preserveSession,
            rt.state.value.serverHandshake?.hostId ?: p.serverHostId,
            connHostId,
        )
        if (epoch != rt.connectionEpoch.get()) return
        refreshAfterConnected(epoch, activeSession)
        if (lateAction != null) {
            onDispatchLateAction(epoch, lateAction, activeSession)
            return
        }
        dispatchPendingPromptAfterConnect(epoch, trimmedUrl, activeSession)
    }

    private fun refreshAfterConnected(epoch: Long, activeSession: String) {
        rt.refreshSessionsAndWorktrees(expectedEpoch = epoch)
        rt.gitActions.invalidatePendingPoll()
        rt.workspaceInspector.refreshWorkspace(expectedEpoch = epoch)
        rt.panelsCoordinator.refreshPanels(expectedEpoch = epoch)
        rt.sessionRefresher.syncActiveTurns(expectedEpoch = epoch)
        rt.attentionCoordinator.refresh(expectedEpoch = epoch)
        rt.fleet.pullSyncedPrefsAsync()
        UnifiedPushManager.refreshHostPushStatusAsync(
            rt.scope, rt.application, rt.state.value.activeHostId, rt.state.value.url, rt.state.value.token,
        )
        rt.sessionRefresher.refreshQueueForSession(activeSession, expectedEpoch = epoch)
        rt.scheduleIdleBackgroundIndexing(expectedEpoch = epoch)
    }

    internal suspend fun dispatchPendingPromptAfterConnect(epoch: Long, trimmedUrl: String, activeSession: String) {
        if (epoch != rt.connectionEpoch.get()) return
        when (val decision = resolvePendingPromptAfterConnect(rt.pendingPromptAfterConnect, trimmedUrl, activeSession)) {
            PendingPromptDispatchDecision.Ignore -> return
            is PendingPromptDispatchDecision.RestoreMismatch -> {
                if (rt.pendingPromptAfterConnect === decision.prompt) rt.pendingPromptAfterConnect = null
                restoreMismatchedPendingPrompt(epoch, decision.targetSessionId, decision.prompt.text)
            }
            is PendingPromptDispatchDecision.Dispatch -> {
                if (rt.pendingPromptAfterConnect === decision.prompt) rt.pendingPromptAfterConnect = null
                withContext(Dispatchers.Main) {
                    if (epoch != rt.connectionEpoch.get()) return@withContext
                    if (rt.state.value.serverHandshake?.isHardIncompatible() == true) {
                        rt.state.update {
                            it.copy(
                                composerDraft = DraftRestoreReducers.mergeRestoredDraftText(
                                    it.composerDraft,
                                    decision.prompt.text,
                                ),
                            )
                        }
                    } else {
                        rt.bus.sendPrompt(decision.prompt.text, decision.prompt.audioClip)
                    }
                }
            }
        }
    }

    private fun restoreMismatchedPendingPrompt(epoch: Long, targetSessionId: String, promptText: String) {
        var saveToSessionId: String? = null
        var hostId = ""
        val applied = rt.updateStateForEpoch(epoch) { cur ->
            val plan = DraftRestoreReducers.planMismatchedPendingPromptRestore(cur, targetSessionId, promptText)
            saveToSessionId = plan.saveToDraftStoreSessionId
            hostId = cur.activeHostId
            plan.nextState
        }
        if (applied) {
            saveToSessionId?.let { sid -> rt.draftStore.mergeDraft(hostId, sid, promptText) }
        }
    }

    internal sealed interface PendingPromptDispatchDecision {
        data object Ignore : PendingPromptDispatchDecision
        data class Dispatch(val prompt: QueuedPrompt) : PendingPromptDispatchDecision
        data class RestoreMismatch(val prompt: QueuedPrompt, val targetSessionId: String) : PendingPromptDispatchDecision
    }

    internal companion object {
        fun resolvePendingPromptAfterConnect(
            queued: QueuedPrompt?,
            trimmedUrl: String,
            activeSession: String,
        ): PendingPromptDispatchDecision {
            if (queued == null || queued.targetUrl != trimmedUrl) return PendingPromptDispatchDecision.Ignore
            val targetSid = queued.targetSessionId
            return if (targetSid != null && targetSid != activeSession) {
                PendingPromptDispatchDecision.RestoreMismatch(queued, targetSid)
            } else {
                PendingPromptDispatchDecision.Dispatch(queued)
            }
        }
    }

    private fun beginConnectReplayForSession(tid: String, epoch: Long, mySelectGen: Long) {
        val prev = rt.state.value
        val nextDraft = if (prev.sessionId != null && prev.sessionId != tid) {
            rt.draftStore.saveFromState(prev)
            rt.draftStore.get(prev.activeHostId, tid)
        } else {
            null
        }
        val began = rt.replayBuffer.beginIfCurrent(
            targetSessionId = tid,
            state = rt.state,
            isStillCurrent = { rt.isSelectionCurrent(mySelectGen, epoch) },
        ) {
            it.clearUsage().copy(
                sessionId = tid,
                isLoadingSession = true,
                items = if (it.sessionId == tid) it.items else emptyList(),
                planSteps = if (it.sessionId == tid) it.planSteps else emptyList(),
                composerDraft = nextDraft?.text ?: it.composerDraft,
                pendingImages = nextDraft?.images ?: it.pendingImages,
                pendingResources = nextDraft?.resources ?: it.pendingResources,
            )
        }
        if (!began) {
            checkConnectStillActive(epoch, mySelectGen)
            throw SessionSwitchSupersededException()
        }
    }

    private suspend fun commitConnectSuccess(
        epoch: Long,
        mySelectGen: Long,
        nextClient: RedstartClient,
        activeSession: String,
        updatedSessions: List<SessionInfo>,
    ): Boolean {
        val restoredDraft = rt.draftStore.get(rt.state.value.activeHostId, activeSession)
        var committed = false
        rt.state.update { cur ->
            if (!rt.isSelectionCurrent(mySelectGen, epoch) || !rt.clientHolder.isEpochLive(epoch, rt.connectionEpoch::get)) {
                committed = false
                cur
            } else {
                committed = true
                SessionLifecycleReducers.applyConnectSuccess(cur, activeSession, updatedSessions, restoredDraft)
            }
        }
        if (committed) {
            rt.pruneAlreadySentDraft(rt.state.value.activeHostId, activeSession, rt.state.value.items)
            rt.voiceCoordinator.resumeHandsFreeModeListeningIfEligible()
            rt.fleet.resumeHandsFreeModeFleetAlertsIfEligible { epoch == rt.connectionEpoch.get() }
            return true
        }
        if (epoch != rt.connectionEpoch.get() || rt.clientHolder.isCleared) {
            rt.clientHolder.clearIfSame(nextClient)
            disconnectNonCancellable(nextClient)
        } else if (rt.clientHolder.isEpochDisconnected(epoch)) {
            onTeardownDisconnected(epoch, nextClient)
        } else {
            throw SessionSwitchSupersededException()
        }
        return false
    }

    private fun checkConnectStillActive(epoch: Long, mySelectGen: Long, replaySid: String? = null) {
        if (epoch != rt.connectionEpoch.get()) {
            if (replaySid != null) rt.replayBuffer.discard(replaySid)
            throw CancellationException()
        }
        if (mySelectGen != rt.selectSessionGen.get()) {
            if (replaySid != null) rt.replayBuffer.discard(replaySid)
            throw SessionSwitchSupersededException()
        }
    }

    private fun resolveInitializeHandshake(
        epoch: Long,
        connHostId: String,
        initJson: String,
    ): ServerHandshakeEventInfo? {
        val parsed = runCatching { evaluateInitializeCompatibility(initJson) }.getOrNull()
            ?: return rt.state.value.serverHandshake
        if (parsed != rt.state.value.serverHandshake) {
            rt.bus.handleServerHandshake(epoch, connHostId, parsed)
        }
        return parsed
    }
}
