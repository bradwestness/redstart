package cc.westness.redstart

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import uniffi.redstart_core.CoreDomainSlots
import uniffi.redstart_core.CorePanelActionOutcome
import uniffi.redstart_core.CorePanelBlock
import uniffi.redstart_core.CoreSessionPanel

internal interface DynamicPanelsClient {
    fun fetchSessionPanels(wsUrl: String, token: String?, sessionId: String, cwd: String?): List<CoreSessionPanel>?

    @Suppress("LongParameterList")
    fun toggleChecklist(
        wsUrl: String,
        token: String?,
        sessionId: String,
        panelId: String,
        checklistId: String,
        itemId: String,
        checked: Boolean,
        agentId: String?,
        cwd: String?,
    ): CorePanelActionOutcome?

    @Suppress("LongParameterList")
    fun invokeAction(
        wsUrl: String,
        token: String?,
        sessionId: String,
        panelId: String,
        actionId: String,
        value: String?,
        agentId: String?,
        cwd: String?,
    ): CorePanelActionOutcome?

    fun dismissPanel(wsUrl: String, token: String?, sessionId: String, panelId: String): Boolean
}

private object DefaultDynamicPanelsClient : DynamicPanelsClient {
    override fun fetchSessionPanels(wsUrl: String, token: String?, sessionId: String, cwd: String?): List<CoreSessionPanel>? =
        DynamicPanelsApi.fetchSessionPanels(wsUrl, token, sessionId, cwd)

    override fun toggleChecklist(
        wsUrl: String,
        token: String?,
        sessionId: String,
        panelId: String,
        checklistId: String,
        itemId: String,
        checked: Boolean,
        agentId: String?,
        cwd: String?,
    ): CorePanelActionOutcome? = DynamicPanelsApi.toggleChecklist(
        wsUrl, token, sessionId, panelId, checklistId, itemId, checked, agentId, cwd,
    )

    override fun invokeAction(
        wsUrl: String,
        token: String?,
        sessionId: String,
        panelId: String,
        actionId: String,
        value: String?,
        agentId: String?,
        cwd: String?,
    ): CorePanelActionOutcome? = DynamicPanelsApi.invokeAction(
        wsUrl, token, sessionId, panelId, actionId, value, agentId, cwd,
    )

    override fun dismissPanel(wsUrl: String, token: String?, sessionId: String, panelId: String): Boolean =
        DynamicPanelsApi.dismissPanel(wsUrl, token, sessionId, panelId)
}

/**
 * Coordinates session-scoped Dynamic Agent Panels on Android using `redstart-core`'s
 * single-writer `CoreDomainSlots` fencing and typed UniFFI REST APIs.
 */
