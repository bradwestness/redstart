package cc.westness.redstart

import kotlinx.coroutines.CancellationException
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

    fun removeQueuedPrompt(id: String) {
        val s = rt.state.value
        val sid = s.sessionId ?: return
        val (_, remaining) = rt.promptQueueStore.takeById(sid, id)
        rt.state.update { cur -> if (cur.sessionId == sid) cur.copy(queuedPrompts = remaining) else cur }
        if (id.startsWith("pending-")) {
            rt.cancelledPendingQueueIds.add(id)
        } else if (s.url.isNotBlank()) {
            deleteRemoteQueuedPrompt(s.url, s.token, sid, id, "Couldn't remove queued prompt — synced with server", resyncTurns = false)
        }
    }

    fun editQueuedPrompt(id: String) {
        val s = rt.state.value
        val sid = s.sessionId ?: return
        val (item, remaining) = rt.promptQueueStore.takeById(sid, id)
        if (item == null) return
        rt.state.update { cur ->
            if (cur.sessionId != sid) {
                cur
            } else {
                val merged = if (cur.composerDraft.isBlank()) item.text else "${item.text}\n${cur.composerDraft}"
                cur.copy(
                    composerDraft = merged,
                    pendingImages = cur.pendingImages + item.images,
                    pendingResources = cur.pendingResources + item.resources,
                    queuedPrompts = remaining,
                )
            }
        }
        if (id.startsWith("pending-")) {
            rt.cancelledPendingQueueIds.add(id)
        } else if (s.url.isNotBlank()) {
            deleteRemoteQueuedPrompt(s.url, s.token, sid, id, "Queued prompt may have already started — synced with server", resyncTurns = true)
        }
    }

    fun sendQueuedPromptNow(id: String) {
        val s = rt.state.value
        if (s.serverHandshake?.isHardIncompatible() == true) return
        val sid = s.sessionId ?: return
        val (item, remaining) = rt.promptQueueStore.takeById(sid, id)
        rt.state.update { cur -> if (cur.sessionId == sid) cur.copy(queuedPrompts = remaining) else cur }
        if (id.startsWith("pending-")) {
            rt.cancelledPendingQueueIds.add(id)
            if (item != null && rt.state.value.sessionId == sid) {
                dispatchPromptInternal(item.text, item.audioClip, true, item.images, item.resources)
            }
            return
        }
        if (s.url.isBlank()) return
        val myEpoch = rt.connectionEpoch.get()
        rt.turnGeneration.incrementAndGet()
        rt.activePromptOwner.set(null)
        rt.activePromptJob?.cancel(SupersededPromptCancellationException())
        rt.state.update { cur -> if (cur.sessionId == sid) cur.copy(isGenerating = true, activityLabel = "Steering…") else cur }
        rt.scope.launch(Dispatchers.IO) {
            if (!PromptQueueApi.sendQueuedPromptNow(s.url, s.token, id)) {
                handleSendQueuedNowFailed(s, sid, item, myEpoch)
            }
        }
    }

    private suspend fun handleSendQueuedNowFailed(
        s: RedstartUiState,
        sid: String,
        item: QueuedFollowUp?,
        myEpoch: Long,
    ) {
        if (myEpoch != rt.connectionEpoch.get()) return
        val mySeq = rt.promptQueueStore.beginFetchSeq(sid)
        val remoteQueue = PromptQueueApi.fetchQueue(s.url, s.token, sid)
        if (myEpoch != rt.connectionEpoch.get()) return
        val updatedQueue = if (remoteQueue != null) {
            rt.promptQueueStore.replaceSessionIfSeqMatches(sid, mySeq, remoteQueue)
        } else {
            item?.let { rt.promptQueueStore.restoreItemIfAbsent(sid, it) }
        }
        rt.state.update { cur ->
            SessionLifecycleReducers.applySendQueuedNowFailed(cur, sid, updatedQueue, syncedWithServer = remoteQueue != null)
        }
        rt.sessionRefresher.syncActiveTurns()
        rt.stopTurnServiceIfIdle()
    }

    private fun deleteRemoteQueuedPrompt(
        url: String,
        token: String?,
        sid: String,
        id: String,
        failBanner: String,
        resyncTurns: Boolean,
    ) {
        val myEpoch = rt.connectionEpoch.get()
        rt.scope.launch(Dispatchers.IO) {
            if (!PromptQueueApi.deleteQueuedPrompt(url, token, id) && myEpoch == rt.connectionEpoch.get()) {
                rt.sessionRefresher.refreshQueueForSession(sid, expectedEpoch = myEpoch)
                if (resyncTurns) rt.sessionRefresher.syncActiveTurns(expectedEpoch = myEpoch)
                rt.state.update { it.withBanner(failBanner) }
            }
        }
    }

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
        if (tryEnqueueActivePrompt(trimmed, imagesToSend, resourcesToSend, audioClip, interrupt, clearComposerDraft, quickReply)) {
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
        val job = createPromptTurnJob(activeClient, owner, currentState.cwd, msgId, trimmed, imagesToSend, audioClip, resourcesToSend, wasGenerating, quickReply)
        rt.activePromptJob = job
        prepareOptimisticPromptTurn(sessionId, msgId, trimmed, audioClip, imagesToSend, resourcesToSend, wasGenerating, clearComposerDraft)
        job.start()
        return true
    }

    private fun isReadyForPromptDispatch(state: RedstartUiState): Boolean =
        rt.client != null && state.isConnected && state.sessionId != null && !rt.pendingConnectActions.isConnectInFlight()

    @Suppress("LongParameterList")
    private fun tryEnqueueActivePrompt(
        trimmed: String,
        imagesToSend: List<PendingImageAttachment>,
        resourcesToSend: List<PromptResourceAttachment>,
        audioClip: RecordedAudioClip?,
        interrupt: Boolean,
        clearComposerDraft: Boolean = true,
        quickReply: ActiveQuickReplyContext? = null,
    ): Boolean {
        val s = rt.state.value
        val sid = s.sessionId ?: return false
        val isBusy = s.isGenerating || s.activeTurns.containsKey(sid)
        if (interrupt || !isBusy || !isReadyForPromptDispatch(s) || s.isLoadingSession) return false
        quickReply?.onClearNotification?.invoke()
        val (entry, nextQueue) = rt.promptQueueStore.enqueue(sid, trimmed, imagesToSend, resourcesToSend, audioClip)
        if (clearComposerDraft) rt.draftStore.remove(s.activeHostId, sid)
        rt.state.update { SessionLifecycleReducers.applyQueuedPrompt(it, sid, nextQueue, clearComposerDraft) }
        if (s.url.isNotBlank()) {
            persistEnqueuedPromptAsync(s, sid, entry.id, trimmed, imagesToSend, resourcesToSend, audioClip, quickReply)
        } else {
            quickReply?.onDispatchSettled?.invoke()
        }
        return true
    }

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
    ) {
        val myEpoch = rt.connectionEpoch.get()
        val req = EnqueuePromptPayload(sid, s.activeAgentId, s.cwd, trimmed, imagesToSend, resourcesToSend, audioClip)
        val qrTracker = quickReply?.let { ActiveQuickReplyTracker(rt.application, it) }
        val job = rt.scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            val createdId = PromptQueueApi.enqueuePrompt(s.url, s.token, req)
            val wasCancelledLocally = rt.cancelledPendingQueueIds.remove(entryId)
            if (createdId == null && !wasCancelledLocally) {
                qrTracker?.reportFailure(IllegalStateException("Couldn't queue follow-up"))
            } else {
                qrTracker?.markSucceeded()
            }
            if (myEpoch != rt.connectionEpoch.get()) return@launch
            when {
                wasCancelledLocally -> {
                    if (!createdId.isNullOrBlank()) PromptQueueApi.deleteQueuedPrompt(s.url, s.token, createdId)
                    rt.sessionRefresher.refreshQueueForSession(sid, expectedEpoch = myEpoch)
                }
                createdId != null -> rt.sessionRefresher.refreshQueueForSession(sid, expectedEpoch = myEpoch)
                else -> {
                    val (_, rem) = rt.promptQueueStore.takeById(sid, entryId)
                    rt.state.update { SessionLifecycleReducers.applyEnqueuePromptFailed(it, sid, rem, trimmed, imagesToSend, resourcesToSend) }
                }
            }
        }
        qrTracker?.let { t -> job.invokeOnCompletion { t.onJobCompleted(it) } }
        job.start()
    }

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
        sessionCwd: String,
        msgId: String,
        trimmed: String,
        imagesToSend: List<PendingImageAttachment>,
        audioClip: RecordedAudioClip?,
        resourcesToSend: List<PromptResourceAttachment>,
        wasGenerating: Boolean,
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
            val succeeded = handlePromptErrorIfAny(outcome.error, sessionId, msgId, trimmed, imagesToSend, resourcesToSend, myTurnGen, myEpoch)
            finalizePromptTurn(owner, succeeded, outcome.stopReason, myEpoch)
        }
        qrTracker?.let { t -> job.invokeOnCompletion { t.onJobCompleted(it) } }
        return job
    }

    private fun stagePromptForReconnect(currentState: RedstartUiState, text: String, audioClip: RecordedAudioClip?) {
        if (currentState.url.isBlank()) return
        rt.pendingPromptAfterConnect = QueuedPrompt(text, audioClip, currentState.url.trim(), currentState.sessionId)
        rt.state.update { it.withBanner("Resuming session…").copy(composerDraft = "") }
        if (!rt.pendingConnectActions.isConnectInFlight() && rt.connectJob?.isActive != true) {
            rt.reconnectCoordinator.cancel(resetAttempts = true)
            rt.onConnect(currentState.url, currentState.cwd, currentState.token, currentState.hostName, currentState.sessionId, false)
        }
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
        rt.voiceCoordinator.syncDrivingModeState()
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
        sessionId: String,
        msgId: String,
        trimmed: String,
        imagesToSend: List<PendingImageAttachment>,
        resourcesToSend: List<PromptResourceAttachment>,
        myTurnGen: Long,
        myEpoch: Long,
    ): Boolean {
        if (lastError == null) return true
        if (rt.isStaleTurn(myTurnGen, myEpoch)) return false
        if (SessionHistoryReconciler.isTransientBusyError(lastError.message)) {
            rt.state.update { cur ->
                if (cur.sessionId != sessionId || rt.isStaleTurn(myTurnGen, myEpoch)) cur
                else cur.withBanner("Previous turn is still wrapping up — try sending again in a moment.").copy(
                    items = cur.items.filterNot { it.id == msgId },
                    composerDraft = cur.composerDraft.ifBlank { trimmed },
                    pendingImages = cur.pendingImages.ifEmpty { imagesToSend },
                    pendingResources = cur.pendingResources.ifEmpty { resourcesToSend },
                )
            }
        } else {
            val errId = "e-${rt.nextLocalId.getAndIncrement()}"
            rt.state.update { cur ->
                if (cur.sessionId != sessionId || rt.isStaleTurn(myTurnGen, myEpoch)) cur
                else cur.copy(items = cur.items + TimelineItem.Chat(id = errId, sender = "Error", body = lastError.message ?: "Prompt failed"))
            }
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
    )

    private fun commitFinalizedTurnState(
        myTurnGen: Long,
        myEpoch: Long,
        sessionId: String,
        completedNormally: Boolean,
        stats: TurnStats,
        thoughtMs: Long?,
    ): FinalizedTurnCapture? {
        var capture: FinalizedTurnCapture? = null
        rt.state.update { cur ->
            when {
                rt.isStaleTurn(myTurnGen, myEpoch) -> { capture = null; cur }
                cur.sessionId == sessionId -> {
                    val next = SessionHistoryReconciler.applyCompletedStats(cur, stats, thoughtMs)
                    capture = FinalizedTurnCapture(
                        wasStillActive = true,
                        items = next.items,
                        title = sessionTitleIn(next, sessionId),
                        hostSubText = rt.hostManager.notificationHostSubText(next),
                        agentId = cur.activeAgentId,
                    )
                    next
                }
                else -> {
                    capture = FinalizedTurnCapture(
                        wasStillActive = false,
                        items = cur.items,
                        title = sessionTitleIn(cur, sessionId),
                        hostSubText = rt.hostManager.notificationHostSubText(cur),
                        agentId = cur.activeAgentId,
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
        val (stats, thoughtMs) = snapshotCompletedTurnStats()
        val capture = commitFinalizedTurnState(myTurnGen, myEpoch, sessionId, completedNormally, stats, thoughtMs) ?: return
        if (rt.isStaleTurn(myTurnGen, myEpoch)) return
        if (capture.wasStillActive) rt.voiceCoordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = completedNormally)
        rt.stopTurnServiceIfIdle()
        if (completedNormally && !rt.isStaleTurn(myTurnGen, myEpoch)) {
            val turnHostId = rt.epochHostIds[myEpoch].orEmpty()
            RedstartNotifications.notifyCompletedTurnFromTimeline(
                rt.application, capture.title, capture.items, sessionId, capture.wasStillActive,
                hostId = turnHostId.ifBlank { null }, hostName = capture.hostSubText, agentId = capture.agentId,
            )
        }
        if (!rt.isStaleTurn(myTurnGen, myEpoch) && myEpoch == rt.connectionEpoch.get()) {
            rt.refreshSessionsAndWorktrees(expectedEpoch = myEpoch)
            if (succeeded && rt.state.value.sessionId == sessionId) {
                rt.sessionRefresher.refreshQueueForSession(sessionId, expectedEpoch = myEpoch)
            }
        }
    }
}
