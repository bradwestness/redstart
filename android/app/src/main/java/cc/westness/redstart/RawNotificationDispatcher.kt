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
            is CoreRawNotification.TurnFinished -> handleRemoteTurnFinishedAndRead(epoch, classified)
            is CoreRawNotification.TurnTelemetry -> handleRawTurnTelemetry(epoch, classified.rawParamsJson)
            is CoreRawNotification.ActiveTurnsChanged -> handleActiveTurnsAndRefresh(epoch, classified.sessionId)
            CoreRawNotification.RefreshSessions -> handleRefreshSessionsAction(epoch)
            CoreRawNotification.RefreshSchedules -> rt.workspaceInspector.refreshSchedules(expectedEpoch = epoch)
            is CoreRawNotification.RefreshQueue -> handleRefreshQueueAction(epoch, classified.sessionId)
            is CoreRawNotification.QueuedDispatched -> onQueuedPromptDispatched(epoch, classified)
            is CoreRawNotification.SteerFailed -> handleSteerFailed(epoch, classified)
            CoreRawNotification.RefreshState -> handlePhoneRefreshState(epoch, connHostId)
            is CoreRawNotification.PhoneBridge -> handleRawPhoneBridge(epoch, classified.rawParamsJson)
            CoreRawNotification.Ignored -> Unit
        }
    }

    private fun handleNotifyAndRefresh(epoch: Long, connHostId: String, ev: CoreRawNotification.Notify) {
        handlePhoneNotify(epoch, connHostId, ev)
        rt.attentionCoordinator.refresh(expectedEpoch = epoch)
    }

    private fun handleRemoteTurnFinishedAndRead(epoch: Long, ev: CoreRawNotification.TurnFinished) {
        onRemoteTurnFinished(epoch, ev.sessionId, ev.stopReason)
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

    private fun handleInteractiveResolved(
        epoch: Long,
        connHostId: String,
        ev: CoreRawNotification.InteractiveResolved,
    ) {
        if (epoch != rt.connectionEpoch.get()) return
        if (ev.kind == "permission") {
            ev.requestIdJson.trim('"').toULongOrNull()?.let {
                RedstartNotifications.dismissPermissionNotification(rt.application, it, connHostId.ifBlank { null }, rt.state.value.activeAgentId)
            }
        }
        val matches = ev.sessionId.isBlank() || rt.matchesActiveSessionForEpoch(epoch, ev.sessionId)
        if (matches && rt.replayBuffer.recordInteractiveResolved(rt.state, ev.sessionId, ev.kind, ev.requestIdJson) { epoch == rt.connectionEpoch.get() }) {
            if (epoch == rt.connectionEpoch.get()) {
                rt.voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
                rt.syncTurnServiceInteractiveStatus()
            }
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
                rt.onApplyRemoteBusySendMode(mode, epoch, connHostId)
            }
        }
    }

    internal fun applyPhoneBridgeEvent(epoch: Long, params: JSONObject) {
        val ev = parsePhoneBridgeEvent(params) ?: return
        if (!rt.updateStateForEpoch(epoch) { applyPhoneBridgeEventToState(it, ev) }) return
        if (ev is PhoneBridgeEvent.Speak && epoch == rt.connectionEpoch.get()) {
            rt.voiceCoordinator.speakPhoneAnnouncement(ev.text)
        }
    }

    private fun onRemoteTurnFinished(epoch: Long, sid: String, reason: String?) {
        if (epoch != rt.connectionEpoch.get()) return
        if (sid.isNotBlank() && sid == rt.state.value.sessionId) {
            val buffered = rt.replayBuffer.recordTurnFinishedIfBuffering(sid, reason) { epoch == rt.connectionEpoch.get() }
            if (!buffered) {
                if (!rt.updateStateForEpoch(epoch) { SessionHistoryReconciler.applyTurnFinished(it, reason) }) return
                rt.sessionRefresher.refreshCurrentSessionSnapshotSilently(expectedEpoch = epoch)
            }
            if (epoch != rt.connectionEpoch.get()) return
            rt.voiceCoordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = !buffered && !isNonRelistenStopReason(reason))
            rt.stopTurnServiceIfIdle()
            rt.gitActions.invalidatePendingPoll()
            rt.workspaceInspector.refreshWorkspace(expectedEpoch = epoch)
            rt.sessionRefresher.refreshQueueForSession(sid, expectedEpoch = epoch)
        } else if (sid.isNotBlank()) {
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
            id = "p-${event.requestId}-${rt.nextLocalId.getAndIncrement()}",
            requestId = event.requestId,
            title = event.title,
            options = event.options,
            questions = event.questions,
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
        if (epoch == rt.connectionEpoch.get()) rt.voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true)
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
        if (epoch == rt.connectionEpoch.get()) rt.voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true)
    }

    fun handleElicitationCompleted(epoch: Long, event: RedstartEvent.ElicitationCompleted) {
        if (rt.bgIndexer.isIndexing(event.sessionId, epoch) || !rt.matchesActiveSessionForEpoch(epoch, event.sessionId)) return
        if (rt.replayBuffer.recordElicitationCompleted(rt.state, event.sessionId, event.elicitationId) { epoch == rt.connectionEpoch.get() }) {
            if (epoch == rt.connectionEpoch.get()) {
                rt.voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
                rt.syncTurnServiceInteractiveStatus()
            }
        }
    }
}
