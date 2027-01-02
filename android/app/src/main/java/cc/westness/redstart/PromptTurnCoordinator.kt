package cc.westness.redstart

import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.redstart_core.PromptImageAttachment
import uniffi.redstart_core.PromptResourceAttachment
import uniffi.redstart_core.RedstartClient

/**
 * Owns prompt dispatch, queueing/steering, turn stats finalization, cancellation,
 * compaction, config option updates, and interactive permission/elicitation responses.
 */
internal class PromptTurnCoordinator(
    private val rt: ViewModelRuntime,
) {
    val interactive = PromptInteractiveCoordinator(rt)
    private val queue = PromptQueueCoordinator(rt) { item ->
        dispatchPromptInternal(item.text, item.audioClip, true, item.images, item.resources)
    }

    fun removeQueuedPrompt(id: String) = queue.removeQueuedPrompt(id)
    fun editQueuedPrompt(id: String) = queue.editQueuedPrompt(id)
    fun sendQueuedPromptNow(id: String) = queue.sendQueuedPromptNow(id)

    fun sendPrompt(text: String, audioClip: RecordedAudioClip? = null) {
        dispatchPromptInternal(text, audioClip, false, null, null)
    }

    fun handleNotificationQuickReply(req: QuickReplyBroadcast): Boolean = NotificationQuickReply.dispatchFromViewModel(
        NotificationQuickReply.QuickReplyDispatchEnv(
            rt.application,
            rt.state.value,
            rt.scope,
            rt.client?.let { c -> { sid, text, cwd -> c.sendPromptWithQueueModeAndCwd(sid, text, emptyList(), emptyList(), emptyList(), null, cwd) } },
            { reply, ctx -> dispatchPromptInternal(reply, null, false, emptyList(), emptyList(), clearComposerDraft = false, quickReply = ctx) },
            { sid -> rt.state.update { it.copy(sessionsAwaitingAttention = it.sessionsAwaitingAttention - sid) } },
            { msg -> rt.state.update { it.withBanner(msg) } },
            { rt.stopTurnServiceIfIdle() },
        ),
        req,
    )

    @Suppress("LongParameterList")
    private fun dispatchPromptInternal(
        text: String,
        audioClip: RecordedAudioClip?,
        interruptOverride: Boolean,
        overrideImages: List<PendingImageAttachment>?,
        overrideResources: List<PromptResourceAttachment>?,
        clearComposerDraft: Boolean = true,
        quickReply: ActiveQuickReplyContext? = null,
    ): Boolean {
        val currentState = rt.state.value
        val interrupt = interruptOverride || currentState.busySendMode == BusySendMode.INTERRUPT
        val trimmed = text.trim()
        val imagesToSend = overrideImages ?: currentState.pendingImages
        val resourcesToSend = overrideResources ?: currentState.pendingResources
        if (!SessionLifecycleReducers.canDispatchPrompt(currentState, trimmed, imagesToSend, resourcesToSend, audioClip)) {
            return false
        }
        ElicitationReplyHelper.resolveComposerReply(currentState.items, trimmed, imagesToSend, resourcesToSend, audioClip)?.let { reply ->
            return interactive.handleComposerElicitationReply(currentState.sessionId, reply, clearComposerDraft, quickReply)
        }
        if (queue.tryEnqueueActivePrompt(isReadyForPromptDispatch(currentState), trimmed, imagesToSend, resourcesToSend, audioClip, interrupt, clearComposerDraft, quickReply)) {
            return true
        }
        val (activeClient, sessionId) = resolveReadyPromptTarget(currentState, text, audioClip, clearComposerDraft) ?: return false
        quickReply?.onClearNotification?.invoke()
        val wasGenerating = interrupt && (currentState.isGenerating || currentState.activeTurns.containsKey(sessionId))
        val myTurnGen = rt.turnGeneration.incrementAndGet()
        if (wasGenerating) {
            rt.activePromptOwner.set(null)
            rt.activePromptJob?.cancel(SupersededPromptCancellationException())
        }
        val owner = ActivePromptOwner(myTurnGen, sessionId).also { rt.activePromptOwner.set(it) }
        val msgId = "u-${rt.nextLocalId.getAndIncrement()}"
        val job = createPromptTurnJob(activeClient, owner, currentState.activeHostId, currentState.cwd, msgId, trimmed, imagesToSend, audioClip, resourcesToSend, wasGenerating, clearComposerDraft, quickReply)
        rt.activePromptJob = job
        prepareOptimisticPromptTurn(sessionId, msgId, trimmed, audioClip, imagesToSend, resourcesToSend, wasGenerating, clearComposerDraft)
        job.start()
        return true
    }

    private fun isReadyForPromptDispatch(state: RedstartUiState): Boolean =
        rt.client != null && state.isConnected && state.sessionId != null && !rt.pendingConnectActions.isConnectInFlight()

    @Suppress("LongParameterList")
    internal fun persistEnqueuedPromptAsync(
        s: RedstartUiState,
        sid: String,
        entryId: String,
        trimmed: String,
        imagesToSend: List<PendingImageAttachment>,
        resourcesToSend: List<PromptResourceAttachment>,
        audioClip: RecordedAudioClip?,
        quickReply: ActiveQuickReplyContext?,
    ) = queue.persistEnqueuedPromptAsync(s, sid, entryId, trimmed, imagesToSend, resourcesToSend, audioClip, quickReply)

    private fun resolveReadyPromptTarget(
        state: RedstartUiState,
        text: String,
        audioClip: RecordedAudioClip?,
        clearComposerDraft: Boolean,
    ): Pair<RedstartClient, String>? {
        val activeClient = rt.client
        val sessionId = state.sessionId
        if (!isReadyForPromptDispatch(state) || activeClient == null || sessionId == null) {
            if (clearComposerDraft) stagePromptForReconnect(state, text, audioClip)
            return null
        }
        if (state.isLoadingSession) {
            if (clearComposerDraft) rt.state.update { it.withBanner("Session is still loading — try sending again in a moment.") }
            return null
        }
        return activeClient to sessionId
    }

    @Suppress("LongParameterList")
    private fun createPromptTurnJob(
        activeClient: RedstartClient,
        owner: ActivePromptOwner,
        hostId: String,
        sessionCwd: String,
        msgId: String,
        trimmed: String,
        imagesToSend: List<PendingImageAttachment>,
        audioClip: RecordedAudioClip?,
        resourcesToSend: List<PromptResourceAttachment>,
        wasGenerating: Boolean,
        restoreDraftOnError: Boolean = true,
        quickReply: ActiveQuickReplyContext? = null,
    ): Job {
        val myEpoch = rt.connectionEpoch.get()
        val myTurnGen = owner.turnGen
        val sessionId = owner.sessionId
        val qrTracker = quickReply?.let { ActiveQuickReplyTracker(rt.application, it) }
        val job = rt.scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            val queueMode = if (wasGenerating) "steer" else null
            val outcome = executePromptWithRetries(
                activeClient, sessionId, sessionCwd, trimmed, imagesToSend, audioClip, resourcesToSend, myTurnGen, myEpoch, queueMode,
            )
            if (outcome.error != null) qrTracker?.reportFailure(outcome.error) else qrTracker?.markSucceeded()
            if (!outcome.acceptedAsync && myEpoch == rt.connectionEpoch.get()) {
                rt.state.update { SessionLifecycleReducers.clearSteeredFlag(it, sessionId, msgId) }
            }
            if (rt.isStaleTurn(myTurnGen, myEpoch) || outcome.acceptedAsync) return@launch
            val succeeded = handlePromptErrorIfAny(
                outcome.error, hostId, sessionId, msgId, trimmed, imagesToSend, resourcesToSend, restoreDraftOnError, myTurnGen, myEpoch,
            )
            finalizePromptTurn(owner, succeeded, outcome.stopReason, myEpoch)
        }
        qrTracker?.let { t -> job.invokeOnCompletion { t.onJobCompleted(it) } }
        return job
    }

    private fun stagePromptForReconnect(currentState: RedstartUiState, text: String, audioClip: RecordedAudioClip?) {
        if (currentState.url.isBlank()) return
        currentState.sessionId?.let { sid -> rt.draftStore.remove(currentState.activeHostId, sid) }
        rt.pendingPromptAfterConnect = QueuedPrompt(text, audioClip, currentState.url.trim(), currentState.sessionId)
        rt.state.update(::applyStagedPromptForReconnect)
        if (!rt.pendingConnectActions.isConnectInFlight() && rt.connectJob?.isActive != true) {
            rt.reconnectCoordinator.cancel(resetAttempts = true)
            rt.bus.connectInternal(buildStagedPromptReconnectParams(currentState))
        }
    }

    internal companion object {
        fun applyStagedPromptForReconnect(current: RedstartUiState): RedstartUiState {
            val base = if (current.bannerMessage == RESUMING_SESSION_STATUS) current.clearBanner() else current
            return base.copy(
                composerDraft = "",
                connectionState = RESUMING_SESSION_STATUS,
                activityLabel = if (base.isGenerating) base.activityLabel else RESUMING_SESSION_STATUS,
            )
        }

        fun buildStagedPromptReconnectParams(currentState: RedstartUiState): HostConnectParams =
            HostConnectParams(
                url = currentState.url,
                cwd = currentState.cwd,
                token = currentState.token,
                hostName = currentState.hostName,
                preferredSessionId = currentState.sessionId,
                preserveSession = !currentState.sessionId.isNullOrBlank(),
            )
    }

    @Suppress("LongParameterList")
    internal fun prepareOptimisticPromptTurn(
        sessionId: String,
        msgId: String,
        trimmed: String,
        audioClip: RecordedAudioClip?,
        imagesToSend: List<PendingImageAttachment>,
        resourcesToSend: List<PromptResourceAttachment>,
        wasGenerating: Boolean,
        clearComposerDraft: Boolean = true,
    ) {
        rt.bgIndexer.cancel()
        rt.voiceCoordinator.onTurnStarted()
        rt.turnStartedAtMs = System.currentTimeMillis()
        rt.turnStartUsedTokens = rt.state.value.usedTokens
        synchronized(rt.turnToolCallIds) { rt.turnToolCallIds.clear() }
        rt.turnThoughtChars.set(0)
        rt.turnOutputChars.set(0)
        rt.thoughtStartedAtMs.set(0L)
        val label = if (wasGenerating) "Steering…" else "Thinking…"
        val displayBody = SessionHistoryReconciler.buildPromptDisplayBody(trimmed, audioClip, imagesToSend, resourcesToSend)
        val promptAttachments = UserAttachments.fromComposer(imagesToSend, audioClip, resourcesToSend)
        if (clearComposerDraft) rt.draftStore.remove(rt.state.value.activeHostId, sessionId)
        rt.state.update {
            SessionLifecycleReducers.applyOptimisticPromptTurn(
                it, label, msgId, displayBody, imagesToSend.size, clearComposerDraft, promptAttachments, wasGenerating,
            )
        }
        rt.startTurnService(label, allowFromNotificationAction = !clearComposerDraft)
        rt.voiceCoordinator.syncHandsFreeModeState()
    }

    @Suppress("LongParameterList")
    private suspend fun executePromptWithRetries(
        activeClient: RedstartClient,
        sessionId: String,
        sessionCwd: String,
        trimmed: String,
        imagesToSend: List<PendingImageAttachment>,
        audioClip: RecordedAudioClip?,
        resourcesToSend: List<PromptResourceAttachment>,
        myTurnGen: Long,
        myEpoch: Long,
        queueMode: String? = null,
    ): PromptExecutionOutcome {
        val wireImages = imagesToSend.map { PromptImageAttachment(it.mimeType, it.dataBase64) }
        val wireAudio = listOfNotNull(audioClip?.attachment)
        val res = runCatching {
            activeClient.sendPromptWithQueueModeAndCwd(
                sessionId, trimmed, wireImages, wireAudio, resourcesToSend, queueMode, sessionCwd.takeIf { it.isNotBlank() },
            )
        }
        return resolvePromptExecutionOutcome(res, rt.isStaleTurn(myTurnGen, myEpoch))
    }

    @Suppress("LongParameterList")
    private fun handlePromptErrorIfAny(
        lastError: Throwable?,
        hostId: String,
        sessionId: String,
        msgId: String,
        trimmed: String,
        imagesToSend: List<PendingImageAttachment>,
        resourcesToSend: List<PromptResourceAttachment>,
        restoreDraft: Boolean,
        myTurnGen: Long,
        myEpoch: Long,
    ): Boolean {
        if (lastError == null) return true
        if (rt.isStaleTurn(myTurnGen, myEpoch)) return false
        val isBusy = SessionHistoryReconciler.isTransientBusyError(lastError.message)
        val shouldRestoreDraft = restoreDraft && (isBusy || !DraftRestoreReducers.isMidTurnDisconnectError(lastError.message))
        val errId = "e-${rt.nextLocalId.getAndIncrement()}"
        val errText = formatRedstartError(lastError)
        var appliedToActive = false
        rt.state.update { cur ->
            if (rt.isStaleTurn(myTurnGen, myEpoch)) {
                cur
            } else {
                appliedToActive = cur.sessionId == sessionId
                DraftRestoreReducers.applyPromptErrorToState(
                    cur, sessionId, msgId, errId, errText, isBusy, shouldRestoreDraft, trimmed, imagesToSend, resourcesToSend,
                )
            }
        }
        if (!appliedToActive && shouldRestoreDraft && !rt.isStaleTurn(myTurnGen, myEpoch)) {
            rt.draftStore.mergeDraft(hostId, sessionId, trimmed, imagesToSend, resourcesToSend)
        }
        return false
    }

    private fun snapshotCompletedTurnStats(): Pair<TurnStats, Long?> {
        val stats = SessionHistoryReconciler.buildTurnStats(
            elapsedMs = System.currentTimeMillis() - rt.turnStartedAtMs,
            startTok = rt.turnStartUsedTokens,
            endTok = rt.state.value.usedTokens,
            thoughtChars = rt.turnThoughtChars.get(),
            outputChars = rt.turnOutputChars.get(),
            toolCalls = synchronized(rt.turnToolCallIds) { rt.turnToolCallIds.size },
        )
        val startedThought = rt.thoughtStartedAtMs.getAndSet(0L)
        val thoughtMs = if (startedThought > 0L) (System.currentTimeMillis() - startedThought).coerceAtLeast(100L) else null
        return stats to thoughtMs
    }

    private data class FinalizedTurnCapture(
        val wasStillActive: Boolean,
        val items: List<TimelineItem>,
        val title: String,
        val hostSubText: String?,
        val agentId: String?,
        val cancelledPermIds: List<ULong>,
        val hadOpenInteractive: Boolean,
    )

    @Suppress("LongParameterList")
    private fun commitFinalizedTurnState(
        myTurnGen: Long,
        myEpoch: Long,
        sessionId: String,
        completedNormally: Boolean,
        stopReason: String?,
        stats: TurnStats,
        thoughtMs: Long?,
    ): FinalizedTurnCapture? {
        var capture: FinalizedTurnCapture? = null
        rt.state.update { cur ->
            when {
                rt.isStaleTurn(myTurnGen, myEpoch) -> { capture = null; cur }
                cur.sessionId == sessionId -> {
                    val openPerms = cur.items.filterIsInstance<TimelineItem.Permission>()
                        .filter { it.resolvedLabel == null }.map { it.requestId }
                    val hadInteractive = openPerms.isNotEmpty() || cur.items.any {
                        it is TimelineItem.Elicitation && it.resolvedLabel == null
                    }
                    val next = SessionHistoryReconciler.applyCompletedStats(cur, stats, thoughtMs, stopReason)
                    capture = FinalizedTurnCapture(
                        wasStillActive = true, items = next.items, title = sessionTitleIn(next, sessionId),
                        hostSubText = rt.hostManager.notificationHostSubText(next), agentId = cur.activeAgentId,
                        cancelledPermIds = openPerms, hadOpenInteractive = hadInteractive,
                    )
                    next
                }
                else -> {
                    capture = FinalizedTurnCapture(
                        wasStillActive = false, items = cur.items, title = sessionTitleIn(cur, sessionId),
                        hostSubText = rt.hostManager.notificationHostSubText(cur), agentId = cur.activeAgentId,
                        cancelledPermIds = emptyList(), hadOpenInteractive = false,
                    )
                    if (completedNormally) cur.copy(sessionsAwaitingAttention = cur.sessionsAwaitingAttention + sessionId) else cur
                }
            }
        }
        return capture
    }

    private fun finalizePromptTurn(
        owner: ActivePromptOwner,
        succeeded: Boolean,
        stopReason: String?,
        myEpoch: Long,
    ) {
        val myTurnGen = owner.turnGen
        val sessionId = owner.sessionId
        if (rt.isStaleTurn(myTurnGen, myEpoch)) return
        rt.activePromptOwner.compareAndSet(owner, null)
        val completedNormally = succeeded && !isNonRelistenStopReason(stopReason)
        val effectiveStopReason = stopReason ?: if (succeeded) "end_turn" else "error"
        val (stats, thoughtMs) = snapshotCompletedTurnStats()
        val capture = commitFinalizedTurnState(myTurnGen, myEpoch, sessionId, completedNormally, effectiveStopReason, stats, thoughtMs) ?: return
        if (rt.isStaleTurn(myTurnGen, myEpoch)) return
        val turnHostId = rt.epochHostIds[myEpoch].orEmpty()
        finalizeTurnNotificationsAndVoice(capture, sessionId, turnHostId, completedNormally, myTurnGen, myEpoch)
        refreshAfterFinalizedTurn(sessionId, myTurnGen, myEpoch)
    }

    private fun finalizeTurnNotificationsAndVoice(
        capture: FinalizedTurnCapture,
        sessionId: String,
        turnHostId: String,
        completedNormally: Boolean,
        myTurnGen: Long,
        myEpoch: Long,
    ) {
        for (permId in capture.cancelledPermIds) {
            RedstartNotifications.dismissPermissionNotification(rt.application, permId, turnHostId.ifBlank { null }, capture.agentId)
        }
        if (capture.hadOpenInteractive) {
            rt.voiceCoordinator.syncHandsFreeModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
        }
        if (capture.wasStillActive) {
            rt.searchIndex.indexSession(sessionId, capture.items, turnHostId, title = capture.title, cwd = rt.state.value.cwd)
            rt.voiceCoordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = completedNormally)
        }
        rt.stopTurnServiceIfIdle()
        if (completedNormally && !rt.isStaleTurn(myTurnGen, myEpoch)) {
            RedstartNotifications.notifyCompletedTurnFromTimeline(
                rt.application, capture.title, capture.items, sessionId, capture.wasStillActive,
                hostId = turnHostId.ifBlank { null }, hostName = capture.hostSubText, agentId = capture.agentId,
            )
        }
    }

    private fun refreshAfterFinalizedTurn(sessionId: String, myTurnGen: Long, myEpoch: Long) {
        if (rt.isStaleTurn(myTurnGen, myEpoch) || myEpoch != rt.connectionEpoch.get()) return
        rt.gitActions.invalidatePendingPoll()
        rt.workspaceInspector.refreshWorkspace(expectedEpoch = myEpoch)
        rt.refreshSessionsAndWorktrees(expectedEpoch = myEpoch)
        rt.sessionRefresher.syncActiveTurns(expectedEpoch = myEpoch)
        if (rt.state.value.sessionId == sessionId) {
            rt.sessionRefresher.refreshQueueForSession(sessionId, expectedEpoch = myEpoch)
        }
    }
}
