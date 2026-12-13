package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

internal data class RemoteSessionMetaDispatch(
    val wsUrl: String,
    val token: String?,
    val hostId: String,
    val sessionId: String,
    val pinned: Boolean? = null,
    val archived: Boolean? = null,
)

internal class RemoteSessionMetaCoordinator(
    private val sendUpdate: suspend (
        wsUrl: String,
        token: String?,
        hostId: String,
        sessionId: String,
        pinned: Boolean?,
        archived: Boolean?,
    ) -> Result<Pair<Boolean?, Boolean?>> = UnifiedMenuApi::updateRemoteSessionMeta,
) {
    private class KeyState(
        var confirmedPinned: Boolean? = null,
        var confirmedArchived: Boolean? = null,
    ) {
        var tail: Job? = null
        var latestSeq: Long = 0L
        var pinnedSeq: Long = 0L
        var archivedSeq: Long = 0L
        var pendingPinned: Boolean? = null
        var pendingArchived: Boolean? = null
    }

    private data class OutcomePatch(
        val pinned: Boolean?,
        val archived: Boolean?,
        val isLatest: Boolean,
        val active: Boolean,
    )

    private data class QueuedMutation(
        val epoch: Long,
        val key: String,
        val entry: KeyState,
        val seq: Long,
        val hostId: String,
        val sessionId: String,
        val request: RemoteSessionMetaDispatch,
        val onInvalidatePendingRefresh: () -> Unit,
        val onPatchSnapshot: (String, String, Boolean?, Boolean?) -> Unit,
        val onRefresh: () -> Unit,
        val onFailure: (Throwable) -> Unit,
    )

    private val lock = Any()
    private val states = HashMap<String, KeyState>()
    private var epoch: Long = 0L

    fun reset() {
        synchronized(lock) {
            epoch += 1L
            states.clear()
        }
    }

    fun applyPendingOverrides(snapshot: FleetSessionsSnapshotUi): FleetSessionsSnapshotUi {
        val pending: Map<String, Pair<Boolean?, Boolean?>> = synchronized(lock) {
            if (states.isEmpty()) return snapshot
            states.mapValues { (_, entry) -> entry.pendingPinned to entry.pendingArchived }
        }
        var changed = false
        val updated = snapshot.sessions.map { item ->
            if (item.isSelf) {
                item
            } else {
                val override = pending["${item.hostId.trim()}\u0000${item.sessionId.trim()}"]
                if (override == null) {
                    item
                } else {
                    val nextPin = override.first ?: item.pinned
                    val nextArch = override.second ?: item.archived
                    if (nextPin == item.pinned && nextArch == item.archived) {
                        item
                    } else {
                        changed = true
                        item.copy(pinned = nextPin, archived = nextArch)
                    }
                }
            }
        }
        return if (changed) snapshot.copy(sessions = updated) else snapshot
    }

    fun dispatch(
        scope: CoroutineScope,
        request: RemoteSessionMetaDispatch,
        readCurrent: () -> Pair<Boolean, Boolean>?,
        onPatchSnapshot: (hostId: String, sessionId: String, pinned: Boolean?, archived: Boolean?) -> Unit,
        onRefresh: () -> Unit,
        onFailure: (Throwable) -> Unit,
        onInvalidatePendingRefresh: () -> Unit = {},
    ): Job? {
        val cleanHost = request.hostId.trim()
        val cleanSid = request.sessionId.trim()
        if (cleanHost.isEmpty() || cleanSid.isEmpty() || (request.pinned == null && request.archived == null)) {
            return null
        }
        val key = "$cleanHost\u0000$cleanSid"
        val currentSnapshot = readCurrent()
        val job = synchronized(lock) {
            val entry = states.getOrPut(key) {
                KeyState(
                    confirmedPinned = currentSnapshot?.first,
                    confirmedArchived = currentSnapshot?.second,
                )
            }
            val seq = entry.latestSeq + 1L
            entry.latestSeq = seq
            if (request.pinned != null) {
                entry.pinnedSeq = seq
                entry.pendingPinned = request.pinned
            }
            if (request.archived != null) {
                entry.archivedSeq = seq
                entry.pendingArchived = request.archived
            }
            val prevJob = entry.tail
            val mutation = QueuedMutation(
                epoch = epoch,
                key = key,
                entry = entry,
                seq = seq,
                hostId = cleanHost,
                sessionId = cleanSid,
                request = request,
                onInvalidatePendingRefresh = onInvalidatePendingRefresh,
                onPatchSnapshot = onPatchSnapshot,
                onRefresh = onRefresh,
                onFailure = onFailure,
            )
            scope.launch(start = CoroutineStart.LAZY) {
                executeSerialized(prevJob, mutation)
            }.also { entry.tail = it }
        }

        // Invalidate any pre-mutation fleet GET and apply the optimistic patch immediately.
        onInvalidatePendingRefresh()
        onPatchSnapshot(cleanHost, cleanSid, request.pinned, request.archived)
        job.start()
        return job
    }

    private suspend fun executeSerialized(prevJob: Job?, mutation: QueuedMutation) {
        var shouldRefresh = false
        try {
            prevJob?.join()
            if (isStaleEpoch(mutation.epoch)) return
            val res = try {
                sendUpdate(
                    mutation.request.wsUrl,
                    mutation.request.token,
                    mutation.hostId,
                    mutation.sessionId,
                    mutation.request.pinned,
                    mutation.request.archived,
                )
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Result.failure(e)
            }
            if (isStaleEpoch(mutation.epoch)) return
            shouldRefresh = res.fold(
                onSuccess = { (resPin, resArch) -> applySuccess(mutation, resPin, resArch) },
                onFailure = { err -> applyFailure(mutation, err) },
            )
        } finally {
            val allIdle = cleanupIfIdle(mutation)
            if (shouldRefresh && allIdle) mutation.onRefresh()
        }
    }

    private fun resolveSuccessField(
        seq: Long,
        fieldSeq: Long,
        requested: Boolean?,
        isLast: Boolean,
        response: Boolean?,
    ): Boolean? = if (seq >= fieldSeq && (requested != null || isLast)) response else null

    private fun applySuccess(mutation: QueuedMutation, resPin: Boolean?, resArch: Boolean?): Boolean {
        val outcome = synchronized(lock) {
            if (mutation.epoch != epoch) return@synchronized OutcomePatch(null, null, isLatest = false, active = false)
            val e = mutation.entry
            (resPin ?: mutation.request.pinned)?.let { e.confirmedPinned = it }
            (resArch ?: mutation.request.archived)?.let { e.confirmedArchived = it }
            val isLast = mutation.seq == e.latestSeq
            val pinVal = resolveSuccessField(mutation.seq, e.pinnedSeq, mutation.request.pinned, isLast, resPin)
            val archVal = resolveSuccessField(mutation.seq, e.archivedSeq, mutation.request.archived, isLast, resArch)
            if (pinVal != null) e.pendingPinned = pinVal
            if (archVal != null) e.pendingArchived = archVal
            OutcomePatch(pinVal, archVal, isLatest = isLast, active = true)
        }
        if (!outcome.active) return false
        if (outcome.isLatest) mutation.onInvalidatePendingRefresh()
        if (outcome.pinned != null || outcome.archived != null) {
            mutation.onPatchSnapshot(mutation.hostId, mutation.sessionId, outcome.pinned, outcome.archived)
        }
        return outcome.isLatest
    }

    private fun applyFailure(mutation: QueuedMutation, err: Throwable): Boolean {
        val outcome = synchronized(lock) {
            if (mutation.epoch != epoch) return@synchronized OutcomePatch(null, null, isLatest = false, active = false)
            val e = mutation.entry
            val rPin = if (mutation.request.pinned != null && e.pinnedSeq == mutation.seq) {
                e.pendingPinned = null
                e.confirmedPinned
            } else {
                null
            }
            val rArch = if (mutation.request.archived != null && e.archivedSeq == mutation.seq) {
                e.pendingArchived = null
                e.confirmedArchived
            } else {
                null
            }
            OutcomePatch(rPin, rArch, isLatest = mutation.seq == e.latestSeq, active = true)
        }
        if (!outcome.active) return false
        if (outcome.isLatest) mutation.onInvalidatePendingRefresh()
        if (outcome.pinned != null || outcome.archived != null) {
            mutation.onPatchSnapshot(mutation.hostId, mutation.sessionId, outcome.pinned, outcome.archived)
        }
        mutation.onFailure(err)
        return outcome.isLatest
    }

    private fun isStaleEpoch(myEpoch: Long): Boolean = synchronized(lock) { myEpoch != epoch }

    private fun cleanupIfIdle(mutation: QueuedMutation): Boolean = synchronized(lock) {
        if (mutation.epoch != epoch) return@synchronized false
        if (states[mutation.key] === mutation.entry && mutation.entry.latestSeq == mutation.seq) {
            mutation.entry.tail = null
            states.remove(mutation.key)
        }
        states.isEmpty()
    }
}
