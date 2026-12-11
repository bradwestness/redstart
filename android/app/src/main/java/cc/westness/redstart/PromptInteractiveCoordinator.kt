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
        if (onSettled == null) rt.stopTurnServiceIf { !NotificationQuickReply.hasActiveBackgroundReplies() }
        val myEpoch = rt.connectionEpoch.get()
        val myTurnGen = rt.turnGeneration.get()
        val job = rt.scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            runCatching { activeClient.cancelTurn(sessionId) }.onFailure { if (it is CancellationException) throw it }
            if (rt.isStaleTurn(myTurnGen, myEpoch)) return@launch
            rt.state.update { cur ->
                if (rt.isStaleTurn(myTurnGen, myEpoch)) cur
                else if (cur.sessionId != sessionId) cur.copy(activeTurns = cur.activeTurns - sessionId)
                else cur.copy(
                    isGenerating = false,
                    activityLabel = null,
                    activeTurns = cur.activeTurns - sessionId,
                    planSteps = SessionHistoryReconciler.finalizePlanSteps(cur.planSteps, "cancelled"),
                )
            }
            rt.voiceCoordinator.syncDrivingModeState()
            rt.stopTurnServiceIfIdle()
        }
        if (onSettled != null) job.invokeOnCompletion { rt.stopTurnServiceIfIdle(); onSettled() }
        job.start()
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
    ) {
        val myEpoch = rt.connectionEpoch.get()
        val mySelectGen = rt.selectSessionGen.get()
        val targetSid = rt.state.value.sessionId
        val settled = AtomicBoolean(false)
        val job = rt.scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            runCatching { rpc() }.onSuccess { settled.set(true) }.onFailure { err ->
                if (err is CancellationException) throw err
                settled.set(true)
                onFailure?.invoke(err)
                var reverted = false
                rt.state.update { cur ->
                    val same = myEpoch == rt.connectionEpoch.get() && mySelectGen == rt.selectSessionGen.get() && cur.sessionId == targetSid
                    reverted = same
                    if (same) revert(cur, err) else cur
                }
                if (reverted && rt.sameSessionContext(myEpoch, mySelectGen, targetSid)) {
                    rt.voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, resetInteractiveAnnouncement = true)
                    rt.syncTurnServiceInteractiveStatus()
                }
            }
        }
        if (onSettled != null || onFailure != null) {
            job.invokeOnCompletion { c -> if (c is CancellationException && !settled.get()) onFailure?.invoke(c); onSettled?.invoke() }
        }
        job.start()
    }

    fun respondToElicitation(
        requestIdJson: String,
        action: String,
        contentJson: String?,
        onSettled: (() -> Unit)? = null,
        onFailure: ((Throwable) -> Unit)? = null,
    ) {
        val snap = rt.state.value
        val activeClient = rt.client
        if (activeClient == null || !snap.isConnected || rt.pendingConnectActions.isConnectInFlight()) {
            onFailure?.invoke(IllegalStateException("Not connected"))
            onSettled?.invoke()
            return
        }
        rt.state.update { ElicitationStateReducers.resolveElicitation(it, requestIdJson, action) }
        rt.voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
        rt.syncTurnServiceInteractiveStatus()
        launchInteractiveResponse({ activeClient.respondElicitation(requestIdJson, action, contentJson) }, onSettled, onFailure) { cur, err ->
            ElicitationStateReducers.revertElicitationResolution(cur, requestIdJson, "Failed sending response: ${formatRedstartError(err)}")
        }
    }

    fun respondToPermission(
        requestId: ULong,
        option: PermissionOption?,
        answers: Map<String, String> = emptyMap(),
        onSettled: (() -> Unit)? = null,
        onFailure: ((Throwable) -> Unit)? = null,
        expectedHostId: String? = null,
        expectedAgentId: String? = null,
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
        rt.state.update { ElicitationStateReducers.resolvePermission(it, requestId, option, answers) }
        rt.voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
        rt.syncTurnServiceInteractiveStatus()
        launchInteractiveResponse(
            rpc = {
                if (answers.isNotEmpty()) activeClient.respondPermissionWithAnswers(requestId, option?.optionId, answers)
                else activeClient.respondPermission(requestId, option?.optionId)
            },
            onSettled = onSettled,
            onFailure = onFailure,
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
        rt.state.update { ElicitationStateReducers.markPermissionApproved(it, requestId) }
        rt.voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
        rt.syncTurnServiceInteractiveStatus()
        launchInteractiveResponse({ activeClient.respondPermission(requestId, optionId) }, onSettled) { cur, err ->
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
        if (rt.client == null || !rt.state.value.isConnected) {
            if (clearComposerDraft) rt.state.update { it.withBanner("Not connected — reconnect before sending response.") }
            return false
        }
        quickReply?.onClearNotification?.invoke()
        if (clearComposerDraft) {
            sessionId?.let { rt.draftStore.remove(rt.state.value.activeHostId, it) }
            rt.state.update { it.copy(composerDraft = "") }
        }
        val qrTracker = quickReply?.let { ActiveQuickReplyTracker(rt.application, it) }
        val onFail: ((Throwable) -> Unit)? = qrTracker?.let { t -> { err -> t.reportFailure(err) } }
        val onDone: (() -> Unit)? = qrTracker?.let { t -> { t.onJobCompleted(null) } }
        when (reply) {
            is ComposerQuestionReply.ElicitationAnswer -> respondToElicitation(reply.requestIdJson, "accept", reply.contentJson, onDone, onFail)
            is ComposerQuestionReply.PermissionAnswer -> respondToPermission(reply.requestId, reply.option, reply.answers, onDone, onFail)
            ComposerQuestionReply.Blocked -> Unit
        }
        return true
    }
}
