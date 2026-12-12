package cc.westness.redstart

import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.redstart_core.PromptResourceAttachment

/**
 * Owns server-backed prompt queue mutations (remove, edit via atomic DELETE take, send-now steer,
 * and optimistic busy-turn enqueue + failure draft preservation).
 */
internal class PromptQueueCoordinator(
    private val rt: ViewModelRuntime,
    private val onDispatchPendingNow: (QueuedFollowUp) -> Unit,
) {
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
        if (id.startsWith("pending-") || s.url.isBlank()) {
            val (item, remaining) = rt.promptQueueStore.takeById(sid, id)
            if (item == null) return
            if (id.startsWith("pending-")) rt.cancelledPendingQueueIds.add(id)
            val taken = TakenQueuedPrompt(item.text, item.images, item.resources)
            rt.state.update { DraftRestoreReducers.applyTakenQueuedPromptToState(it, sid, remaining, taken) }
            return
        }
        val myEpoch = rt.connectionEpoch.get()
        val hostId = s.activeHostId
        rt.scope.launch(Dispatchers.IO) {
            when (val res = PromptQueueApi.takeQueuedPrompt(s.url, s.token, id)) {
                is TakeQueuedPromptResult.Taken -> applyTakenPrompt(myEpoch, hostId, sid, id, res.prompt)
                TakeQueuedPromptResult.NotFound -> handleEditFailed(myEpoch, sid, "Queued prompt already started — synced with server")
                TakeQueuedPromptResult.Failed -> handleEditFailed(myEpoch, sid, "Couldn't edit queued prompt — check connection and retry")
            }
        }
    }

    private fun applyTakenPrompt(
        myEpoch: Long,
        hostId: String,
        sid: String,
        id: String,
        prompt: TakenQueuedPrompt,
    ) {
        if (myEpoch != rt.connectionEpoch.get()) {
            rt.draftStore.mergeDraft(hostId, sid, prompt.text, prompt.images, prompt.resources)
            return
        }
        val (_, remaining) = rt.promptQueueStore.takeById(sid, id)
        var appliedToActive = false
        rt.state.update { cur ->
            if (myEpoch != rt.connectionEpoch.get() || cur.sessionId != sid) {
                appliedToActive = false
                cur
            } else {
                appliedToActive = true
                DraftRestoreReducers.applyTakenQueuedPromptToState(cur, sid, remaining, prompt)
            }
        }
        if (!appliedToActive) {
            rt.draftStore.mergeDraft(hostId, sid, prompt.text, prompt.images, prompt.resources)
        }
    }

    private fun handleEditFailed(myEpoch: Long, sid: String, banner: String) {
        if (myEpoch != rt.connectionEpoch.get()) return
        rt.sessionRefresher.refreshQueueForSession(sid, expectedEpoch = myEpoch)
        rt.sessionRefresher.syncActiveTurns(expectedEpoch = myEpoch)
        rt.updateStateForEpoch(myEpoch) { it.withBanner(banner) }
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
                onDispatchPendingNow(item)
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

    @Suppress("LongParameterList")
    fun tryEnqueueActivePrompt(
        isReady: Boolean,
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
        if (interrupt || !isBusy || !isReady || s.isLoadingSession) return false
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
    fun persistEnqueuedPromptAsync(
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
            val enqueueFailed = createdId == null && !wasCancelledLocally
            if (enqueueFailed) {
                qrTracker?.reportFailure(IllegalStateException("Couldn't queue follow-up"))
            } else {
                qrTracker?.markSucceeded()
            }
            if (myEpoch != rt.connectionEpoch.get()) {
                if (enqueueFailed) rt.draftStore.mergeDraft(s.activeHostId, sid, trimmed, imagesToSend, resourcesToSend)
                return@launch
            }
            when {
                wasCancelledLocally -> {
                    if (!createdId.isNullOrBlank()) PromptQueueApi.deleteQueuedPrompt(s.url, s.token, createdId)
                    rt.sessionRefresher.refreshQueueForSession(sid, expectedEpoch = myEpoch)
                }
                createdId != null -> rt.sessionRefresher.refreshQueueForSession(sid, expectedEpoch = myEpoch)
                else -> handleEnqueueFailure(myEpoch, s.activeHostId, sid, entryId, trimmed, imagesToSend, resourcesToSend)
            }
        }
        qrTracker?.let { t -> job.invokeOnCompletion { t.onJobCompleted(it) } }
        job.start()
    }

    @Suppress("LongParameterList")
    private fun handleEnqueueFailure(
        myEpoch: Long,
        hostId: String,
        sid: String,
        entryId: String,
        trimmed: String,
        imagesToSend: List<PendingImageAttachment>,
        resourcesToSend: List<PromptResourceAttachment>,
    ) {
        val (_, rem) = rt.promptQueueStore.takeById(sid, entryId)
        var restoredActive = false
        rt.state.update { cur ->
            if (myEpoch != rt.connectionEpoch.get()) {
                restoredActive = false
                cur
            } else {
                restoredActive = cur.sessionId == sid
                SessionLifecycleReducers.applyEnqueuePromptFailed(cur, sid, rem, trimmed, imagesToSend, resourcesToSend)
            }
        }
        if (!restoredActive) {
            rt.draftStore.mergeDraft(hostId, sid, trimmed, imagesToSend, resourcesToSend)
        }
    }
}
