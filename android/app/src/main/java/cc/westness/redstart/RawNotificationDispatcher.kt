package cc.westness.redstart

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import uniffi.redstart_core.CoreRawNotification
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.RedstartEvent
import uniffi.redstart_core.coreClassifyRawNotification

/**
 * Dispatches Redstart-specific raw JSON-RPC notifications classified by Rust's shared
 * `coreClassifyRawNotification` (`_redstart_interactive_resolved` and `redstart/phone_action`).
 */
internal class RawNotificationDispatcher(
    private val rt: ViewModelRuntime,
) {
    fun handleRawNotification(epoch: Long, connHostId: String, rawJson: String) {
        if (epoch != rt.connectionEpoch.get()) return
        when (val classified = coreClassifyRawNotification(rawJson)) {
            is CoreRawNotification.InteractiveResolved -> handleInteractiveResolved(epoch, connHostId, classified)
            CoreRawNotification.AttentionChanged -> rt.attentionCoordinator.refresh(expectedEpoch = epoch)
            is CoreRawNotification.Notify -> handleNotifyAndRefresh(epoch, connHostId, classified)
            is CoreRawNotification.TurnFinished -> handleRemoteTurnFinishedAndRead(epoch, connHostId, classified)
            is CoreRawNotification.TurnTelemetry -> handleRawTurnTelemetry(epoch, classified.rawParamsJson)
            is CoreRawNotification.ActiveTurnsChanged -> handleActiveTurnsAndRefresh(epoch, classified.sessionId)
            CoreRawNotification.RefreshSessions -> handleRefreshSessionsAction(epoch)
            is CoreRawNotification.SessionCatalogChanged -> handleSessionCatalogChanged(epoch, classified)
            CoreRawNotification.RefreshSchedules -> rt.workspaceInspector.refreshSchedules(expectedEpoch = epoch)
            is CoreRawNotification.RefreshQueue -> handleRefreshQueueAction(epoch, classified.sessionId)
            is CoreRawNotification.QueuedDispatched -> onQueuedPromptDispatched(epoch, classified)
            is CoreRawNotification.SteerFailed -> handleSteerFailed(epoch, classified)
            CoreRawNotification.RefreshState -> handlePhoneRefreshState(epoch, connHostId)
            is CoreRawNotification.SuggestTerminalCommand -> {
                val ev = PhoneBridgeEvent.SuggestTerminalCommand(
                    PendingSuggestedTerminalCommand(
                        command = classified.command,
                        reason = classified.reason,
                        cwd = classified.cwd,
                        sessionId = classified.sessionId,
                    ),
                )
                rt.updateStateForEpoch(epoch) { applyPhoneBridgeEventToState(it, ev) }
            }
            is CoreRawNotification.PanelsChanged -> {
                rt.panelsCoordinator.handlePanelsChanged(epoch, classified.sessionId, classified.reason)
            }
            is CoreRawNotification.PtyTabsChanged -> {
                rt.updateStateForEpoch(epoch) { applyPtyTabsChangedToState(it, classified) }
            }
            is CoreRawNotification.VirtualDisplayTakeover -> handleVirtualDisplayTakeover(epoch, connHostId, classified)
            is CoreRawNotification.VirtualDisplayChanged -> rt.updateStateForEpoch(epoch, ::applyVirtualDisplayChangedToState)
            is CoreRawNotification.PhoneBridge -> handleRawPhoneBridge(epoch, classified.rawParamsJson)
            CoreRawNotification.Ignored -> Unit
        }
    }

    private fun handleNotifyAndRefresh(epoch: Long, connHostId: String, ev: CoreRawNotification.Notify) {
        handlePhoneNotify(epoch, connHostId, ev)
        rt.attentionCoordinator.refresh(expectedEpoch = epoch)
    }

    private fun handleRemoteTurnFinishedAndRead(epoch: Long, connHostId: String, ev: CoreRawNotification.TurnFinished) {
        if (rt.bgIndexer.isIndexing(ev.sessionId, epoch)) return
        onRemoteTurnFinished(epoch, connHostId, ev.sessionId, ev.stopReason)
        rt.attentionCoordinator.markActiveSessionReadIfForeground(ev.sessionId, expectedEpoch = epoch)
    }

    private fun handleRawTurnTelemetry(epoch: Long, rawParamsJson: String) {
        runCatching { JSONObject(rawParamsJson) }.getOrNull()?.let { rt.sessionRefresher.applyLiveTurnTelemetry(epoch, it) }
    }

    private fun handleActiveTurnsAndRefresh(epoch: Long, sessionId: String) {
        handleActiveTurnsChanged(epoch, sessionId)
        rt.attentionCoordinator.refresh(expectedEpoch = epoch)
    }

    private fun handleRefreshSessionsAction(epoch: Long) {
        rt.refreshSessionsAndWorktrees(expectedEpoch = epoch)
        rt.sessionRefresher.syncActiveTurns(expectedEpoch = epoch)
        rt.attentionCoordinator.refresh(expectedEpoch = epoch)
    }

    private fun handleSessionCatalogChanged(epoch: Long, ev: CoreRawNotification.SessionCatalogChanged) {
        if (epoch != rt.connectionEpoch.get()) return
        val rev = ev.rev.toLong().coerceAtLeast(0L)
        val decision = rt.catalogRevTracker.evaluatePush(rev, ev.reason, expectedEpoch = epoch)
        if (decision.stale) return
        val delta = CatalogRevTracker.parseSessionDelta(ev.sessionJson)
        rt.updateStateForEpoch(epoch) { cur ->
            val withDelta = if (delta != null) {
                CatalogRevTracker.applyOptimisticDelta(cur, ev.reason, ev.agentId, ev.hostId, delta)
            } else {
                cur
            }
            if (decision.shouldRefreshFleet) {
                val nextPushRev = if (rev > withDelta.catalogPushRev) rev else withDelta.catalogPushRev + 1L
                withDelta.copy(catalogPushRev = nextPushRev)
            } else {
                withDelta
            }
        }
        if (decision.shouldRefreshCatalog) rt.refreshSessionsAndWorktrees(expectedEpoch = epoch)
        if (decision.shouldSyncActiveTurns) rt.sessionRefresher.syncActiveTurns(expectedEpoch = epoch)
        if (decision.shouldRefreshAttention) rt.attentionCoordinator.refresh(expectedEpoch = epoch)
    }

    private fun handleRefreshQueueAction(epoch: Long, sessionId: String) {
        rt.sessionRefresher.refreshQueueForSession(sessionId.ifBlank { rt.state.value.sessionId }, expectedEpoch = epoch)
    }

    private fun handleRawPhoneBridge(epoch: Long, rawParamsJson: String) {
        runCatching { JSONObject(rawParamsJson) }.getOrNull()?.let { applyPhoneBridgeEvent(epoch, it) }
    }

    private fun handleSteerFailed(epoch: Long, ev: CoreRawNotification.SteerFailed) {
        val applied = rt.updateStateForEpoch(epoch) {
            SessionLifecycleReducers.applySteerFailed(it, ev.sessionId, ev.error)
        }
        if (applied) {
            rt.stopTurnServiceIfIdle()
            rt.sessionRefresher.syncActiveTurns(expectedEpoch = epoch)
        }
    }

    fun handleInteractiveResolvedEvent(
        epoch: Long,
        connHostId: String,
        ev: RedstartEvent.InteractiveResolved,
    ) {
        applyInteractiveResolved(
            epoch = epoch,
            connHostId = connHostId,
            sessionId = ev.sessionId,
            kind = ev.kind,
            requestId = ev.requestId,
            requestIdJson = ev.requestIdJson,
            elicitationId = ev.elicitationId,
        )
    }

    private fun handleInteractiveResolved(
        epoch: Long,
        connHostId: String,
        ev: CoreRawNotification.InteractiveResolved,
    ) {
        applyInteractiveResolved(
            epoch = epoch,
            connHostId = connHostId,
            sessionId = ev.sessionId,
            kind = ev.kind,
            requestId = null,
            requestIdJson = ev.requestIdJson,
            elicitationId = ev.elicitationId,
        )
    }

    @Suppress("LongParameterList")
    private fun applyInteractiveResolved(
        epoch: Long,
        connHostId: String,
        sessionId: String,
        kind: String,
        requestId: ULong?,
        requestIdJson: String,
        elicitationId: String?,
    ) {
        if (epoch != rt.connectionEpoch.get()) return
        if (kind == "permission") {
            val permId = requestId
                ?: rt.state.value.items.filterIsInstance<TimelineItem.Permission>()
                    .firstOrNull { it.rawRequestIdJson == requestIdJson }?.requestId
                ?: requestIdJson.toULongOrNull()
            permId?.let {
                RedstartNotifications.dismissPermissionNotification(rt.application, it, connHostId.ifBlank { null }, rt.state.value.activeAgentId)
            }
        }
        val matches = sessionId.isBlank() || rt.matchesActiveSessionForEpoch(epoch, sessionId)
        val recorded = matches && rt.replayBuffer.recordInteractiveResolved(
            state = rt.state,
            eventSessionId = sessionId,
            kind = kind,
            requestIdJson = requestIdJson,
            requestId = requestId,
            elicitationId = elicitationId,
        ) { epoch == rt.connectionEpoch.get() }
        if (recorded && epoch == rt.connectionEpoch.get()) {
            rt.voiceCoordinator.syncHandsFreeModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
            rt.syncTurnServiceInteractiveStatus()
        }
    }

    private fun handleVirtualDisplayTakeover(
        epoch: Long,
        connHostId: String,
        ev: CoreRawNotification.VirtualDisplayTakeover,
    ) {
        var hostSubText: String? = null
        val applied = rt.updateStateForEpoch(epoch) { cur ->
            hostSubText = rt.hostManager.notificationHostSubText(cur)
            applyVirtualDisplayTakeoverToState(cur, ev)
        }
        if (!applied || epoch != rt.connectionEpoch.get()) return
        if (TurnActionBridge.isAppInForeground) {
            RedstartHaptics.vibrateAttention(rt.application)
        } else {
            RedstartNotifications.notifyTurnCompleted(
                rt.application,
                ev.title.ifBlank { "Virtual Browser Needs You" },
                ev.body,
                hostId = connHostId.ifBlank { null },
                hostName = hostSubText,
            )
        }
    }

    private fun handlePhoneNotify(epoch: Long, connHostId: String, ev: CoreRawNotification.Notify) {
        val agentId = if (ev.rawAgentId.isEmpty()) null else ServerUrlResolver.sanitizeAgentId(ev.rawAgentId) ?: return
        val matchesAgent = agentId == null || agentId.equals(rt.state.value.activeAgentId, ignoreCase = true)
        val isActive = ev.sessionId != null && rt.matchesActiveSessionForEpoch(epoch, ev.sessionId) && matchesAgent
        val fg = TurnActionBridge.isAppInForeground
        var hostSubText: String? = null
        val applied = rt.updateStateForEpoch(epoch) { cur ->
            hostSubText = rt.hostManager.notificationHostSubText(cur)
            SessionForegroundSync.applyNotifyBanner(cur, ev.title, ev.body, ev.sessionId, isActive, fg, !rt.showBgBanner(), agentId)
        }
        if (!applied || epoch != rt.connectionEpoch.get()) return
        when {
            ev.sessionId != null -> {
                rt.notifyAwaiting(ev.sessionId, ev.title, ev.body, false, isActive, hostId = connHostId, epoch = epoch, agentId = agentId ?: rt.state.value.activeAgentId)
                rt.refreshSessionsAndWorktrees(expectedEpoch = epoch)
                rt.workspaceInspector.refreshSchedules(expectedEpoch = epoch)
            }
            fg -> RedstartHaptics.vibrateAttention(rt.application)
            else -> RedstartNotifications.notifyTurnCompleted(
                rt.application, ev.title, ev.body, hostId = connHostId.ifBlank { null }, hostName = hostSubText, agentId = agentId,
            )
        }
    }

    private fun handleActiveTurnsChanged(epoch: Long, targetSid: String) {
        if (epoch != rt.connectionEpoch.get()) return
        rt.sessionRefresher.syncActiveTurns(expectedEpoch = epoch)
        if (targetSid.isNotBlank() && targetSid == rt.state.value.sessionId && !rt.hasActiveLocalPromptFor(targetSid)) {
            rt.sessionRefresher.refreshCurrentSessionSnapshotSilently(expectedEpoch = epoch)
        }
    }

    private fun handlePhoneRefreshState(epoch: Long, connHostId: String) {
        rt.scope.launch(Dispatchers.IO) {
            val s = rt.state.value
            if (epoch != rt.connectionEpoch.get() || s.activeHostId != connHostId || s.url.isBlank()) return@launch
            val mode = runCatching { WorkspaceClient.fetchClientState(s.url, s.token) }.getOrNull()?.busySendMode
            if (epoch == rt.connectionEpoch.get() && rt.state.value.activeHostId == connHostId) {
                rt.bus.applyRemoteBusySendMode(mode, epoch, connHostId)
            }
        }
    }

    internal fun applyPhoneBridgeEvent(epoch: Long, params: JSONObject) {
        val ev = parsePhoneBridgeEvent(params) ?: return
        if (ev is PhoneBridgeEvent.ReceiveFile) {
            val cur = rt.state.value
            if (!shouldHandlePhoneBridgeSession(cur, ev.file.sessionId)) return
            val inlineItem = resolveInlineSharedMediaForState(cur, ev.file)
            if (inlineItem != null) {
                rt.mutateTimeline(
                    epoch = epoch,
                    eventSessionId = cur.sessionId.orEmpty(),
                    mutator = { list ->
                        if (!hasSharedOrEmbeddedMedia(list, inlineItem.cwd, inlineItem.path, cur.cwd)) {
                            list.add(inlineItem)
                        }
                    },
                    uiUpdater = { st, items -> st.copy(items = items, hapticEventSeq = st.hapticEventSeq + 1) },
                )
                return
            }
        }
        var shouldSpeak = false
        val applied = rt.updateStateForEpoch(epoch) { cur ->
            shouldSpeak = ev is PhoneBridgeEvent.Speak && shouldHandlePhoneBridgeSession(cur, ev.sessionId)
            applyPhoneBridgeEventToState(cur, ev)
        }
        if (applied && ev is PhoneBridgeEvent.Speak && shouldSpeak && epoch == rt.connectionEpoch.get()) {
            rt.voiceCoordinator.speakPhoneAnnouncement(ev.text)
        }
    }

    internal fun finishActiveSessionTurn(
        epoch: Long,
        connHostId: String,
        sid: String,
        stopReason: String?,
        triggerSilentSnapshot: Boolean,
    ) {
        if (epoch != rt.connectionEpoch.get() || rt.hasActiveLocalPromptFor(sid)) return
        val buffered = rt.replayBuffer.recordTurnFinishedIfBuffering(sid, stopReason) { epoch == rt.connectionEpoch.get() }
        if (!buffered && !applyUnbufferedTurnFinish(epoch, connHostId, sid, stopReason, triggerSilentSnapshot)) return
        if (epoch != rt.connectionEpoch.get()) return
        rt.voiceCoordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = !buffered && !isNonRelistenStopReason(stopReason))
        rt.gitActions.invalidatePendingPoll()
        rt.workspaceInspector.refreshWorkspace(expectedEpoch = epoch)
        rt.refreshSessionsAndWorktrees(expectedEpoch = epoch)
        rt.sessionRefresher.syncActiveTurns(expectedEpoch = epoch)
        if (sid.isNotBlank()) rt.sessionRefresher.refreshQueueForSession(sid, expectedEpoch = epoch)
        rt.stopTurnServiceIfIdle()
    }

    private fun applyUnbufferedTurnFinish(
        epoch: Long,
        connHostId: String,
        sid: String,
        stopReason: String?,
        triggerSilentSnapshot: Boolean,
    ): Boolean {
        var snapshot: List<TimelineItem>? = null
        var cancelledPermIds: List<ULong> = emptyList()
        var hadOpenInteractive = false
        var agentId: String? = null
        val applied = rt.updateStateForEpoch(epoch) { current ->
            agentId = current.activeAgentId
            cancelledPermIds = current.items.filterIsInstance<TimelineItem.Permission>()
                .filter { it.resolvedLabel == null }
                .map { it.requestId }
            hadOpenInteractive = cancelledPermIds.isNotEmpty() || current.items.any {
                it is TimelineItem.Elicitation && it.resolvedLabel == null
            }
            SessionHistoryReconciler.applyTurnFinished(current, stopReason).also { snapshot = it.items }
        }
        if (!applied) return false
        for (permId in cancelledPermIds) {
            RedstartNotifications.dismissPermissionNotification(rt.application, permId, connHostId.ifBlank { null }, agentId)
        }
        if (hadOpenInteractive && epoch == rt.connectionEpoch.get()) {
            rt.voiceCoordinator.syncHandsFreeModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
        }
        if (triggerSilentSnapshot) {
            rt.sessionRefresher.refreshCurrentSessionSnapshotSilently(expectedEpoch = epoch)
        } else if (sid.isNotBlank()) {
            val itemsToIndex = snapshot.orEmpty()
            rt.scope.launch(Dispatchers.IO) {
                if (epoch == rt.connectionEpoch.get()) {
                    val cur = rt.state.value
                    val meta = cur.sessions.firstOrNull { it.id == sid }
                    rt.searchIndex.indexSession(sid, itemsToIndex, connHostId, title = meta?.title, cwd = meta?.cwd ?: cur.cwd)
                }
            }
        }
        return true
    }

    private fun onRemoteTurnFinished(epoch: Long, connHostId: String, sid: String, reason: String?) {
        if (rt.bgIndexer.isIndexing(sid, epoch) || epoch != rt.connectionEpoch.get()) return
        if (sid.isNotBlank() && sid == rt.state.value.sessionId) {
            finishActiveSessionTurn(epoch, connHostId, sid, reason, triggerSilentSnapshot = true)
            return
        }
        if (sid.isNotBlank()) {
            if (!rt.updateStateForEpoch(epoch) { it.copy(sessionsAwaitingAttention = it.sessionsAwaitingAttention + sid) }) return
        }
        if (epoch == rt.connectionEpoch.get()) {
            rt.sessionRefresher.syncActiveTurns(expectedEpoch = epoch)
            rt.refreshSessionsAndWorktrees(expectedEpoch = epoch)
        }
    }

    private fun onQueuedPromptDispatched(epoch: Long, ev: CoreRawNotification.QueuedDispatched) {
        if (epoch != rt.connectionEpoch.get()) return
        if (ev.sessionId.isBlank() || ev.sessionId != rt.state.value.sessionId) return
        rt.voiceCoordinator.clearTurnSpeechSuppression()
        val attachments = ev.attachmentsJson?.let { raw ->
            runCatching { JSONArray(raw) }.getOrNull()?.let(UserAttachments::parseJsonArray)
        }.orEmpty()
        if (ev.body.isNotBlank() || attachments.isNotEmpty()) {
            val msgId = "u-${rt.nextLocalId.getAndIncrement()}"
            rt.mutateTimeline(
                epoch = epoch,
                eventSessionId = ev.sessionId,
                clearsBufferedTurnFinished = true,
                mutator = { ElicitationStateReducers.dedupeAndAppendQueuedPrompt(it, msgId, ev.body, attachments) },
                uiUpdater = { cur, list -> cur.copy(isGenerating = true, activityLabel = "Thinking…", planSteps = emptyList(), items = list) },
            )
        }
        if (epoch == rt.connectionEpoch.get()) rt.sessionRefresher.refreshQueueForSession(ev.sessionId, expectedEpoch = epoch)
    }

    fun handlePermissionRequest(epoch: Long, connHostId: String, event: RedstartEvent.PermissionRequest) {
        if (rt.bgIndexer.isIndexing(event.sessionId, epoch) || epoch != rt.connectionEpoch.get()) return
        val isActive = event.sessionId.isBlank() || rt.matchesActiveSession(event.sessionId)
        val approveOption = ElicitationStateReducers.selectQuickApproveOption(event.options)
        val titleForSession = event.sessionId.takeIf { it.isNotBlank() }?.let { rt.sessionTitleFor(it) }
        if (!isActive && event.sessionId.isNotBlank()) {
            notifyBackgroundPermission(epoch, connHostId, event, approveOption, titleForSession)
            return
        }
        val curState = rt.state.value
        if (epoch != rt.connectionEpoch.get() || curState.activeHostId != connHostId) return
        RedstartNotifications.notifyPermissionRequest(
            context = rt.application,
            requestId = event.requestId,
            title = event.title,
            approveOptionId = approveOption?.optionId,
            approveLabel = approveOption?.name?.take(18) ?: "Approve",
            sessionId = event.sessionId.takeIf { it.isNotBlank() },
            sessionTitle = titleForSession,
            isActiveSession = true,
            hostId = connHostId.ifBlank { null },
            hostName = rt.hostManager.notificationHostSubText(curState),
            agentId = curState.activeAgentId,
        )
        val permItem = TimelineItem.Permission(
            id = "p-${event.requestIdJson}-${rt.nextLocalId.getAndIncrement()}",
            requestId = event.requestId,
            title = event.title,
            options = event.options,
            questions = event.questions,
            rawRequestIdJson = event.requestIdJson,
        )
        val appliedLive = rt.mutateTimeline(
            epoch = epoch,
            eventSessionId = event.sessionId,
            clearsBufferedTurnFinished = true,
            mutator = { list -> ElicitationStateReducers.upsertPermissionItem(list, permItem) },
            uiUpdater = { current, list ->
                current.copy(isGenerating = true, activityLabel = "Waiting for input…", hapticEventSeq = current.hapticEventSeq + 1, items = list)
            },
        )
        if (appliedLive && epoch == rt.connectionEpoch.get()) rt.syncTurnServiceInteractiveStatus()
        if (epoch == rt.connectionEpoch.get()) rt.voiceCoordinator.syncHandsFreeModeState(checkInteractiveItems = true)
    }

    private fun notifyBackgroundPermission(
        epoch: Long,
        connHostId: String,
        event: RedstartEvent.PermissionRequest,
        approveOption: PermissionOption?,
        titleForSession: String?,
    ) {
        var hostSubText: String? = null
        var capturedAgentId: String? = null
        val applied = rt.updateStateForEpoch(epoch) { cur ->
            hostSubText = rt.hostManager.notificationHostSubText(cur)
            capturedAgentId = cur.activeAgentId
            ElicitationStateReducers.applyBackgroundAttention(cur, event.sessionId, titleForSession ?: "Session", "needs approval", event.title, rt.showBgBanner())
        }
        if (applied && epoch == rt.connectionEpoch.get()) {
            RedstartNotifications.notifyPermissionRequest(
                context = rt.application,
                requestId = event.requestId,
                title = event.title,
                approveOptionId = approveOption?.optionId,
                approveLabel = approveOption?.name?.take(18) ?: "Approve",
                sessionId = event.sessionId,
                sessionTitle = titleForSession,
                isActiveSession = false,
                hostId = connHostId.ifBlank { null },
                hostName = hostSubText,
                agentId = capturedAgentId,
            )
        }
    }

    fun handleElicitationRequest(epoch: Long, connHostId: String, event: RedstartEvent.ElicitationRequest) {
        if (rt.bgIndexer.isIndexing(event.sessionId, epoch) || epoch != rt.connectionEpoch.get()) return
        val isActive = event.sessionId.isBlank() || rt.matchesActiveSession(event.sessionId)
        val sid = event.sessionId.ifBlank { rt.state.value.sessionId.orEmpty() }
        val title = sid.takeIf { it.isNotBlank() }?.let { rt.sessionTitleFor(it) } ?: "Redstart"
        if (!isActive && event.sessionId.isNotBlank()) {
            val applied = rt.updateStateForEpoch(epoch) {
                ElicitationStateReducers.applyBackgroundAttention(it, event.sessionId, title, "needs input", event.message, rt.showBgBanner())
            }
            if (applied) rt.notifyAwaiting(sid, title, event.message, true, false, allowQuickReply = false, hostId = connHostId, epoch = epoch)
            return
        }
        if (sid.isNotBlank()) rt.notifyAwaiting(sid, title, event.message, true, true, allowQuickReply = true, hostId = connHostId, epoch = epoch)
        val item = ElicitationStateReducers.buildElicitationItem("el-${event.requestIdJson}-${rt.nextLocalId.getAndIncrement()}", event)
        val appliedLive = rt.mutateTimeline(
            epoch = epoch,
            eventSessionId = event.sessionId,
            clearsBufferedTurnFinished = true,
            mutator = { ElicitationStateReducers.upsertElicitationItem(it, item) },
            uiUpdater = { cur, list -> cur.copy(isGenerating = true, activityLabel = "Waiting for input…", hapticEventSeq = cur.hapticEventSeq + 1, items = list) },
        )
        if (appliedLive && epoch == rt.connectionEpoch.get()) rt.syncTurnServiceInteractiveStatus()
        if (epoch == rt.connectionEpoch.get()) rt.voiceCoordinator.syncHandsFreeModeState(checkInteractiveItems = true)
    }

    fun handleElicitationCompleted(epoch: Long, event: RedstartEvent.ElicitationCompleted) {
        if (rt.bgIndexer.isIndexing(event.sessionId, epoch) || !rt.matchesActiveSessionForEpoch(epoch, event.sessionId)) return
        if (rt.replayBuffer.recordElicitationCompleted(rt.state, event.sessionId, event.elicitationId) { epoch == rt.connectionEpoch.get() }) {
            if (epoch == rt.connectionEpoch.get()) {
                rt.voiceCoordinator.syncHandsFreeModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
                rt.syncTurnServiceInteractiveStatus()
            }
        }
    }
}
