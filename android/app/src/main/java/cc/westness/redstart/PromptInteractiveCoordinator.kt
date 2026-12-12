package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.redstart_core.PermissionOption
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Owns active-turn control operations (cancel, compact, config options) and interactive
 * permission/elicitation responses with optimistic UI updates + revert on RPC failure.
 */
internal class PromptInteractiveCoordinator(
    private val rt: ViewModelRuntime,
) {
    fun compactCurrentSession() {
        val activeClient = rt.client ?: return
        val s = rt.state.value
        val sid = s.sessionId ?: return
        if (s.isGenerating || s.activeTurns.containsKey(sid) || rt.activePromptJob?.isActive == true) {
            rt.state.update { it.withBanner("Wait for the current turn to finish before compacting.") }
            return
        }
        val myEpoch = rt.connectionEpoch.get()
        rt.state.update { it.copy(isGenerating = true, activityLabel = "Compacting context…") }
        rt.scope.launch(Dispatchers.IO) {
            val errMsg = try {
                activeClient.compactSession(sid)
                null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                "Compaction failed: ${formatRedstartError(e)}"
            }
            if (myEpoch == rt.connectionEpoch.get()) {
                rt.state.update { SessionLifecycleReducers.applyCompactionFinished(it, sid, errMsg) }
                rt.stopTurnServiceIfIdle()
                rt.sessionRefresher.syncActiveTurns()
            }
        }
    }

    fun setConfigOption(configId: String, value: String) {
        val myEpoch = rt.connectionEpoch.get()
        val activeClient = rt.client ?: return
        val sessionId = rt.state.value.sessionId ?: return
        if (myEpoch != rt.connectionEpoch.get()) return
        rt.scope.launch(Dispatchers.IO) {
            runCatching { activeClient.setConfigOption(sessionId, configId, value) }.onSuccess {
                if (myEpoch != rt.connectionEpoch.get()) return@launch
                rt.state.update { cur ->
                    if (cur.sessionId != sessionId) cur
                    else cur.copy(configOptions = AgentDialectHelpers.applyConfigOptionValue(cur.configOptions, configId, value))
                }
            }.onFailure { err ->
                if (err is CancellationException) throw err
                if (myEpoch == rt.connectionEpoch.get()) {
                    rt.state.update { it.withBanner("Failed to update setting: ${err.message}") }
                }
            }
        }
    }

    fun cancelActiveTurn(onSettled: (() -> Unit)? = null, expectedHostId: String? = null) {
        val snap = rt.state.value
        if (!expectedHostId.isNullOrBlank() && snap.activeHostId != expectedHostId.trim()) {
            onSettled?.invoke()
            return
        }
        rt.voiceCoordinator.stopSpeaking()
        val activeClient = rt.client
        val sessionId = snap.sessionId
        if (activeClient == null || sessionId == null || !snap.isConnected || rt.pendingConnectActions.isConnectInFlight()) {
            rt.stopTurnServiceIf { !NotificationQuickReply.hasActiveBackgroundReplies() }
            onSettled?.invoke()
            return
        }
        val myEpoch = rt.connectionEpoch.get()
        val myTurnGen = rt.turnGeneration.get()
        val job = rt.scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            val cancelErr = runCatching { activeClient.cancelTurn(sessionId) }.exceptionOrNull()
            if (cancelErr != null) {
                if (cancelErr is CancellationException) throw cancelErr
                if (!rt.isStaleTurn(myTurnGen, myEpoch)) {
                    rt.state.update { it.withBanner("Couldn't cancel turn: ${formatRedstartError(cancelErr)}") }
                    rt.sessionRefresher.syncActiveTurns(expectedEpoch = myEpoch)
                }
                return@launch
            }
            if (rt.isStaleTurn(myTurnGen, myEpoch)) return@launch
            if (!rt.turnGeneration.compareAndSet(myTurnGen, myTurnGen + 1)) return@launch
            applyCancelledTurnState(sessionId, myTurnGen + 1, myEpoch)
        }
        if (onSettled != null) job.invokeOnCompletion { rt.stopTurnServiceIfIdle(); onSettled() }
        job.start()
    }

    private fun applyCancelledTurnState(sessionId: String, nextTurnGen: Long, myEpoch: Long) {
        rt.activePromptOwner.set(null)
        rt.activePromptJob?.cancel(CancellationException("Turn cancelled"))
        rt.activePromptJob = null
        var cancelledPermIds: List<ULong> = emptyList()
        var hostId = ""
        var agentId: String? = null
        rt.state.update { cur ->
            when {
                rt.isStaleTurn(nextTurnGen, myEpoch) -> cur
                cur.sessionId != sessionId -> cur.copy(activeTurns = cur.activeTurns - sessionId)
                else -> {
                    hostId = cur.activeHostId
                    agentId = cur.activeAgentId
                    cancelledPermIds = cur.items.filterIsInstance<TimelineItem.Permission>()
                        .filter { it.resolvedLabel == null }
                        .map { it.requestId }
                    cur.copy(
                        items = SessionHistoryReconciler.cancelOpenInteractiveItems(cur.items),
                        isGenerating = false,
                        activityLabel = null,
                        activeTurns = cur.activeTurns - sessionId,
                        planSteps = SessionHistoryReconciler.finalizePlanSteps(cur.planSteps, "cancelled"),
                    )
                }
            }
        }
        for (permId in cancelledPermIds) {
            RedstartNotifications.dismissPermissionNotification(rt.application, permId, hostId.ifBlank { null }, agentId)
        }
        rt.voiceCoordinator.syncHandsFreeModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
        rt.stopTurnServiceIfIdle()
    }

    internal fun submitPermissionResponse(requestId: ULong, rpc: suspend () -> Unit) =
        launchInteractiveResponse(rpc) { cur, err ->
            ElicitationStateReducers.revertPermissionResolution(cur, requestId, "Failed sending permission response: ${formatRedstartError(err)}")
        }

    internal fun launchInteractiveResponse(
        rpc: suspend () -> Unit,
        onSettled: (() -> Unit)? = null,
        onFailure: ((Throwable) -> Unit)? = null,
        revert: (RedstartUiState, Throwable) -> RedstartUiState,
    ) = launchInteractiveResponseWithDraft(rpc, onSettled, onFailure, null, revert)

    @Suppress("LongParameterList")
    private fun launchInteractiveResponseWithDraft(
        rpc: suspend () -> Unit,
        onSettled: (() -> Unit)? = null,
        onFailure: ((Throwable) -> Unit)? = null,
        restoreDraftOnRevert: String? = null,
        revert: (RedstartUiState, Throwable) -> RedstartUiState,
    ) {
        val myEpoch = rt.connectionEpoch.get()
        val mySelectGen = rt.selectSessionGen.get()
        val targetSid = rt.state.value.sessionId
        val targetHostId = rt.state.value.activeHostId
        val settled = AtomicBoolean(false)
        val job = rt.scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            runCatching { rpc() }.onSuccess { settled.set(true) }.onFailure { err ->
                if (err is CancellationException) throw err
                settled.set(true)
                onFailure?.invoke(err)
                val reverted = applyInteractiveRevert(myEpoch, mySelectGen, targetSid, targetHostId, restoreDraftOnRevert, err, revert)
                if (reverted && rt.sameSessionContext(myEpoch, mySelectGen, targetSid)) {
                    rt.voiceCoordinator.syncHandsFreeModeState(checkInteractiveItems = true, resetInteractiveAnnouncement = true)
                    rt.syncTurnServiceInteractiveStatus()
                }
            }
        }
        if (onSettled != null || onFailure != null) {
            job.invokeOnCompletion { c -> if (c is CancellationException && !settled.get()) onFailure?.invoke(c); onSettled?.invoke() }
        }
        job.start()
    }

    @Suppress("LongParameterList")
    private fun applyInteractiveRevert(
        myEpoch: Long,
        mySelectGen: Long,
        targetSid: String?,
        targetHostId: String,
        restoreDraftOnRevert: String?,
        err: Throwable,
        revert: (RedstartUiState, Throwable) -> RedstartUiState,
    ): Boolean {
        var reverted = false
        rt.state.update { cur ->
            val same = myEpoch == rt.connectionEpoch.get() && mySelectGen == rt.selectSessionGen.get() && cur.sessionId == targetSid
            reverted = same
            if (!same) return@update cur
            val base = revert(cur, err)
            if (restoreDraftOnRevert.isNullOrBlank()) base
            else base.copy(composerDraft = DraftRestoreReducers.mergeRestoredDraftText(base.composerDraft, restoreDraftOnRevert))
        }
        if (!reverted && !restoreDraftOnRevert.isNullOrBlank() && targetSid != null && myEpoch == rt.connectionEpoch.get()) {
            rt.draftStore.mergeText(targetHostId, targetSid, restoreDraftOnRevert)
        }
        return reverted
    }

    @Suppress("LongParameterList")
    fun respondToElicitation(
        requestIdJson: String,
        action: String,
        contentJson: String?,
        onSettled: (() -> Unit)? = null,
        onFailure: ((Throwable) -> Unit)? = null,
        restoreDraftOnRevert: String? = null,
    ) {
        val snap = rt.state.value
        val activeClient = rt.client
        if (activeClient == null || !snap.isConnected || rt.pendingConnectActions.isConnectInFlight()) {
            onFailure?.invoke(IllegalStateException("Not connected"))
            onSettled?.invoke()
            return
        }
        rt.state.update { ElicitationStateReducers.resolveElicitation(it, requestIdJson, action) }
        rt.voiceCoordinator.syncHandsFreeModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
        rt.syncTurnServiceInteractiveStatus()
        launchInteractiveResponseWithDraft(
            rpc = { activeClient.respondElicitation(requestIdJson, action, contentJson) },
            onSettled = onSettled,
            onFailure = onFailure,
            restoreDraftOnRevert = restoreDraftOnRevert,
        ) { cur, err ->
            ElicitationStateReducers.revertElicitationResolution(cur, requestIdJson, "Failed sending response: ${formatRedstartError(err)}")
        }
    }

    @Suppress("LongParameterList")
    fun respondToPermission(
        requestId: ULong,
        option: PermissionOption?,
        answers: Map<String, String> = emptyMap(),
        onSettled: (() -> Unit)? = null,
        onFailure: ((Throwable) -> Unit)? = null,
        expectedHostId: String? = null,
        expectedAgentId: String? = null,
        restoreDraftOnRevert: String? = null,
    ) {
        val snap = rt.state.value
        if (!expectedHostId.isNullOrBlank() && snap.activeHostId != expectedHostId.trim()) {
            onFailure?.invoke(IllegalStateException("Host mismatch")); onSettled?.invoke(); return
        }
        if (!expectedAgentId.isNullOrBlank() && !expectedAgentId.trim().equals(snap.activeAgentId, ignoreCase = true)) {
            onFailure?.invoke(IllegalStateException("Agent mismatch")); onSettled?.invoke(); return
        }
        RedstartNotifications.dismissPermissionNotification(rt.application, requestId, snap.activeHostId.ifBlank { null }, snap.activeAgentId)
        val activeClient = rt.client
        if (activeClient == null || !snap.isConnected || rt.pendingConnectActions.isConnectInFlight()) {
            onFailure?.invoke(IllegalStateException("Not connected")); onSettled?.invoke(); return
        }
        val rawIdJson = snap.items.filterIsInstance<TimelineItem.Permission>()
            .firstOrNull { it.requestId == requestId }?.rawRequestIdJson?.takeIf { it.isNotBlank() }
        rt.state.update { ElicitationStateReducers.resolvePermission(it, requestId, option, answers) }
        rt.voiceCoordinator.syncHandsFreeModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
        rt.syncTurnServiceInteractiveStatus()
        launchInteractiveResponseWithDraft(
            rpc = {
                if (rawIdJson != null) {
                    if (answers.isNotEmpty()) activeClient.respondPermissionRawIdWithAnswers(rawIdJson, option?.optionId, answers)
                    else activeClient.respondPermissionRawId(rawIdJson, option?.optionId)
                } else {
                    if (answers.isNotEmpty()) activeClient.respondPermissionWithAnswers(requestId, option?.optionId, answers)
                    else activeClient.respondPermission(requestId, option?.optionId)
                }
            },
            onSettled = onSettled,
            onFailure = onFailure,
            restoreDraftOnRevert = restoreDraftOnRevert,
        ) { cur, err ->
            ElicitationStateReducers.revertPermissionResolution(cur, requestId, "Failed sending permission response: ${formatRedstartError(err)}")
        }
    }

    fun respondToPermissionById(
        requestId: ULong,
        optionId: String?,
        onSettled: (() -> Unit)? = null,
        expectedHostId: String? = null,
        expectedAgentId: String? = null,
    ) {
        val snap = rt.state.value
        if (!expectedHostId.isNullOrBlank() && snap.activeHostId != expectedHostId.trim()) { onSettled?.invoke(); return }
        if (!expectedAgentId.isNullOrBlank() && !expectedAgentId.trim().equals(snap.activeAgentId, ignoreCase = true)) { onSettled?.invoke(); return }
        val existing = snap.items.filterIsInstance<TimelineItem.Permission>().firstOrNull { it.requestId == requestId }
        val matchedOption = optionId?.let { id -> existing?.options?.firstOrNull { it.optionId == id } }
        if (matchedOption != null || optionId == null) {
            respondToPermission(requestId, matchedOption, onSettled = onSettled, expectedHostId = expectedHostId, expectedAgentId = expectedAgentId)
            return
        }
        RedstartNotifications.dismissPermissionNotification(rt.application, requestId, snap.activeHostId.ifBlank { null }, snap.activeAgentId)
        val activeClient = rt.client
        if (activeClient == null || !snap.isConnected || rt.pendingConnectActions.isConnectInFlight()) {
            onSettled?.invoke(); return
        }
        val rawIdJson = existing?.rawRequestIdJson?.takeIf { it.isNotBlank() }
        rt.state.update { ElicitationStateReducers.markPermissionApproved(it, requestId) }
        rt.voiceCoordinator.syncHandsFreeModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
        rt.syncTurnServiceInteractiveStatus()
        launchInteractiveResponse(
            rpc = {
                if (rawIdJson != null) activeClient.respondPermissionRawId(rawIdJson, optionId)
                else activeClient.respondPermission(requestId, optionId)
            },
            onSettled = onSettled,
        ) { cur, err ->
            ElicitationStateReducers.revertPermissionResolution(cur, requestId, "Failed sending permission response: ${formatRedstartError(err)}")
        }
    }

    fun handleComposerElicitationReply(
        sessionId: String?,
        reply: ComposerQuestionReply,
        clearComposerDraft: Boolean = true,
        quickReply: ActiveQuickReplyContext? = null,
    ): Boolean {
        if (reply is ComposerQuestionReply.Blocked) {
            if (clearComposerDraft) rt.state.update { it.withBanner("Agent is waiting for the input card above — submit or decline it first.") }
            return false
        }
        if (rt.client == null || !rt.state.value.isConnected || rt.pendingConnectActions.isConnectInFlight()) {
            if (clearComposerDraft) rt.state.update { it.withBanner("Not connected — reconnect before sending response.") }
            return false
        }
        quickReply?.onClearNotification?.invoke()
        val submittedDraft = if (clearComposerDraft) rt.state.value.composerDraft.takeIf { it.isNotBlank() } else null
        if (clearComposerDraft) {
            sessionId?.let { rt.draftStore.remove(rt.state.value.activeHostId, it) }
            rt.state.update { it.copy(composerDraft = "") }
        }
        val qrTracker = quickReply?.let { ActiveQuickReplyTracker(rt.application, it) }
        val onFail: ((Throwable) -> Unit)? = qrTracker?.let { t -> { err -> t.reportFailure(err) } }
        val onDone: (() -> Unit)? = qrTracker?.let { t -> { t.onJobCompleted(null) } }
        when (reply) {
            is ComposerQuestionReply.ElicitationAnswer -> respondToElicitation(
                reply.requestIdJson, "accept", reply.contentJson, onDone, onFail, restoreDraftOnRevert = submittedDraft,
            )
            is ComposerQuestionReply.PermissionAnswer -> respondToPermission(
                reply.requestId, reply.option, reply.answers, onDone, onFail, restoreDraftOnRevert = submittedDraft,
            )
            ComposerQuestionReply.Blocked -> Unit
        }
        return true
    }
}
