package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.update
import uniffi.redstart_core.McpServerConfig
import uniffi.redstart_core.RedstartClient

internal fun ViewModelRuntime.hasActiveLocalPromptFor(sessionId: String?): Boolean =
    sessionId != null &&
        activePromptJob?.let { !it.isCompleted && !it.isCancelled } == true &&
        activePromptOwner.get()?.sessionId == sessionId

internal fun ViewModelRuntime.isSelectionCurrent(myGen: Long, myEpoch: Long): Boolean =
    myGen == selectSessionGen.get() && myEpoch == connectionEpoch.get()

internal fun ViewModelRuntime.isStaleTurn(myTurnGen: Long, myEpoch: Long): Boolean =
    myTurnGen != turnGeneration.get() || myEpoch != connectionEpoch.get()

internal fun ViewModelRuntime.sameSessionContext(epoch: Long, selectGen: Long, sessionId: String?): Boolean =
    epoch == connectionEpoch.get() && selectGen == selectSessionGen.get() && state.value.sessionId == sessionId

internal inline fun ViewModelRuntime.updateStateForEpoch(
    epoch: Long,
    crossinline transform: (RedstartUiState) -> RedstartUiState,
): Boolean {
    var applied = false
    state.update { cur ->
        if (epoch != connectionEpoch.get()) {
            applied = false
            cur
        } else {
            applied = true
            transform(cur)
        }
    }
    return applied
}

internal fun ViewModelRuntime.matchesActiveSession(eventSessionId: String): Boolean {
    val current = state.value.sessionId ?: return false
    return eventSessionId.isBlank() || current == eventSessionId
}

internal fun ViewModelRuntime.matchesActiveSessionForEpoch(epoch: Long, eventSessionId: String): Boolean =
    epoch == connectionEpoch.get() && matchesActiveSession(eventSessionId)

internal fun ViewModelRuntime.activeSessionTitle(): String {
    val s = state.value
    return s.sessions.firstOrNull { it.id == s.sessionId }?.title?.takeIf { it.isNotBlank() } ?: s.hostName
}

internal fun ViewModelRuntime.sessionTitleFor(sessionId: String): String =
    sessionTitleIn(state.value, sessionId)

internal fun sessionTitleIn(s: RedstartUiState, sessionId: String): String =
    s.sessions.firstOrNull { it.id == sessionId }?.title?.takeIf { it.isNotBlank() }
        ?: s.hostName.ifBlank { "Redstart" }

internal fun ViewModelRuntime.parsedAdditionalDirs(raw: String = state.value.additionalDirs): List<String> =
    RedstartPrefsStore.parseAdditionalDirs(raw)

internal fun ViewModelRuntime.parsedMcpServers(raw: String = state.value.mcpServersRaw): List<McpServerConfig> =
    RedstartPrefsStore.parseMcpServers(raw)

internal fun ViewModelRuntime.currentSystemPromptAppend(): String? =
    if (state.value.conciseModeEnabled) ElicitationStateReducers.CONCISE_MODE_SYSTEM_PROMPT else null

internal fun ViewModelRuntime.showBgBanner(): Boolean =
    !RedstartNotifications.areAlertNotificationsEnabled(application)

internal fun ViewModelRuntime.startTurnService(status: String, allowFromNotificationAction: Boolean = false) {
    val s = state.value
    if (!UnifiedPushManager.shouldStartTurnService(application, s, allowFromNotificationAction)) return
    val started = RedstartTurnService.startOrUpdate(
        application,
        activeSessionTitle(),
        status,
        allowFromNotificationAction = allowFromNotificationAction,
        hostId = s.activeHostId.ifBlank { null },
    )
    if (started) syncTurnServiceInteractiveStatus()
}

internal fun ViewModelRuntime.syncTurnServiceInteractiveStatus() {
    RedstartTurnService.updateIfRunning(application) {
        val cur = state.value
        if (!cur.isGenerating) return@updateIfRunning null
        val title = cur.sessions.firstOrNull { it.id == cur.sessionId }?.title?.takeIf { it.isNotBlank() } ?: cur.hostName
        RedstartTurnService.NotificationState(
            title = title,
            status = NotificationLiveUpdates.resolveTurnStatusAfterInteractiveChange(cur.items, cur.activityLabel),
            hostId = cur.activeHostId.ifBlank { null },
        )
    }
}

internal fun ViewModelRuntime.stopTurnService() = RedstartTurnService.stop(application)

internal fun ViewModelRuntime.stopTurnServiceIf(shouldStop: () -> Boolean) =
    RedstartTurnService.stopIf(application, shouldStop)

internal fun ViewModelRuntime.stopTurnServiceIfIdle() = stopTurnServiceIf {
    val s = state.value
    !s.isConnected || (!s.isGenerating && !NotificationQuickReply.hasActiveBackgroundReplies())
}

