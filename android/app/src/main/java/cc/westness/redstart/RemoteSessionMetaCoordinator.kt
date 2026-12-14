package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import uniffi.redstart_core.CoreRemoteMetaActor
import uniffi.redstart_core.CoreRemoteMetaOutcome
import uniffi.redstart_core.CoreRemoteMetaQueuedOp
import uniffi.redstart_core.CoreRemoteMetaRequest

internal data class RemoteSessionMetaDispatch(
    val wsUrl: String,
    val token: String?,
    val hostId: String,
    val sessionId: String,
    val pinned: Boolean? = null,
    val archived: Boolean? = null,
)

/**
 * Thin UniFFI facade over [CoreRemoteMetaActor]'s single-writer per-key FIFO remote session
 * metadata state machine (optimistic overlay, rollback on failure, and epoch fencing).
 */
internal class RemoteSessionMetaCoordinator(
    private val core: CoreRemoteMetaActor = CoreRemoteMetaActor(),
    private val sendUpdate: suspend (
        wsUrl: String,
        token: String?,
        hostId: String,
        sessionId: String,
        pinned: Boolean?,
        archived: Boolean?,
    ) -> Result<Pair<Boolean?, Boolean?>> = UnifiedMenuApi::updateRemoteSessionMeta,
) {
    private data class OpCallbacks(
        val done: CompletableDeferred<Unit>,
        val onInvalidatePendingRefresh: () -> Unit,
        val onPatchSnapshot: (String, String, Boolean?, Boolean?) -> Unit,
        val onRefresh: () -> Unit,
        val onFailure: (Throwable) -> Unit,
    )

    private val stateLock = Any()
    private val callbacksByOp = HashMap<String, OpCallbacks>()
    private val activeDrainJobs = HashSet<Job>()

    private fun opKey(epoch: Long, hostId: String, sessionId: String, seq: Long): String =
        "$epoch\u0000$hostId\u0000$sessionId\u0000$seq"

    fun reset() {
        val (drainedCallbacks, jobsToCancel) = synchronized(stateLock) {
            core.reset()
            val cbs = callbacksByOp.values.toList()
            callbacksByOp.clear()
            val jobs = activeDrainJobs.toList()
            activeDrainJobs.clear()
            cbs to jobs
        }
        jobsToCancel.forEach { it.cancel() }
        drainedCallbacks.forEach { it.done.complete(Unit) }
    }

    fun applyPendingOverrides(snapshot: FleetSessionsSnapshotUi): FleetSessionsSnapshotUi {
        val overrides = core.pendingOverrides()
        if (overrides.isEmpty()) return snapshot
        val pending = HashMap<String, Pair<Boolean?, Boolean?>>(overrides.size)
        for (o in overrides) {
            pending["${o.hostId}\u0000${o.sessionId}"] = o.pendingPinned to o.pendingArchived
        }
        var changed = false
        val updated = snapshot.sessions.map { item ->
            if (item.isSelf) {
                item
            } else {
                val ov = pending["${item.hostId.trim()}\u0000${item.sessionId.trim()}"]
                if (ov == null) {
                    item
                } else {
                    val nextPin = ov.first ?: item.pinned
                    val nextArch = ov.second ?: item.archived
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
        val currentSnapshot = readCurrent()
        val done = CompletableDeferred<Unit>()
        val cb = OpCallbacks(
            done = done,
            onInvalidatePendingRefresh = onInvalidatePendingRefresh,
            onPatchSnapshot = onPatchSnapshot,
            onRefresh = onRefresh,
            onFailure = onFailure,
        )
        val (res, drainJob) = synchronized(stateLock) {
            val enqueued = core.enqueueManual(
                CoreRemoteMetaRequest(
                    wsUrl = request.wsUrl,
                    token = request.token,
                    hostId = request.hostId,
                    sessionId = request.sessionId,
                    pinned = request.pinned,
                    archived = request.archived,
                    currentPinned = currentSnapshot?.first,
                    currentArchived = currentSnapshot?.second,
                ),
            )
            if (!enqueued.accepted) return null
            callbacksByOp[opKey(enqueued.epoch, enqueued.hostId, enqueued.sessionId, enqueued.seq)] = cb
            val job = if (enqueued.shouldStartNow) {
                val initial = CoreRemoteMetaQueuedOp(
                    epoch = enqueued.epoch,
                    seq = enqueued.seq,
                    wsUrl = request.wsUrl,
                    token = request.token,
                    hostId = enqueued.hostId,
                    sessionId = enqueued.sessionId,
                    pinned = request.pinned,
                    archived = request.archived,
                )
                scope.launch(start = CoroutineStart.LAZY) { drainKeyQueue(initial) }.also { launched ->
                    if (launched.isCancelled) {
                        core.cancelKey(initial.epoch, initial.hostId, initial.sessionId)
                        callbacksByOp.remove(opKey(initial.epoch, initial.hostId, initial.sessionId, initial.seq))
                        done.complete(Unit)
                        return null
                    }
                    activeDrainJobs.add(launched)
                    launched.invokeOnCompletion { cause ->
                        onDrainCompleted(launched, initial.epoch, initial.hostId, initial.sessionId, cause)
                    }
                }
            } else {
                null
            }
            enqueued to job
        }

        onInvalidatePendingRefresh()
        onPatchSnapshot(res.hostId, res.sessionId, res.optimisticPinned, res.optimisticArchived)
        if (drainJob != null) {
            if (drainJob.isCancelled) {
                abortKeyAndComplete(res.epoch, res.hostId, res.sessionId)
            } else {
                drainJob.start()
            }
        }
        return done
    }

    private fun onDrainCompleted(
        job: Job,
        epoch: Long,
        hostId: String,
        sessionId: String,
        cause: Throwable?,
    ) {
        synchronized(stateLock) { activeDrainJobs.remove(job) }
        if (cause != null) {
            abortKeyAndComplete(epoch, hostId, sessionId)
        }
    }

    private fun abortKeyAndComplete(epoch: Long, hostId: String, sessionId: String) {
        val toComplete = synchronized(stateLock) {
            val seqs = core.cancelKey(epoch, hostId, sessionId)
            seqs.mapNotNull { seq -> callbacksByOp.remove(opKey(epoch, hostId, sessionId, seq)) }
        }
        toComplete.forEach { it.done.complete(Unit) }
    }

    private suspend fun drainKeyQueue(first: CoreRemoteMetaQueuedOp) {
        var current: CoreRemoteMetaQueuedOp? = first
        while (current != null) {
            val op = current
            val result = try {
                sendUpdate(op.wsUrl, op.token, op.hostId, op.sessionId, op.pinned, op.archived)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Result.failure(e)
            }
            val (outcome, cb) = settleOperationLocked(op, result)
            if (outcome.active && cb != null) {
                if (outcome.isLatest) cb.onInvalidatePendingRefresh()
                if (outcome.patchPinned != null || outcome.patchArchived != null) {
                    cb.onPatchSnapshot(outcome.hostId, outcome.sessionId, outcome.patchPinned, outcome.patchArchived)
                }
                result.exceptionOrNull()?.let { cb.onFailure(it) }
                if (outcome.isLatest && outcome.allIdle) cb.onRefresh()
            }
            cb?.done?.complete(Unit)
            current = if (outcome.active) outcome.nextRequest else null
        }
    }

    private fun settleOperationLocked(
        op: CoreRemoteMetaQueuedOp,
        result: Result<Pair<Boolean?, Boolean?>>,
    ): Pair<CoreRemoteMetaOutcome, OpCallbacks?> = synchronized(stateLock) {
        val outcome = result.fold(
            onSuccess = { (resPin, resArch) ->
                core.completeSuccess(
                    epoch = op.epoch,
                    hostId = op.hostId,
                    sessionId = op.sessionId,
                    seq = op.seq,
                    requestedPinned = op.pinned,
                    requestedArchived = op.archived,
                    responsePinned = resPin,
                    responseArchived = resArch,
                )
            },
            onFailure = {
                core.completeFailure(
                    epoch = op.epoch,
                    hostId = op.hostId,
                    sessionId = op.sessionId,
                    seq = op.seq,
                    requestedPinned = op.pinned,
                    requestedArchived = op.archived,
                )
            },
        )
        val cb = callbacksByOp.remove(opKey(op.epoch, op.hostId, op.sessionId, op.seq))
        outcome to cb
    }
}
