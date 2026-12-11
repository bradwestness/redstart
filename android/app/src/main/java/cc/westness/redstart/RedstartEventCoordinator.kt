package cc.westness.redstart

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.redstart_core.ConnectionState
import uniffi.redstart_core.RedstartEvent
import uniffi.redstart_core.ServerHandshakeEventInfo

/**
 * Handles inbound `RedstartEvent` streams from `redstart-core` and delegates raw Redstart
 * JSON-RPC notifications through Rust's shared `coreClassifyRawNotification`.
 */
internal class RedstartEventCoordinator(
    private val rt: ViewModelRuntime,
) {
    internal val rawDispatcher = RawNotificationDispatcher(rt)

    fun handleServerHandshakeEvent(
        epoch: Long,
        connHostId: String,
        handshake: ServerHandshakeEventInfo,
    ) {
        var hardIncompatible = false
        var accepted = false
        rt.state.update {
            if (!rt.clientHolder.isEpochCurrent(epoch, rt.connectionEpoch::get)) {
                it
            } else {
                accepted = true
                hardIncompatible = handshake.isHardIncompatible()
                SessionLifecycleReducers.applyServerHandshake(it, handshake)
            }
        }
        if (accepted) rt.hostManager.applyHandshakeIdentity(epoch, connHostId, handshake)
        if (hardIncompatible) {
            rt.reconnectCoordinator.cancel(resetAttempts = true)
            rt.voiceCoordinator.exitDrivingMode()
            rt.voiceCoordinator.stopActiveVoice()
        }
    }

    fun handleEvent(epoch: Long, event: RedstartEvent) {
        if (epoch != rt.connectionEpoch.get()) return
        val connHostId = rt.epochHostIds[epoch].orEmpty()
        when (event) {
            is RedstartEvent.ConnectionChanged -> handleConnectionChanged(epoch, event)
            is RedstartEvent.AgentInitialized -> handleAgentInitialized(epoch, event)
            is RedstartEvent.ServerHandshakeUpdated -> handleServerHandshakeEvent(epoch, connHostId, event.handshake)
            is RedstartEvent.AgentCapabilitiesUpdated -> handleCapabilitiesUpdated(epoch, event)
            is RedstartEvent.UserTextDelta -> handleUserTextDelta(epoch, event)
            is RedstartEvent.TextDelta -> handleTextDelta(epoch, event)
            is RedstartEvent.ThoughtDelta -> handleThoughtDelta(epoch, event)
            is RedstartEvent.ToolCall -> handleToolCall(epoch, connHostId, event)
            is RedstartEvent.PlanUpdate -> handlePlanUpdate(epoch, event)
            is RedstartEvent.AvailableCommands -> handleAvailableCommands(epoch, event)
            is RedstartEvent.ConfigOptionsUpdated -> handleConfigOptionsUpdated(epoch, event)
            is RedstartEvent.UsageUpdated -> handleUsageUpdated(epoch, event)
            is RedstartEvent.SessionInfoUpdated -> handleSessionInfoUpdated(epoch, event)
            is RedstartEvent.CurrentModeUpdated -> handleCurrentModeUpdated(epoch, event)
            is RedstartEvent.TurnFinished -> handleTurnFinished(epoch, connHostId, event)
            is RedstartEvent.PermissionRequest -> rawDispatcher.handlePermissionRequest(epoch, connHostId, event)
            is RedstartEvent.ElicitationRequest -> rawDispatcher.handleElicitationRequest(epoch, connHostId, event)
            is RedstartEvent.ElicitationCompleted -> rawDispatcher.handleElicitationCompleted(epoch, event)
            is RedstartEvent.PromptQueueUpdated -> handlePushQueueUpdate(epoch, event)
            is RedstartEvent.SessionCompacted -> handleSessionCompacted(epoch, event)
            is RedstartEvent.SubagentUpdated -> handleSubagentUpdated(epoch, event)
            is RedstartEvent.AuthCapabilitiesUpdated -> handleAuthCapabilitiesUpdated(epoch, event)
            is RedstartEvent.AuthRequired -> handleAuthRequired(epoch, connHostId, event)
            is RedstartEvent.ProtocolError -> handleProtocolError(epoch, event)
            is RedstartEvent.RawNotification -> rawDispatcher.handleRawNotification(epoch, connHostId, event.json)
        }
    }

    private fun handleCapabilitiesUpdated(epoch: Long, event: RedstartEvent.AgentCapabilitiesUpdated) {
        rt.state.update {
            if (!rt.clientHolder.isEpochLive(epoch, rt.connectionEpoch::get)) it else it.copy(agentCapabilities = event.capabilities)
        }
    }

    private fun handleAvailableCommands(epoch: Long, event: RedstartEvent.AvailableCommands) {
        if (rt.bgIndexer.isActiveForEpoch(epoch)) return
        rt.updateStateForEpoch(epoch) { it.copy(slashCommands = ElicitationStateReducers.normalizeSlashCommands(event.commands)) }
    }

    private fun handleConfigOptionsUpdated(epoch: Long, event: RedstartEvent.ConfigOptionsUpdated) {
        if (rt.bgIndexer.isActiveForEpoch(epoch)) return
        rt.updateStateForEpoch(epoch) { it.copy(configOptions = event.options) }
    }

    private fun handleUsageUpdated(epoch: Long, event: RedstartEvent.UsageUpdated) {
        if (rt.bgIndexer.isActiveForEpoch(epoch)) return
        rt.updateStateForEpoch(epoch) { SessionLifecycleReducers.applyUsageEvent(it, event) }
    }

    private fun handleSessionInfoUpdated(epoch: Long, event: RedstartEvent.SessionInfoUpdated) {
        rt.updateStateForEpoch(epoch) { cur ->
            cur.copy(sessions = AgentDialectHelpers.applySessionTitleUpdate(cur.sessions, event.sessionId, event.title, cur.cwd))
        }
    }

    private fun handleAuthCapabilitiesUpdated(epoch: Long, event: RedstartEvent.AuthCapabilitiesUpdated) {
        rt.updateStateForEpoch(epoch) { it.copy(authSupportsLogout = event.supportsLogout, authMethods = event.methods) }
    }

    private fun handleConnectionChanged(epoch: Long, event: RedstartEvent.ConnectionChanged) {
        val (label, connected, errMsg) = when (val s = event.state) {
            ConnectionState.Disconnected -> Triple("Disconnected", false, null)
            ConnectionState.Connecting -> Triple("Connecting…", false, null)
            ConnectionState.Connected -> Triple("Connected", true, null)
            is ConnectionState.Error -> Triple("Connection failed", false, s.message)
        }
        if (connected) {
            rt.clientHolder.clearEpochDisconnected(epoch)
        } else if (event.state is ConnectionState.Disconnected || event.state is ConnectionState.Error) {
            rt.clientHolder.markEpochDisconnected(epoch)
        }
        val applied = rt.updateStateForEpoch(epoch) {
            SessionLifecycleReducers.applyConnectionChanged(
                current = it,
                label = label,
                connected = connected,
                errMsg = errMsg,
                connectInFlight = rt.pendingConnectActions.isConnectInFlight(),
                suppressErrorDialog = rt.suppressErrorDialog,
            )
        }
        if (!connected && applied && epoch == rt.connectionEpoch.get()) {
            rt.voiceCoordinator.cancelPushToTalk()
            rt.stopTurnService()
        }
        if (event.state is ConnectionState.Disconnected && applied && epoch == rt.connectionEpoch.get()) {
            rt.onScheduleAutoReconnect(epoch)
        }
    }

    private fun handleAgentInitialized(epoch: Long, event: RedstartEvent.AgentInitialized) {
        rt.state.update {
            if (!rt.clientHolder.isEpochLive(epoch, rt.connectionEpoch::get)) {
                it
            } else {
                it.copy(
                    connectionState = "${event.name} ${event.version}",
                    isConnected = if (rt.pendingConnectActions.isConnectInFlight()) it.isConnected else true,
                )
            }
        }
    }

    private fun handleUserTextDelta(epoch: Long, event: RedstartEvent.UserTextDelta) {
        if (rt.bgIndexer.captureChunk(event.sessionId, "You", event.text, epoch)) return
        if (!rt.matchesActiveSessionForEpoch(epoch, event.sessionId)) return
        if (!rt.replayBuffer.isBuffering && epoch == rt.connectionEpoch.get()) {
            rt.voiceCoordinator.clearTurnSpeechSuppression()
        }
        val newId = "u-${rt.nextLocalId.getAndIncrement()}"
        rt.mutateTimeline(
            epoch = epoch,
            eventSessionId = event.sessionId,
            mutator = { list ->
                UserAttachments.appendUserTextDelta(list, newId, event.text, true) {
                    rt.replayBuffer.clearBufferedPlanIfBuffering { epoch == rt.connectionEpoch.get() }
                }
            },
        )
    }

    private fun handleTextDelta(epoch: Long, event: RedstartEvent.TextDelta) {
        if (rt.bgIndexer.captureChunk(event.sessionId, "Agent", event.text, epoch)) return
        if (!rt.matchesActiveSessionForEpoch(epoch, event.sessionId)) return
        if (rt.state.value.isGenerating && epoch == rt.connectionEpoch.get()) rt.turnOutputChars.addAndGet(event.text.length)
        val finishedThoughtMs = finishThoughtTimerMs()
        val newId = "a-${rt.nextLocalId.getAndIncrement()}"
        val appliedLive = rt.mutateTimeline(
            epoch = epoch,
            eventSessionId = event.sessionId,
            clearsBufferedTurnFinished = true,
            mutator = { appendAgentTextChunk(it, newId, event.text, finishedThoughtMs) },
            uiUpdater = { current, list ->
                current.copy(items = list, isGenerating = true, activityLabel = NotificationLiveUpdates.pendingInteractiveTurnStatus(list) ?: "Responding…")
            },
        )
        if (appliedLive && epoch == rt.connectionEpoch.get()) rt.syncTurnServiceInteractiveStatus()
        if (!rt.replayBuffer.isBuffering && rt.matchesActiveSessionForEpoch(epoch, event.sessionId)) {
            rt.voiceCoordinator.appendResponseChunk(event.text)
        }
    }

    private fun finishThoughtTimerMs(): Long? {
        val started = rt.thoughtStartedAtMs.getAndSet(0L)
        return if (started > 0L) (System.currentTimeMillis() - started).coerceAtLeast(100L) else null
    }

    private fun appendAgentTextChunk(list: MutableList<TimelineItem>, newId: String, text: String, finishedThoughtMs: Long?) {
        val last = list.lastOrNull()
        if (last is TimelineItem.Chat && last.sender == "Agent") {
            list[list.lastIndex] = last.copy(body = last.body + text, thoughtDurationMs = last.thoughtDurationMs ?: finishedThoughtMs)
        } else {
            list.add(TimelineItem.Chat(id = newId, sender = "Agent", body = text))
        }
    }

    private fun handleThoughtDelta(epoch: Long, event: RedstartEvent.ThoughtDelta) {
        if (!rt.matchesActiveSessionForEpoch(epoch, event.sessionId)) return
        if (rt.state.value.isGenerating && epoch == rt.connectionEpoch.get()) {
            rt.turnThoughtChars.addAndGet(event.text.length)
            rt.thoughtStartedAtMs.compareAndSet(0L, System.currentTimeMillis())
        }
        val newId = "a-${rt.nextLocalId.getAndIncrement()}"
        rt.mutateTimeline(
            epoch = epoch,
            eventSessionId = event.sessionId,
            clearsBufferedTurnFinished = true,
            mutator = { list ->
                val last = list.lastOrNull()
                if (last is TimelineItem.Chat && last.sender == "Agent") {
                    list[list.lastIndex] = last.copy(thought = last.thought + event.text)
                } else {
                    list.add(TimelineItem.Chat(id = newId, sender = "Agent", body = "", thought = event.text))
                }
            },
            uiUpdater = { current, list ->
                current.copy(
                    items = list,
                    isGenerating = true,
                    activityLabel = NotificationLiveUpdates.pendingInteractiveTurnStatus(list) ?: "Thinking…",
                )
            },
        )
    }

    private fun handleToolCall(epoch: Long, connHostId: String, event: RedstartEvent.ToolCall) {
        if (epoch != rt.connectionEpoch.get()) return
        val isActive = rt.matchesActiveSession(event.sessionId)
        val existingTool = findActiveTool(isActive, event.toolCallId)
        val effectiveStatusHint = event.status.ifBlank { existingTool?.status ?: "in_progress" }
        val effectiveTitleHint = event.title.ifBlank { existingTool?.title ?: "Tool call" }
        val isQuestionTool = isAskQuestionToolTitle(effectiveTitleHint)
        maybeNotifyQuestionTool(epoch, connHostId, event, isActive, isQuestionTool, effectiveStatusHint)
        if (!isActive || epoch != rt.connectionEpoch.get()) return
        if (maybeHandleToolPlanExtraction(epoch, effectiveTitleHint, event.detail)) return
        applyLiveToolCall(epoch, event, existingTool, isQuestionTool)
    }

    private fun findActiveTool(isActive: Boolean, toolCallId: String): TimelineItem.Tool? =
        if (isActive) rt.state.value.items.filterIsInstance<TimelineItem.Tool>().firstOrNull { it.toolCallId == toolCallId } else null

    private fun applyLiveToolCall(
        epoch: Long,
        event: RedstartEvent.ToolCall,
        existingTool: TimelineItem.Tool?,
        isQuestionTool: Boolean,
    ) {
        if (rt.state.value.isGenerating) synchronized(rt.turnToolCallIds) { rt.turnToolCallIds.add(event.toolCallId) }
        val nextToolActivity = NotificationLiveUpdates.resolveToolTurnActivity(
            existingTool?.title, existingTool?.status, event.title, event.status,
        )
        val appliedLive = rt.mutateTimeline(
            epoch = epoch,
            eventSessionId = event.sessionId,
            clearsBufferedTurnFinished = true,
            mutator = { ElicitationStateReducers.upsertToolCallItem(it, event) },
            uiUpdater = { current, list ->
                current.copy(
                    items = list,
                    isGenerating = true,
                    activityLabel = NotificationLiveUpdates.resolveTurnStatusAfterInteractiveChange(list, nextToolActivity ?: current.activityLabel),
                )
            },
        )
        val shouldSyncService = appliedLive && epoch == rt.connectionEpoch.get() &&
            (isQuestionTool || nextToolActivity?.startsWith("Running ") == true)
        if (shouldSyncService) rt.syncTurnServiceInteractiveStatus()
    }

    private fun maybeNotifyQuestionTool(
        epoch: Long,
        connHostId: String,
        event: RedstartEvent.ToolCall,
        isActive: Boolean,
        isQuestionTool: Boolean,
        effectiveStatusHint: String,
    ) {
        val awaiting = isQuestionTool && (effectiveStatusHint == "in_progress" || effectiveStatusHint == "pending")
        if (!awaiting || rt.replayBuffer.isBuffering || rt.bgIndexer.isIndexing(event.sessionId, epoch) || epoch != rt.connectionEpoch.get()) return
        if (!rt.notifiedQuestionToolIds.add(event.toolCallId)) return
        val preview = parseAskQuestionDetail(event.detail)?.firstOrNull()?.question ?: "Agent is waiting for your answer."
        val titleForSession = rt.sessionTitleFor(event.sessionId)
        if (!isActive) {
            val applied = rt.updateStateForEpoch(epoch) {
                ElicitationStateReducers.applyBackgroundAttention(it, event.sessionId, titleForSession, "needs your answer", "", rt.showBgBanner())
            }
            if (applied) rt.notifyAwaiting(event.sessionId, titleForSession, preview, true, false, allowQuickReply = false, hostId = connHostId, epoch = epoch)
        } else {
            rt.notifyAwaiting(event.sessionId, titleForSession, preview, true, true, allowQuickReply = true, hostId = connHostId, epoch = epoch)
        }
    }

    private fun maybeHandleToolPlanExtraction(epoch: Long, effectiveTitleHint: String, detail: String?): Boolean {
        val extractedPlan = extractPlanStepsFromTool(effectiveTitleHint, detail) ?: return false
        if (!rt.replayBuffer.bufferPlanIfReplaying(extractedPlan) { epoch == rt.connectionEpoch.get() }) {
            val wasGenerating = rt.state.value.isGenerating
            val applied = rt.updateStateForEpoch(epoch) {
                it.copy(
                    planSteps = extractedPlan,
                    isGenerating = true,
                    activityLabel = NotificationLiveUpdates.pendingInteractiveTurnStatus(it.items) ?: "Working…",
                )
            }
            if (applied) rt.voiceCoordinator.onIncomingTurnActivity(wasGenerating)
        }
        return isChecklistToolTitle(effectiveTitleHint)
    }

    private fun handlePlanUpdate(epoch: Long, event: RedstartEvent.PlanUpdate) {
        if (!rt.matchesActiveSessionForEpoch(epoch, event.sessionId)) return
        if (!rt.replayBuffer.bufferPlanIfReplaying(event.steps) { epoch == rt.connectionEpoch.get() }) {
            rt.updateStateForEpoch(epoch) { it.copy(planSteps = event.steps) }
        }
    }

    private fun handleCurrentModeUpdated(epoch: Long, event: RedstartEvent.CurrentModeUpdated) {
        if (rt.bgIndexer.isActiveForEpoch(epoch) || !rt.matchesActiveSessionForEpoch(epoch, event.sessionId)) return
        rt.updateStateForEpoch(epoch) { cur ->
            cur.copy(configOptions = AgentDialectHelpers.applyConfigOptionValue(cur.configOptions, "mode", event.modeId))
        }
    }

    private fun handleTurnFinished(epoch: Long, connHostId: String, event: RedstartEvent.TurnFinished) {
        if (rt.bgIndexer.isIndexing(event.sessionId, epoch) || epoch != rt.connectionEpoch.get()) return
        if (!rt.matchesActiveSession(event.sessionId)) {
            handleBackgroundTurnFinished(epoch, connHostId, event.sessionId)
            return
        }
        val sid = event.sessionId.ifBlank { rt.state.value.sessionId.orEmpty() }
        val buffered = rt.replayBuffer.recordTurnFinishedIfBuffering(sid, event.stopReason) { epoch == rt.connectionEpoch.get() }
        if (!buffered) {
            var snapshot: List<TimelineItem>? = null
            val applied = rt.updateStateForEpoch(epoch) { current ->
                snapshot = current.items
                SessionHistoryReconciler.applyTurnFinished(current, event.stopReason)
            }
            if (!applied) return
            val itemsToIndex = snapshot.orEmpty()
            if (sid.isNotBlank()) {
                rt.scope.launch(Dispatchers.IO) {
                    if (epoch == rt.connectionEpoch.get()) rt.searchIndex.indexSession(sid, itemsToIndex, connHostId)
                }
            }
        }
        if (epoch != rt.connectionEpoch.get()) return
        rt.voiceCoordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = !buffered && !isNonRelistenStopReason(event.stopReason))
        rt.gitActions.invalidatePendingPoll()
        rt.workspaceInspector.refreshWorkspace(expectedEpoch = epoch)
        rt.refreshSessionsAndWorktrees(expectedEpoch = epoch)
        rt.sessionRefresher.syncActiveTurns(expectedEpoch = epoch)
        if (sid.isNotBlank()) rt.sessionRefresher.refreshQueueForSession(sid, expectedEpoch = epoch)
        rt.stopTurnServiceIfIdle()
    }

    private fun handleBackgroundTurnFinished(epoch: Long, connHostId: String, sessionId: String) {
        if (!rt.replayBuffer.isBuffering && sessionId.isNotBlank()) {
            val titleForSession = rt.sessionTitleFor(sessionId)
            val showBanner = TurnActionBridge.isAppInForeground && rt.showBgBanner()
            val applied = rt.updateStateForEpoch(epoch) {
                ElicitationStateReducers.applyBackgroundAttention(it, sessionId, titleForSession, "is waiting for your response", "", showBanner)
            }
            if (applied) {
                rt.notifyAwaiting(sessionId, titleForSession, "Agent finished and is waiting for your response.", false, false, hostId = connHostId, epoch = epoch)
            }
        }
        if (epoch == rt.connectionEpoch.get()) rt.sessionRefresher.syncActiveTurns(expectedEpoch = epoch)
    }

    private fun handlePushQueueUpdate(epoch: Long, event: RedstartEvent.PromptQueueUpdated) {
        if (event.sessionId.isBlank() || epoch != rt.connectionEpoch.get()) return
        val mapped = ElicitationStateReducers.mapQueuedSnapshots(event.items)
        val replaced = synchronized(rt.connectSetupLock) {
            if (epoch != rt.connectionEpoch.get()) return
            rt.promptQueueStore.replaceSession(event.sessionId, mapped)
        }
        rt.updateStateForEpoch(epoch) { cur -> if (cur.sessionId == event.sessionId) cur.copy(queuedPrompts = replaced) else cur }
    }

    private fun handleSessionCompacted(epoch: Long, event: RedstartEvent.SessionCompacted) {
        if (rt.bgIndexer.isIndexing(event.sessionId, epoch) || !rt.matchesActiveSessionForEpoch(epoch, event.sessionId)) return
        val cmpId = "cmp-${rt.nextLocalId.getAndIncrement()}"
        rt.mutateTimeline(
            epoch = epoch,
            eventSessionId = event.sessionId,
            mutator = { ElicitationStateReducers.appendCompactionDivider(it, cmpId, event.summary, event.freedTokens) },
            uiUpdater = { cur, list -> cur.copy(items = list) },
        )
    }

    private fun handleSubagentUpdated(epoch: Long, event: RedstartEvent.SubagentUpdated) {
        if (rt.bgIndexer.isIndexing(event.sessionId, epoch) || !rt.matchesActiveSessionForEpoch(epoch, event.sessionId)) return
        val saId = "sa-${event.subagentId}-${rt.nextLocalId.getAndIncrement()}"
        rt.mutateTimeline(
            epoch = epoch,
            eventSessionId = event.sessionId,
            mutator = { ElicitationStateReducers.upsertSubagentItem(it, saId, event) },
            uiUpdater = { cur, list -> cur.copy(items = list) },
        )
    }

    private fun handleAuthRequired(epoch: Long, connHostId: String, event: RedstartEvent.AuthRequired) {
        if (rt.bgIndexer.isActiveForEpoch(epoch)) return
        var hostSubText: String? = null
        var capturedAgentId: String? = null
        val applied = rt.updateStateForEpoch(epoch) {
            hostSubText = rt.hostManager.notificationHostSubText(it)
            capturedAgentId = it.activeAgentId
            it.copy(
                pendingAuthPrompt = PendingAuthPrompt(event.message, event.methods.ifEmpty { it.authMethods }),
                hapticEventSeq = it.hapticEventSeq + 1,
            )
        }
        if (applied && !TurnActionBridge.isAppInForeground && epoch == rt.connectionEpoch.get()) {
            RedstartNotifications.notifyTurnCompleted(
                rt.application, "Authentication required", event.message,
                hostId = connHostId.ifBlank { null }, hostName = hostSubText, agentId = capturedAgentId,
            )
        }
    }

    private fun handleProtocolError(epoch: Long, event: RedstartEvent.ProtocolError) {
        if (rt.bgIndexer.isActiveForEpoch(epoch)) return
        val peId = "pe-${rt.nextLocalId.getAndIncrement()}"
        rt.updateStateForEpoch(epoch) { current ->
            current.copy(items = current.items + TimelineItem.Chat(id = peId, sender = "Protocol", body = event.message))
        }
    }
}