@Suppress("LongParameterList")
internal fun ViewModelRuntime.notifyAwaiting(
    sessionId: String,
    title: String,
    preview: String,
    isQuestion: Boolean,
    isActive: Boolean,
    allowQuickReply: Boolean = true,
    hostId: String = state.value.activeHostId,
    epoch: Long? = null,
    agentId: String? = state.value.activeAgentId,
) {
    if (epoch != null && epoch != connectionEpoch.get()) return
    val s = state.value
    if (epoch != null && s.activeHostId != hostId) return
    RedstartNotifications.notifyAwaitingResponse(
        application,
        sessionId,
        title,
        preview,
        isQuestion,
        isActive,
        allowQuickReply = allowQuickReply,
        hostId = hostId.ifBlank { null },
        hostName = hostManager.notificationHostSubText(s),
        agentId = agentId?.takeIf { it.isNotBlank() },
    )
}

internal fun ViewModelRuntime.mutateTimeline(
    epoch: Long,
    eventSessionId: String = "",
    clearsBufferedTurnFinished: Boolean = false,
    mutator: (MutableList<TimelineItem>) -> Unit,
    uiUpdater: (RedstartUiState, List<TimelineItem>) -> RedstartUiState = { cur, list -> cur.copy(items = list) },
): Boolean {
    val wasGenerating = state.value.isGenerating
    val appliedLive = replayBuffer.mutateTimeline(
        state,
        eventSessionId,
        clearsBufferedTurnFinished,
        { epoch == connectionEpoch.get() },
        mutator,
        uiUpdater,
    )
    if (clearsBufferedTurnFinished && appliedLive && epoch == connectionEpoch.get()) {
        voiceCoordinator.onIncomingTurnActivity(wasGenerating)
    }
    return appliedLive
}

internal fun ViewModelRuntime.commitSnapshotFromReplay(
    sessionId: String,
    snapshot: SessionSnapshotUi,
    myGen: Long,
    myEpoch: Long,
): List<TimelineItem>? = replayBuffer.commitSnapshotItems(state, sessionId, snapshot) {
    isSelectionCurrent(myGen, myEpoch)
}

internal fun ViewModelRuntime.commitReconciledFromReplay(
    sessionId: String,
    useReplay: Boolean,
    persistedHistory: SessionHistoryUi?,
    myGen: Long,
    myEpoch: Long,
): List<TimelineItem>? = replayBuffer.commitReconciled(state, sessionId, useReplay, persistedHistory) {
    isSelectionCurrent(myGen, myEpoch)
}

internal suspend fun openUsableSessionSnapshot(
    wsUrl: String,
    token: String?,
    sessionId: String,
    agentId: String?,
    cwd: String,
    mcpServers: List<McpServerConfig>,
): SessionSnapshotUi? = CancellableHttp.run {
    SessionHostApi.openSession(wsUrl, token, sessionId, agentId, cwd, mcpServers)
}?.takeIf { it.loadedFromAgent || it.items.isNotEmpty() }

internal fun ViewModelRuntime.scheduleIdleBackgroundIndexing(expectedEpoch: Long = connectionEpoch.get()) {
    if (expectedEpoch != connectionEpoch.get()) return
    bgIndexer.schedule(
        expectedEpoch = expectedEpoch,
        currentEpoch = connectionEpoch::get,
        clientProvider = { client },
        stateProvider = { state.value },
        additionalDirsProvider = { parsedAdditionalDirs() },
        mcpServersProvider = { parsedMcpServers() },
    )
}

internal fun ViewModelRuntime.refreshSessionsAndWorktrees(expectedEpoch: Long? = null) {
    sessionRefresher.refreshSessions(expectedEpoch)
    worktrees.refreshAll(expectedEpoch)
}

internal fun ViewModelRuntime.teardownActiveHostScopedResourcesLocked() {
    workspaceInspector.cancelAll()
    gitActions.resetForHostChange()
    worktrees.cancelAndReset()
    attentionCoordinator.clear()
    fleet.clear()
    hostManager.cancelDiscovery()
    searchJob?.cancel()
    serverSelfUpdate.cancelForHostSwitch()
    notifiedQuestionToolIds.clear()
    pendingPromptAfterConnect = null
    promptQueueStore.clear()
    cancelledPendingQueueIds.clear()
}

internal fun ViewModelRuntime.teardownActiveHostEpochLocked(reason: String): RedstartClient? {
    val nextEpoch = connectionEpoch.incrementAndGet()
    selectSessionGen.incrementAndGet()
    turnGeneration.incrementAndGet()
    pendingConnectActions.resetForTeardown(nextEpoch)
    bgIndexer.cancel()
    reconnectCoordinator.cancel(resetAttempts = true)
    connectJob?.cancel()
    selectSessionJob?.cancel()
    silentSnapshotGate.cancelAndReset()
    replayBuffer.discard()
    activePromptOwner.set(null)
    activePromptJob?.cancel(CancellationException(reason))
    stopTurnService()
    teardownActiveHostScopedResourcesLocked()
    return clientHolder.takeForDisconnect()
}