internal class DynamicPanelsCoordinator(
    private val scope: CoroutineScope,
    private val state: MutableStateFlow<RedstartUiState>,
    private val currentEpoch: () -> Long,
    private val slots: CoreDomainSlots = CoreDomainSlots("panels"),
    private val onRefreshQueue: (String) -> Unit,
    private val client: DynamicPanelsClient = DefaultDynamicPanelsClient,
) {
    private val lock = Any()
    private var fetchJob: Job? = null
    private val mutationJobs = HashSet<Job>()
    private val itemToggleJobs = HashMap<String, Job>()

    fun resetForHostChange() {
        val toCancel = synchronized(lock) {
            slots.resetHost()
            buildList {
                fetchJob?.let(::add); fetchJob = null
                addAll(mutationJobs)
                mutationJobs.clear()
                addAll(itemToggleJobs.values)
                itemToggleJobs.clear()
            }
        }
        toCancel.forEach { it.cancel() }
        state.update { it.copy(sessionPanels = emptyList()) }
    }

    private fun cancelFetchJob() {
        val prev = synchronized(lock) {
            slots.invalidateSlot("fetch")
            fetchJob.also { fetchJob = null }
        }
        prev?.cancel()
    }

    private fun launchMutation(
        expectedGen: Long,
        expectedEpoch: Long,
        block: suspend CoroutineScope.() -> Unit,
    ): Boolean {
        val job = scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY, block = block)
        val registered = synchronized(lock) {
            if (expectedEpoch != currentEpoch() || !slots.isHostCurrent(expectedGen)) {
                job.cancel()
                false
            } else {
                mutationJobs.add(job)
                true
            }
        }
        if (!registered) return false
        job.invokeOnCompletion { synchronized(lock) { mutationJobs.remove(job) } }
        job.start()
        return true
    }

    private fun isSessionStateCurrent(cur: RedstartUiState, epoch: Long, gen: Long, sid: String): Boolean =
        epoch == currentEpoch() && slots.isHostCurrent(gen) && cur.sessionId?.trim() == sid

    private fun isFetchSlotCurrent(epoch: Long, gen: Long, seq: Long): Boolean =
        epoch == currentEpoch() && slots.isSlotCurrent("fetch", gen, seq)

    private fun clearStaleSessionPanels(expectedEpoch: Long, sid: String) {
        state.update { cur ->
            val hasStale = cur.sessionPanels.any { it.sessionId != sid }
            if (expectedEpoch == currentEpoch() && cur.sessionId?.trim() == sid && hasStale) {
                cur.copy(sessionPanels = emptyList())
            } else {
                cur
            }
        }
    }

    private fun launchSlottedFetch(
        gen: Long,
        expectedEpoch: Long,
        block: suspend CoroutineScope.(Long) -> Unit,
    ) {
        var assignedSeq = 0L
        val job = scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) { block(assignedSeq) }
        val prev = synchronized(lock) {
            val ticket = if (expectedEpoch == currentEpoch() && slots.isHostCurrent(gen)) {
                slots.beginSlot("fetch", gen)
            } else {
                null
            }
            if (ticket == null) {
                job.cancel()
                return
            }
            assignedSeq = ticket.opSeq
            fetchJob.also { fetchJob = job }
        }
        prev?.cancel()
        job.start()
    }

    private fun launchSerializedItemToggle(
        itemSlot: String,
        gen: Long,
        epoch: Long,
        block: suspend CoroutineScope.(Long, Job?) -> Unit,
    ) {
        var assignedSeq = 0L
        var prevItemJob: Job? = null
        val job = scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            block(assignedSeq, prevItemJob)
        }
        val registered = synchronized(lock) {
            val ticket = if (epoch == currentEpoch() && slots.isHostCurrent(gen)) {
                slots.beginSlot(itemSlot, gen)
            } else {
                null
            }
            if (ticket == null) {
                job.cancel()
                false
            } else {
                assignedSeq = ticket.opSeq
                prevItemJob = itemToggleJobs.put(itemSlot, job)
                mutationJobs.add(job)
                true
            }
        }
        if (!registered) return
        job.invokeOnCompletion {
            synchronized(lock) {
                mutationJobs.remove(job)
                if (itemToggleJobs[itemSlot] === job) itemToggleJobs.remove(itemSlot)
            }
        }
        job.start()
    }

    private fun updateStateIfSessionCurrent(
        epoch: Long,
        gen: Long,
        sid: String,
        transform: (RedstartUiState) -> RedstartUiState,
    ): Boolean {
        var applied = false
        state.update { cur ->
            if (isSessionStateCurrent(cur, epoch, gen, sid)) {
                applied = true
                transform(cur)
            } else {
                applied = false
                cur
            }
        }
        return applied
    }

    fun refreshPanels(expectedEpoch: Long = currentEpoch()) {
        if (expectedEpoch != currentEpoch()) return
        val snap = state.value
        val sid = snap.sessionId?.trim().orEmpty()
        val url = snap.url.trim()
        if (sid.isEmpty() || url.isEmpty()) {
            cancelFetchJob()
            state.update { it.copy(sessionPanels = emptyList()) }
            return
        }
        clearStaleSessionPanels(expectedEpoch, sid)
        val gen = slots.hostGen()
        launchSlottedFetch(gen, expectedEpoch) { seq ->
            val fetched = client.fetchSessionPanels(
                wsUrl = url,
                token = snap.token,
                sessionId = sid,
                cwd = snap.cwd.takeIf { it.isNotBlank() },
            ) ?: return@launchSlottedFetch
            if (!isActive || !isFetchSlotCurrent(expectedEpoch, gen, seq)) return@launchSlottedFetch
            state.update { cur ->
                if (isFetchSlotCurrent(expectedEpoch, gen, seq) && cur.sessionId?.trim() == sid) {
                    cur.copy(sessionPanels = fetched)
                } else {
                    cur
                }
            }
        }
    }

    fun handlePanelsChanged(epoch: Long, sessionId: String, @Suppress("UNUSED_PARAMETER") reason: String) {
        if (epoch != currentEpoch()) return
        val activeSid = state.value.sessionId?.trim().orEmpty()
        if (sessionId.isNotBlank() && sessionId.trim() != activeSid) return
        refreshPanels(expectedEpoch = epoch)
    }

    @Suppress("LongParameterList")
    private fun reconcileFailedChecklistToggle(
        epoch: Long,
        gen: Long,
        sid: String,
        itemSlot: String,
        seq: Long,
        panelId: String,
        checklistId: String,
        itemId: String,
        checked: Boolean,
        errorMsg: String?,
    ) {
        if (!slots.isSlotCurrent(itemSlot, gen, seq)) return
        val applied = updateStateIfSessionCurrent(epoch, gen, sid) { cur ->
            if (!slots.isSlotCurrent(itemSlot, gen, seq)) {
                cur
            } else {
                cur.copy(
                    sessionPanels = applyOptimisticChecklist(cur.sessionPanels, panelId, checklistId, itemId, !checked),
                ).withBanner(errorMsg ?: "Failed updating checklist.")
            }
        }
        if (applied && slots.isSlotCurrent(itemSlot, gen, seq)) {
            refreshPanels(expectedEpoch = epoch)
        }
    }

    fun toggleChecklistItem(panelId: String, checklistId: String, itemId: String, checked: Boolean) {
        val snap = state.value
        val sid = snap.sessionId?.trim().orEmpty()
        val url = snap.url.trim()
        if (sid.isEmpty() || url.isEmpty()) return
        val epoch = currentEpoch()
        val gen = slots.hostGen()
        val itemSlot = "check:$sid:$panelId:$checklistId:$itemId"
        updateStateIfSessionCurrent(epoch, gen, sid) { cur ->
            cur.copy(
                sessionPanels = applyOptimisticChecklist(cur.sessionPanels, panelId, checklistId, itemId, checked),
            )
        }
        launchSerializedItemToggle(itemSlot, gen, epoch) { seq, prevItemJob ->
            prevItemJob?.join()
            if (!isActive || epoch != currentEpoch() || !slots.isSlotCurrent(itemSlot, gen, seq)) {
                return@launchSerializedItemToggle
            }
            val outcome = client.toggleChecklist(
                wsUrl = url,
                token = snap.token,
                sessionId = sid,
                panelId = panelId,
                checklistId = checklistId,
                itemId = itemId,
                checked = checked,
                agentId = snap.activeAgentId,
                cwd = snap.cwd.takeIf { it.isNotBlank() },
            )
            if (!isActive || epoch != currentEpoch() || !slots.isHostCurrent(gen)) return@launchSerializedItemToggle
            if (outcome == null || !outcome.ok) {
                reconcileFailedChecklistToggle(
                    epoch, gen, sid, itemSlot, seq, panelId, checklistId, itemId, checked, outcome?.error,
                )
                return@launchSerializedItemToggle
            }
            if (outcome.mode == "enqueued" && state.value.sessionId?.trim() == sid) {
                onRefreshQueue(sid)
            }
        }
    }

    private fun formatActionBanner(outcome: CorePanelActionOutcome?): String = when {
        outcome == null || !outcome.ok -> outcome?.error ?: "Panel action failed."
        outcome.mode == "suggest_terminal" -> "Suggested command sent to Private Shell."
        else -> "Sent panel action to agent."
    }

    fun invokeAction(panelId: String, actionId: String, value: String? = null) {
        val snap = state.value
        val sid = snap.sessionId?.trim().orEmpty()
        val url = snap.url.trim()
        if (sid.isEmpty() || url.isEmpty()) return
        val epoch = currentEpoch()
        val gen = slots.hostGen()
        launchMutation(gen, epoch) {
            val outcome = client.invokeAction(
                wsUrl = url,
                token = snap.token,
                sessionId = sid,
                panelId = panelId,
                actionId = actionId,
                value = value,
                agentId = snap.activeAgentId,
                cwd = snap.cwd.takeIf { it.isNotBlank() },
            )
            if (!isActive || epoch != currentEpoch() || !slots.isHostCurrent(gen)) return@launchMutation
            val applied = updateStateIfSessionCurrent(epoch, gen, sid) { cur ->
                cur.withBanner(formatActionBanner(outcome))
            }
            if (applied && outcome?.ok == true && outcome.mode == "enqueued") {
                onRefreshQueue(sid)
            }
        }
    }

    fun dismissPanel(panelId: String) {
        val snap = state.value
        val sid = snap.sessionId?.trim().orEmpty()
        val url = snap.url.trim()
        if (sid.isEmpty() || url.isEmpty()) return
        val epoch = currentEpoch()
        val gen = slots.hostGen()
        updateStateIfSessionCurrent(epoch, gen, sid) { cur ->
            cur.copy(sessionPanels = cur.sessionPanels.filterNot { it.panelId == panelId })
        }
        launchMutation(gen, epoch) {
            val ok = client.dismissPanel(wsUrl = url, token = snap.token, sessionId = sid, panelId = panelId)
            if (!isActive || epoch != currentEpoch() || !slots.isHostCurrent(gen) || ok) return@launchMutation
            val sameSession = updateStateIfSessionCurrent(epoch, gen, sid) { cur ->
                cur.withBanner("Failed dismissing panel.")
            }
            if (sameSession) refreshPanels(expectedEpoch = epoch)
        }
    }

    companion object {
        internal fun applyOptimisticChecklist(
            panels: List<CoreSessionPanel>,
            panelId: String,
            checklistId: String,
            itemId: String,
            checked: Boolean,
        ): List<CoreSessionPanel> = panels.map { panel ->
            if (panel.panelId != panelId) return@map panel
            panel.copy(
                blocks = panel.blocks.map { block ->
                    if (block is CorePanelBlock.Checklist && block.id == checklistId) {
                        block.copy(
                            items = block.items.map { item ->
                                if (item.id == itemId) item.copy(checked = checked) else item
                            },
                        )
                    } else {
                        block
                    }
                },
            )
        }
    }
}
