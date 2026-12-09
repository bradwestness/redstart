package cc.westness.redstart

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.util.concurrent.atomic.AtomicLong

/**
 * Coordinates host-scoped, sequence- and epoch-guarded refreshes and inline actions for the
 * unified Needs Attention Inbox across all agents and sessions on the active host.
 */
internal class AttentionInboxCoordinator(
    private val scope: CoroutineScope,
    private val state: MutableStateFlow<RedstartUiState>,
    private val connectionEpoch: AtomicLong,
    private val onJumpToAgentSession: (agentId: String, sessionId: String, cwd: String?) -> Unit,
    private val onActionError: (message: String) -> Unit,
) {
    private val lock = Any()
    private var hostGeneration = 0L
    private var refreshSeq = 0L
    private var refreshJob: Job? = null
    private val mutationJobs = mutableSetOf<Job>()
    private val pendingReadCounts = mutableMapOf<String, Int>()

    private fun currentHostGen(): Long = synchronized(lock) { hostGeneration }

    private fun currentRefreshSeq(): Long = synchronized(lock) { refreshSeq }

    private fun addPendingReadsLocked(sids: Collection<String>) {
        for (sid in sids) {
            pendingReadCounts[sid] = (pendingReadCounts[sid] ?: 0) + 1
        }
    }

    private fun releasePendingReads(expectedHostGen: Long, sids: Collection<String>) {
        synchronized(lock) {
            if (hostGeneration != expectedHostGen) return
            for (sid in sids) {
                val next = (pendingReadCounts[sid] ?: 0) - 1
                if (next <= 0) pendingReadCounts.remove(sid) else pendingReadCounts[sid] = next
            }
        }
    }

    private fun snapshotPendingReadIds(expectedHostGen: Long): Set<String> = synchronized(lock) {
        if (hostGeneration != expectedHostGen) emptySet() else pendingReadCounts.keys.toSet()
    }

    private fun registerMutationJob(
        expectedHostGen: Long,
        expectedEpoch: Long?,
        pendingReads: Collection<String> = emptyList(),
        block: suspend CoroutineScope.() -> Unit,
    ): Job? {
        val job = scope.launch(start = CoroutineStart.LAZY, block = block)
        val registered = synchronized(lock) {
            if (hostGeneration != expectedHostGen ||
                (expectedEpoch != null && expectedEpoch != connectionEpoch.get())
            ) {
                job.cancel()
                false
            } else {
                addPendingReadsLocked(pendingReads)
                mutationJobs.add(job)
                true
            }
        }
        if (!registered) return null
        job.invokeOnCompletion { synchronized(lock) { mutationJobs.remove(job) } }
        return job
    }

    fun refresh(expectedEpoch: Long? = null) {
        if (expectedEpoch != null && expectedEpoch != connectionEpoch.get()) return
        val hostGen = currentHostGen()
        val cur = state.value
        val url = cur.url
        val token = cur.token
        val hostId = cur.activeHostId
        if (url.isBlank()) return

        var assignedSeq = 0L
        val nextJob = scope.launch(start = CoroutineStart.LAZY) {
            val fetched = withContext(Dispatchers.IO) {
                AttentionInboxApi.fetchInbox(url, token)
            } ?: return@launch
            if (assignedSeq != currentRefreshSeq() || !isCurrentHost(hostGen, hostId, url)) return@launch
            val filtered = applyPendingReadFilter(fetched, hostGen, hostId)
            state.update { s ->
                if (assignedSeq != currentRefreshSeq() || !isCurrentHostState(s, hostGen, hostId, url)) {
                    s
                } else {
                    s.copy(attentionInbox = filtered)
                }
            }
        }
        val prevJob = synchronized(lock) {
            if (hostGeneration != hostGen ||
                (expectedEpoch != null && expectedEpoch != connectionEpoch.get())
            ) {
                nextJob.cancel()
                return
            }
            assignedSeq = ++refreshSeq
            refreshJob.also { refreshJob = nextJob }
        }
        prevJob?.cancel()
        nextJob.start()
    }

    fun clear() {
        val toCancel = synchronized(lock) {
            hostGeneration++
            refreshSeq++
            buildList {
                refreshJob?.let(::add)
                refreshJob = null
                addAll(mutationJobs)
                mutationJobs.clear()
                pendingReadCounts.clear()
            }
        }
        toCancel.forEach { it.cancel() }
        state.update {
            it.copy(
                attentionInbox = AttentionInboxSnapshot.EMPTY,
                attentionBusyIds = emptySet(),
                attentionFeedback = null,
            )
        }
    }

    fun dismissFeedback() {
        state.update { it.copy(attentionFeedback = null) }
    }

    fun markActiveSessionReadIfForeground(sessionId: String?, expectedEpoch: Long? = null) {
        if (expectedEpoch != null && expectedEpoch != connectionEpoch.get()) return
        val sid = sessionId?.trim().orEmpty()
        val cur = state.value
        if (expectedEpoch != null && expectedEpoch != connectionEpoch.get()) return
        if (sid.isNotEmpty() && TurnActionBridge.isAppInForeground && cur.sessionId == sid) {
            markRead(sid, expectedEpoch = expectedEpoch)
        } else {
            refresh(expectedEpoch = expectedEpoch)
        }
    }

    fun respondPermission(item: AttentionItemUi, optionId: String?, cancelled: Boolean) {
        val perm = item.permission ?: return
        dispatchInteractiveAction(item, "Could not send permission response. Refreshing inbox…") { url, token ->
            AttentionInboxApi.respondPermission(
                wsUrl = url,
                token = token,
                agentId = item.agentId,
                sessionId = item.sessionId,
                requestIdJson = perm.requestIdJson,
                optionId = optionId,
                cancelled = cancelled,
            )
        }
    }

    fun respondElicitation(item: AttentionItemUi, action: String) {
        val elic = item.elicitation ?: return
        dispatchInteractiveAction(item, "Could not send response. Refreshing inbox…") { url, token ->
            AttentionInboxApi.respondElicitation(
                wsUrl = url,
                token = token,
                agentId = item.agentId,
                sessionId = item.sessionId,
                requestIdJson = elic.requestIdJson,
                action = action,
            )
        }
    }

    fun resolveInterruptedRun(item: AttentionItemUi, action: String) {
        val run = item.interruptedRun ?: return
        val errorMessage = when (action) {
            "resume" -> "Could not resume interrupted run. Refreshing inbox…"
            "rewind-retry" -> "Could not rewind checkpoint. Refreshing inbox…"
            else -> "Could not cancel interrupted run. Refreshing inbox…"
        }
        dispatchInteractiveAction(item, errorMessage) { url, token ->
            AttentionInboxApi.resolveInterruptedRun(
                wsUrl = url,
                token = token,
                runId = run.runId,
                action = action,
            )
        }
    }

    fun resolveParkedWait(item: AttentionItemUi, request: ParkedWaitActionRequest) {
        val wait = item.parkedWait ?: return
        val errorMessage = when (request.action) {
            "respond" -> "Could not send response to parked run. Refreshing inbox…"
            "wake" -> "Could not wake parked run. Refreshing inbox…"
            else -> "Could not cancel parked run. Refreshing inbox…"
        }
        dispatchInteractiveAction(item, errorMessage) { url, token ->
            AttentionInboxApi.resolveParkedWait(
                wsUrl = url,
                token = token,
                waitId = wait.waitId,
                request = request,
            )
        }
    }

    private fun dispatchInteractiveAction(
        item: AttentionItemUi,
        errorMessage: String,
        action: (url: String, token: String?) -> AttentionActionOutcome,
    ) {
        val hostGen = currentHostGen()
        val cur = state.value
        val url = cur.url
        val token = cur.token
        val hostId = cur.activeHostId
        if (url.isBlank() ||
            item.id in cur.attentionBusyIds ||
            !belongsToActiveInbox(cur, item, hostId)
        ) {
            return
        }
        val previous = cur.attentionInbox
        state.update { it.copy(attentionFeedback = null) }
        var optimistic: AttentionInboxSnapshot? = null
        val job = registerMutationJob(hostGen, expectedEpoch = null) {
            val outcome = try {
                withContext(Dispatchers.IO) { action(url, token) }
            } finally {
                if (isCurrentHost(hostGen, hostId, url)) clearBusy(item.id)
            }
            if (!isCurrentHost(hostGen, hostId, url)) return@registerMutationJob
            when (outcome) {
                AttentionActionOutcome.RESOLVED -> Unit
                AttentionActionOutcome.ALREADY_RESOLVED -> {
                    state.update { it.copy(attentionFeedback = "Already resolved on another device.") }
                    onActionError("Already resolved on another device.")
                }
                AttentionActionOutcome.FAILED -> {
                    optimistic?.let { restoreIfUnchanged(previous, it) }
                    state.update { it.copy(attentionFeedback = errorMessage) }
                    onActionError(errorMessage)
                }
            }
            refresh()
        } ?: return
        optimistic = optimisticallyRemove(hostGen, hostId, url, item.id)
        if (optimistic == null) {
            job.cancel()
            return
        }
        job.start()
    }

    fun markRead(sessionId: String, expectedEpoch: Long? = null) {
        if (expectedEpoch != null && expectedEpoch != connectionEpoch.get()) return
        val hostGen = currentHostGen()
        val sid = sessionId.trim()
        val cur = state.value
        val url = cur.url
        val token = cur.token
        val hostId = cur.activeHostId
        if (url.isBlank() || sid.isEmpty()) return

        val pending = listOf(sid)
        val job = registerMutationJob(hostGen, expectedEpoch, pendingReads = pending) {
            try {
                withContext(Dispatchers.IO) { AttentionInboxApi.markSessionRead(url, token, sid) }
            } finally {
                releasePendingReads(hostGen, pending)
            }
            if (isCurrentHost(hostGen, hostId, url)) refresh()
        } ?: return
        val unreadItemId = "unread:$sid"
        state.update { s ->
            if (!isCurrentHostState(s, hostGen, hostId, url)) return@update s
            val remaining = s.attentionInbox.items.filterNot { it.id == unreadItemId }
            s.copy(
                attentionInbox = AttentionInboxSnapshot(
                    counts = AttentionInboxApi.recomputeCounts(remaining),
                    items = remaining,
                    hostId = s.attentionInbox.hostId.ifEmpty { hostId },
                ),
            )
        }
        job.start()
    }

    fun markAllRead() {
        val hostGen = currentHostGen()
        val cur = state.value
        val url = cur.url
        val token = cur.token
        val hostId = cur.activeHostId
        if (url.isBlank()) return

        val unreadSids = cur.attentionInbox.items
            .filter { it.kind == AttentionKind.UNREAD_TURN }
            .map { it.sessionId }
        val job = registerMutationJob(hostGen, expectedEpoch = null, pendingReads = unreadSids) {
            try {
                withContext(Dispatchers.IO) { AttentionInboxApi.markAllRead(url, token) }
            } finally {
                releasePendingReads(hostGen, unreadSids)
            }
            if (isCurrentHost(hostGen, hostId, url)) refresh()
        } ?: return
        state.update { s ->
            if (!isCurrentHostState(s, hostGen, hostId, url)) return@update s
            val remaining = s.attentionInbox.items.filterNot { it.kind == AttentionKind.UNREAD_TURN }
            s.copy(
                attentionInbox = AttentionInboxSnapshot(
                    counts = AttentionInboxApi.recomputeCounts(remaining),
                    items = remaining,
                    hostId = s.attentionInbox.hostId.ifEmpty { hostId },
                ),
            )
        }
        job.start()
    }

    fun jumpToItem(item: AttentionItemUi) {
        val cur = state.value
        if (!belongsToActiveInbox(cur, item, cur.activeHostId)) return
        if (item.kind == AttentionKind.UNREAD_TURN) {
            markRead(item.sessionId)
        }
        onJumpToAgentSession(item.agentId, item.sessionId, item.cwd)
    }

    private fun belongsToActiveInbox(
        cur: RedstartUiState,
        item: AttentionItemUi,
        hostId: String,
    ): Boolean {
        val inboxHost = cur.attentionInbox.hostId
        if (inboxHost.isNotEmpty() && inboxHost != hostId) return false
        return cur.attentionInbox.items.any { it.id == item.id }
    }

    private fun applyPendingReadFilter(
        fetched: AttentionInboxSnapshot,
        hostGen: Long,
        hostId: String,
    ): AttentionInboxSnapshot {
        val pending = snapshotPendingReadIds(hostGen)
        val filteredItems = if (pending.isEmpty()) {
            fetched.items
        } else {
            fetched.items.filterNot {
                it.kind == AttentionKind.UNREAD_TURN && it.sessionId in pending
            }
        }
        return AttentionInboxSnapshot(
            counts = AttentionInboxApi.recomputeCounts(filteredItems),
            items = filteredItems,
            hostId = hostId,
        )
    }

    private fun optimisticallyRemove(
        hostGen: Long,
        hostId: String,
        url: String,
        itemId: String,
    ): AttentionInboxSnapshot? {
        var result: AttentionInboxSnapshot? = null
        state.update { s ->
            if (!isCurrentHostState(s, hostGen, hostId, url)) {
                result = null
                return@update s
            }
            val remaining = s.attentionInbox.items.filterNot { it.id == itemId }
            val next = AttentionInboxSnapshot(
                counts = AttentionInboxApi.recomputeCounts(remaining),
                items = remaining,
                hostId = s.attentionInbox.hostId,
            )
            result = next
            s.copy(
                attentionBusyIds = s.attentionBusyIds + itemId,
                attentionInbox = next,
            )
        }
        return result
    }

    private fun clearBusy(itemId: String) {
        state.update { it.copy(attentionBusyIds = it.attentionBusyIds - itemId) }
    }

    private fun restoreIfUnchanged(
        previous: AttentionInboxSnapshot,
        optimistic: AttentionInboxSnapshot,
    ) {
        state.update { cur ->
            if (cur.attentionInbox == optimistic) cur.copy(attentionInbox = previous) else cur
        }
    }

    private fun isCurrentHost(hostGen: Long, hostId: String, url: String): Boolean =
        isCurrentHostState(state.value, hostGen, hostId, url)

    private fun isCurrentHostState(
        cur: RedstartUiState,
        hostGen: Long,
        hostId: String,
        url: String,
    ): Boolean = hostGen == currentHostGen() &&
        cur.activeHostId == hostId &&
        ServerUrlResolver.isSameHostTarget(cur.url, url)
}
