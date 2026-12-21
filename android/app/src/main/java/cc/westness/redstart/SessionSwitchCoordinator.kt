package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.redstart_core.RedstartClient
import uniffi.redstart_core.SessionInfo

/**
 * Owns session selection, agent/host switching, session creation/fork/rename/close/archive/pin,
 * session search, and host profile save/delete mutations.
 */
internal class SessionSwitchCoordinator(
    private val rt: ViewModelRuntime,
) {
    fun selectHostAndSession(
        hostId: String?,
        sessionId: String,
        prefillDraft: String? = null,
        agentId: String? = null,
        fallbackCwd: String? = null,
    ) {
        val rawAgent = agentId?.trim().orEmpty()
        val cleanAgent = if (rawAgent.isEmpty()) null else ServerUrlResolver.sanitizeAgentId(rawAgent) ?: return
        val cur = rt.state.value
        when (val route = HostTargetResolver.resolveHostSessionRoute(cur.savedHosts, cur.activeHostId, hostId)) {
            HostTargetResolver.HostSessionRoute.MissingHost -> {
                RedstartNotifications.clearSessionNotification(rt.application, sessionId, hostId?.trim().orEmpty())
                rt.state.update { it.withBanner("Saved host is no longer available") }
                return
            }
            is HostTargetResolver.HostSessionRoute.SwitchHost -> {
                switchToHostForSession(route.targetHost, sessionId, prefillDraft, cleanAgent, fallbackCwd)
                return
            }
            HostTargetResolver.HostSessionRoute.ActiveHost -> Unit
        }
        if (cleanAgent != null && !cleanAgent.equals(cur.activeAgentId, ignoreCase = true)) {
            RedstartNotifications.clearSessionNotification(rt.application, sessionId, cur.activeHostId.ifBlank { null })
            selectAgentAndSession(cleanAgent, sessionId, cwd = fallbackCwd, prefillDraft = prefillDraft)
            return
        }
        selectSessionById(sessionId, prefillDraft, fallbackCwd = fallbackCwd)
    }

    private fun switchToHostForSession(
        targetHost: SavedHostProfile,
        sessionId: String,
        prefillDraft: String?,
        cleanAgent: String?,
        fallbackCwd: String?,
    ) {
        if (!prefillDraft.isNullOrBlank()) rt.draftStore.mergeDraft(targetHost.id, sessionId, prefillDraft)
        RedstartNotifications.clearSessionNotification(rt.application, sessionId, targetHost.id)
        val targetUrl = cleanAgent?.let { ServerUrlResolver.wsUrlForHostAndAgent(targetHost.url, it) } ?: targetHost.url
        val targetCwd = fallbackCwd?.takeIf { it.isNotBlank() } ?: targetHost.defaultCwd
        rt.bus.connectInternal(
            HostConnectParams(
                url = targetUrl,
                cwd = targetCwd,
                token = targetHost.token,
                hostName = targetHost.name,
                preferredSessionId = sessionId,
                targetHostId = targetHost.id,
                serverHostId = targetHost.serverHostId,
                explicitSessionTarget = true,
            ),
        )
    }

    fun selectSessionById(sessionId: String, prefillDraft: String? = null, fallbackCwd: String? = null) {
        if (sessionId.isBlank()) return
        val hostId = rt.state.value.activeHostId
        val draft = prefillDraft?.takeIf { it.isNotBlank() }
        if (draft != null) rt.draftStore.mergeDraft(hostId, sessionId, draft)
        RedstartNotifications.clearSessionNotification(rt.application, sessionId, hostId.ifBlank { null })
        rt.state.update { cur ->
            val base = SessionHistoryReconciler.clearSessionAttention(cur, sessionId)
            if (draft == null || (base.sessionId != sessionId && base.sessionId != null)) base
            else base.copy(composerDraft = DraftRestoreReducers.mergeRestoredDraftText(base.composerDraft, draft))
        }
        val cur = rt.state.value
        val targetCwd = fallbackCwd?.takeIf { it.isNotBlank() } ?: cur.cwd
        if (!rt.bus.ensureConnectedOrDefer(PendingPostConnectAction.SelectSession(sessionId), targetCwd, sessionId)) {
            return
        }
        if (cur.sessionId == sessionId) return
        val existing = cur.sessions.firstOrNull { it.id == sessionId }
        selectSession(existing ?: SessionInfo(id = sessionId, title = null, cwd = targetCwd))
    }

    fun selectAgent(
        agent: ServerAgentInfo,
        targetSessionId: String? = null,
        targetCwd: String? = null,
        prefillDraft: String? = null,
    ) {
        val s = rt.state.value
        val validAgentId = ServerUrlResolver.sanitizeAgentId(agent.id) ?: return
        if (s.url.isBlank()) return
        rt.voiceCoordinator.stopActiveVoice()
        rt.draftStore.saveFromState(s)
        val nextUrl = ServerUrlResolver.buildAgentWsUrl(s.url, agent.wsPath)
        val desiredSid = targetSessionId?.takeIf { it.isNotBlank() }
            ?: rt.hostManager.savedSessionForAgent(s.activeHostId, validAgentId)?.takeIf { it !in s.archivedSessionIds }
        if (!prefillDraft.isNullOrBlank() && !desiredSid.isNullOrBlank()) {
            rt.draftStore.mergeDraft(s.activeHostId, desiredSid, prefillDraft)
        }
        val effectiveCwd = targetCwd?.takeIf { it.isNotBlank() } ?: s.cwd
        s.activeAgentId?.let { curId ->
            s.sessionId?.let { sid -> rt.hostManager.rememberAgentSession(s.activeHostId, curId, sid) }
        }
        rt.bus.connectInternal(
            HostConnectParams(
                url = nextUrl,
                cwd = effectiveCwd,
                token = s.token,
                hostName = s.hostName,
                preferredSessionId = desiredSid,
                explicitSessionTarget = !targetSessionId.isNullOrBlank(),
                targetHostId = s.activeHostId,
            ),
        )
    }

    fun selectAgentAndSession(
        agentId: String?,
        sessionId: String,
        cwd: String? = null,
        prefillDraft: String? = null,
    ) {
        val rawAgent = agentId?.trim().orEmpty()
        if (rawAgent.isEmpty() || rawAgent.equals(rt.state.value.activeAgentId, ignoreCase = true)) {
            selectSessionById(sessionId, prefillDraft = prefillDraft, fallbackCwd = cwd)
            return
        }
        val cleanAgent = ServerUrlResolver.sanitizeAgentId(rawAgent) ?: return
        val matched = rt.state.value.availableAgents.firstOrNull { it.id.equals(cleanAgent, ignoreCase = true) }
            ?: ServerAgentInfo(
                id = cleanAgent,
                label = cleanAgent,
                command = "",
                running = true,
                wsPath = "/acp/${ServerUrlResolver.encodePathSegment(cleanAgent)}",
            )
        selectAgent(matched, targetSessionId = sessionId, targetCwd = cwd, prefillDraft = prefillDraft)
    }

    fun selectSession(session: SessionInfo) {
        val previousState = rt.state.value
        val targetCwd = session.cwd ?: previousState.cwd
        val activeHost = previousState.activeHostId.ifBlank { null }
        val alreadyActive = previousState.isConnected &&
            !rt.pendingConnectActions.isConnectInFlight() &&
            previousState.sessionId == session.id &&
            (previousState.isLoadingSession || previousState.items.isNotEmpty())
        if (alreadyActive) {
            RedstartNotifications.clearSessionNotification(rt.application, session.id, activeHost)
            rt.state.update { SessionHistoryReconciler.clearSessionAttention(it, session.id) }
            return
        }
        if (!rt.bus.ensureConnectedOrDefer(PendingPostConnectAction.SelectSession(session.id), targetCwd, session.id)) {
            return
        }
        val activeClient = rt.client ?: return
        rt.draftStore.saveFromState(previousState)
        val nextDraft = rt.draftStore.get(previousState.activeHostId, session.id)
        rt.pendingConnectActions.clearPending()
        val myGen = rt.selectSessionGen.incrementAndGet()
        val myEpoch = rt.connectionEpoch.get()
        rt.selectSessionJob?.cancel()
        rt.silentSnapshotGate.cancelAndReset()
        rt.bgIndexer.cancel()
        rt.voiceCoordinator.stopActiveVoice()
        rt.stopTurnServiceIf { !NotificationQuickReply.hasActiveBackgroundReplies() }
        RedstartNotifications.clearSessionNotification(rt.application, session.id, activeHost)
        rt.catalogRevTracker.beginSnapshotSession(session.id, expectedEpoch = myEpoch)
        rt.replayBuffer.begin(session.id)
        rt.state.update {
            SessionHistoryReconciler.withWorkspaceCwd(
                SessionHistoryReconciler.clearSessionAttention(it, session.id).clearUsage(),
                targetCwd,
            ).copy(
                sessionId = session.id,
                items = emptyList(),
                isLoadingSession = true,
                planSteps = emptyList(),
                isGenerating = false,
                activityLabel = "Loading session…",
                composerDraft = nextDraft.text,
                pendingImages = nextDraft.images,
                pendingResources = nextDraft.resources,
                queuedPrompts = rt.promptQueueStore.forSession(session.id),
            )
        }
        rt.selectSessionJob = rt.scope.launch(Dispatchers.IO) {
            loadSessionSnapshotOrFallback(activeClient, session.id, targetCwd, previousState, myGen, myEpoch)
        }
    }

    @Suppress("LongParameterList")
    private suspend fun loadSessionSnapshotOrFallback(
        activeClient: RedstartClient,
        sessionId: String,
        targetCwd: String,
        previousState: RedstartUiState,
        myGen: Long,
        myEpoch: Long,
    ) {
        val snapshot = openUsableSessionSnapshot(
            previousState.url,
            previousState.token,
            sessionId,
            previousState.activeAgentId,
            targetCwd,
            rt.parsedMcpServers(),
        )
        if (!rt.isSelectionCurrent(myGen, myEpoch)) return
        if (snapshot != null) {
            val committed = rt.commitSnapshotFromReplay(sessionId, snapshot, myGen, myEpoch) ?: return
            indexSessionWithMeta(previousState, sessionId, committed, snapshot.cwd ?: targetCwd)
            if (!rt.isSelectionCurrent(myGen, myEpoch)) return
            finishSessionSelectionUi(previousState, sessionId, snapshot.cwd?.takeIf { it.isNotBlank() } ?: targetCwd, myEpoch)
            return
        }
        val loadResult = runCatching {
            activeClient.loadSessionFull(sessionId, targetCwd, rt.parsedAdditionalDirs(), rt.parsedMcpServers())
        }.onFailure {
            if (it is CancellationException) {
                rt.replayBuffer.discard(sessionId)
                throw it
            }
        }
        if (!rt.isSelectionCurrent(myGen, myEpoch)) return
        val persistedHistory = previousState.url.takeIf { it.isNotBlank() }?.let {
            CancellableHttp.run { WorkspaceClient.fetchSessionHistory(it, previousState.token, sessionId) }
        }
        if (!rt.isSelectionCurrent(myGen, myEpoch)) return
        completeSessionSelection(sessionId, targetCwd, previousState, loadResult, persistedHistory, myGen, myEpoch)
    }

    private fun finishSessionSelectionUi(
        previousState: RedstartUiState,
        sessionId: String,
        cwd: String,
        myEpoch: Long,
    ) {
        rt.bus.persistConnection(
            previousState.url, previousState.hostName, cwd, previousState.token, sessionId,
            myEpoch, previousState.activeAgentId, true, null, null,
        )
        rt.gitActions.invalidatePendingPoll()
        rt.workspaceInspector.refreshWorkspace(expectedEpoch = myEpoch)
        rt.panelsCoordinator.refreshPanels(expectedEpoch = myEpoch)
        rt.worktrees.refreshAll(expectedEpoch = myEpoch)
        rt.sessionRefresher.refreshQueueForSession(sessionId, expectedEpoch = myEpoch)
        rt.sessionRefresher.syncActiveTurns(expectedEpoch = myEpoch)
        rt.stopTurnServiceIfIdle()
    }

    @Suppress("LongParameterList")
    private fun completeSessionSelection(
        sessionId: String,
        targetCwd: String,
        previousState: RedstartUiState,
        loadResult: Result<String>,
        persistedHistory: SessionHistoryUi?,
        myGen: Long,
        myEpoch: Long,
    ) {
        if (loadResult.isSuccess || !persistedHistory?.items.isNullOrEmpty()) {
            val reconciled = rt.commitReconciledFromReplay(sessionId, loadResult.isSuccess, persistedHistory, myGen, myEpoch) ?: return
            indexSessionWithMeta(previousState, sessionId, reconciled, targetCwd)
            if (!rt.isSelectionCurrent(myGen, myEpoch)) return
            finishSessionSelectionUi(previousState, sessionId, targetCwd, myEpoch)
        } else {
            val errMsg = loadResult.exceptionOrNull()?.let(::formatRedstartError) ?: "unknown error"
            rt.replayBuffer.rollbackSelection(rt.state, sessionId, previousState, errMsg) {
                rt.isSelectionCurrent(myGen, myEpoch)
            }
        }
    }

    private fun indexSessionWithMeta(prev: RedstartUiState, sid: String, items: List<TimelineItem>, fallbackCwd: String) {
        val meta = prev.sessions.firstOrNull { it.id == sid }
        rt.searchIndex.indexSession(sid, items, prev.activeHostId, title = meta?.title, cwd = meta?.cwd ?: fallbackCwd)
    }

    fun clearCurrentSession() {
        val s = rt.state.value
        if (s.isGenerating) rt.bus.cancelActiveTurn()
        val sid = s.sessionId
        if (sid != null && s.items.isNotEmpty()) {
            val session = s.sessions.firstOrNull { it.id == sid } ?: SessionInfo(id = sid, title = null, cwd = s.cwd)
            updateSessionFlag(session.id, archived = true)
        }
        startNewSessionInCwd(s.cwd)
    }

    fun renameCurrentSession(newTitle: String) {
        val s = rt.state.value
        val sid = s.sessionId ?: return
        val clean = newTitle.trim().ifEmpty { return }
        rt.state.update { cur ->
            cur.copy(sessions = cur.sessions.map { if (it.id == sid) it.copy(title = clean) else it })
        }
        if (s.url.isNotBlank()) {
            rt.scope.launch(Dispatchers.IO) { WorkspaceClient.upsertSessionMeta(s.url, s.token, sid, title = clean) }
        }
    }

    fun startNewSessionInCwd(targetCwd: String) = startNewSessionInCwdInternal(targetCwd, null)

    suspend fun startNewSessionInCwdForWorktree(targetCwd: String): Result<String> =
        CompletableDeferred<Result<String>>().also { startNewSessionInCwdInternal(targetCwd, it) }.await()

    private fun commitNewSessionState(myGen: Long, myEpoch: Long, id: String, cleanCwd: String): Boolean {
        var committed = false
        rt.state.update { s ->
            if (!rt.isSelectionCurrent(myGen, myEpoch)) {
                committed = false
                s
            } else {
                committed = true
                val sessions = mergeSessionsPreservingActive(s.sessions, s.sessions, id, cleanCwd)
                val next = SessionHistoryReconciler.resetForFreshSession(s, id, cleanCwd, sessions)
                rt.cachedConfigOptions(myEpoch, id)?.let { next.copy(configOptions = it) } ?: next
            }
        }
        return committed
    }

    private fun startNewSessionInCwdInternal(targetCwd: String, result: CompletableDeferred<Result<String>>?) {
        val cur = rt.state.value
        val cleanTarget = targetCwd.trim().ifEmpty { null }
        val cleanCwd = cleanTarget ?: cur.cwd
        if (result == null && !rt.bus.ensureConnectedOrDefer(PendingPostConnectAction.StartNewSession(cleanTarget), cleanCwd, null)) return
        val activeClient = rt.client?.takeIf { result == null || cur.isConnected }
        if (activeClient == null) {
            result?.complete(Result.failure(IllegalStateException("Not connected to host")))
            return
        }
        rt.voiceCoordinator.stopActiveVoice()
        rt.bgIndexer.cancel()
        rt.draftStore.saveFromState(cur)
        rt.selectSessionJob?.cancel()
        rt.silentSnapshotGate.cancelAndReset()
        rt.replayBuffer.discard()
        val myGen = rt.selectSessionGen.incrementAndGet()
        val myEpoch = rt.connectionEpoch.get()
        rt.selectSessionJob = rt.scope.launch(Dispatchers.IO) {
            runCatching {
                val id = activeClient.newSessionWithSystemPrompt(
                    cleanCwd, rt.parsedAdditionalDirs(), rt.parsedMcpServers(), rt.currentSystemPromptAppend(),
                )
                if (!commitNewSessionState(myGen, myEpoch, id, cleanCwd)) error("Session superseded")
                rt.stopTurnServiceIfIdle()
                rt.bus.persistConnection(cur.url, cur.hostName, cleanCwd, cur.token, id, myEpoch, cur.activeAgentId)
                rt.refreshSessionsAndWorktrees(expectedEpoch = myEpoch)
                result?.complete(Result.success(id))
            }.onFailure { err ->
                result?.complete(Result.failure(err))
                if (err is CancellationException) throw err
                rt.state.update { s ->
                    if (!rt.isSelectionCurrent(myGen, myEpoch)) s
                    else s.withBanner("Failed to create session: ${formatRedstartError(err)}").copy(isLoadingSession = false)
                }
            }
        }.also { job ->
            result?.let { d -> job.invokeOnCompletion { e -> d.complete(Result.failure(e ?: IllegalStateException("Cancelled"))) } }
        }
    }

    private fun commitForkedSessionState(
        myGen: Long,
        myEpoch: Long,
        forkedId: String,
        targetCwd: String,
        sameSession: Boolean,
    ): Boolean {
        var committed = false
        rt.state.update { state ->
            if (!rt.isSelectionCurrent(myGen, myEpoch)) {
                committed = false
                state
            } else {
                committed = true
                val sessions = mergeSessionsPreservingActive(state.sessions, state.sessions, forkedId, targetCwd)
                val next = if (sameSession) {
                    SessionHistoryReconciler.withWorkspaceCwd(state.withBanner("Forked session"), targetCwd).copy(
                        sessionId = forkedId,
                        sessions = sessions,
                        isLoadingSession = false,
                        isGenerating = false,
                        activityLabel = null,
                        queuedPrompts = emptyList(),
                    )
                } else {
                    SessionHistoryReconciler.resetForFreshSession(state, forkedId, targetCwd, sessions, "Forked session")
                }
                rt.cachedConfigOptions(myEpoch, forkedId)?.let { next.copy(configOptions = it) } ?: next
            }
        }
        return committed
    }

    fun forkSession(session: SessionInfo) {
        if (!rt.bus.ensureConnectedOrDefer(PendingPostConnectAction.ForkSession(session), rt.state.value.cwd, rt.state.value.sessionId)) return
        val activeClient = rt.client ?: return
        rt.pendingConnectActions.clearPending()
        rt.voiceCoordinator.stopActiveVoice()
        rt.bgIndexer.cancel()
        val snap = rt.state.value
        val prevSid = snap.sessionId
        val targetCwd = session.cwd ?: snap.cwd
        rt.selectSessionJob?.cancel()
        rt.silentSnapshotGate.cancelAndReset()
        val myGen = rt.selectSessionGen.incrementAndGet()
        val myEpoch = rt.connectionEpoch.get()
        rt.replayBuffer.discard()
        rt.selectSessionJob = rt.scope.launch(Dispatchers.IO) {
            runCatching {
                val forkedId = activeClient.forkSession(session.id, targetCwd, rt.parsedAdditionalDirs(), rt.parsedMcpServers())
                if (!rt.isSelectionCurrent(myGen, myEpoch)) return@launch
                val sameSession = session.id == prevSid
                if (!commitForkedSessionState(myGen, myEpoch, forkedId, targetCwd, sameSession)) return@launch
                rt.stopTurnServiceIfIdle()
                rt.bus.persistConnection(snap.url, snap.hostName, targetCwd, snap.token, forkedId, myEpoch, snap.activeAgentId)
                rt.refreshSessionsAndWorktrees(expectedEpoch = myEpoch)
                if (!sameSession) {
                    withContext(Dispatchers.Main) {
                        if (rt.isSelectionCurrent(myGen, myEpoch)) {
                            selectSession(SessionInfo(id = forkedId, title = session.title, cwd = targetCwd))
                        }
                    }
                }
            }.onFailure { err ->
                if (err is CancellationException) throw err
                rt.state.update { state ->
                    if (!rt.isSelectionCurrent(myGen, myEpoch)) state
                    else state.withBanner("Couldn't fork session: ${formatRedstartError(err)}").copy(isLoadingSession = false)
                }
            }
        }
    }

    fun closeSession(session: SessionInfo) {
        val activeClient = rt.client ?: return
        val myEpoch = rt.connectionEpoch.get()
        rt.scope.launch(Dispatchers.IO) {
            runCatching { activeClient.closeSession(session.id) }.onFailure { err ->
                if (err is CancellationException) throw err
                if (myEpoch == rt.connectionEpoch.get()) {
                    rt.state.update { it.withBanner("Couldn't close session: ${formatRedstartError(err)}") }
                }
                return@launch
            }
            if (myEpoch != rt.connectionEpoch.get()) return@launch
            rt.draftStore.remove(rt.state.value.activeHostId, session.id)
            val isStillActive = rt.state.value.sessionId == session.id
            rt.state.update { cur ->
                SessionHistoryReconciler.clearSessionAttention(cur, session.id).copy(
                    sessions = cur.sessions.filterNot { it.id == session.id },
                    sessionCatalogMeta = cur.sessionCatalogMeta - session.id,
                )
            }
            if (isStillActive) {
                withContext(Dispatchers.Main) {
                    if (myEpoch == rt.connectionEpoch.get()) startNewSessionInCwd(rt.state.value.cwd)
                }
            } else {
                rt.refreshSessionsAndWorktrees(expectedEpoch = myEpoch)
            }
        }
    }

    fun updateSessionFlag(
        sessionId: String,
        pinned: Boolean? = null,
        archived: Boolean? = null,
        onSynced: (() -> Unit)? = null,
    ) {
        val cur = rt.state.value
        val nextPinned = pinned?.let { if (it) cur.pinnedSessionIds + sessionId else cur.pinnedSessionIds - sessionId } ?: cur.pinnedSessionIds
        val nextArchived = archived?.let { if (it) cur.archivedSessionIds + sessionId else cur.archivedSessionIds - sessionId } ?: cur.archivedSessionIds
        rt.hostManager.updateActiveHost { it.copy(pinnedSessionIds = nextPinned, archivedSessionIds = nextArchived) }
        rt.state.update { it.copy(pinnedSessionIds = nextPinned, archivedSessionIds = nextArchived) }
        if (cur.url.isNotBlank()) {
            rt.scope.launch(Dispatchers.IO) {
                WorkspaceClient.upsertSessionMeta(cur.url, cur.token, sessionId, pinned = pinned, archived = archived)
                if (onSynced != null) withContext(Dispatchers.Main) { onSynced() }
            }
        } else {
            onSynced?.invoke()
        }
    }
}
