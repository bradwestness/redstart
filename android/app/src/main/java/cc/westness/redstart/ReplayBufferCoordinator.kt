package cc.westness.redstart

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import uniffi.redstart_core.PlanStep

/**
 * Thread-safe coordinator for session open/load replay buffering.
 * Holds a single lock across draining buffered WebSocket deltas and committing the
 * reconciled timeline into [MutableStateFlow], preventing live events from slipping
 * into a gap between disabling replay buffering and writing the snapshot.
 */
internal class ReplayBufferCoordinator {
    private data class BufferedInteractiveResolution(
        val kind: String,
        val requestId: ULong?,
        val requestIdJson: String,
        val elicitationId: String?,
    )

    private data class DrainedReplay(
        val items: List<TimelineItem>,
        val plan: List<PlanStep>,
        val resolvedInteractive: List<BufferedInteractiveResolution>,
        val completedElicitationIds: Set<String>,
        val hasTurnFinished: Boolean = false,
        val turnFinishedReason: String? = null,
    )

    private val lock = Any()
    private var buffering = false
    private var sessionId: String? = null
    private var items = mutableListOf<TimelineItem>()
    private var planSteps: List<PlanStep> = emptyList()
    private var resolvedInteractive = mutableListOf<BufferedInteractiveResolution>()
    private var completedElicitationIds = mutableSetOf<String>()
    private var hasBufferedTurnFinished = false
    private var bufferedTurnFinishedReason: String? = null

    val isBuffering: Boolean
        get() = synchronized(lock) { buffering }

    fun begin(targetSessionId: String? = null) {
        synchronized(lock) {
            resetBufferLocked(targetSessionId)
        }
    }

    fun beginIfCurrent(
        targetSessionId: String,
        state: MutableStateFlow<RedstartUiState>,
        isStillCurrent: () -> Boolean,
        stateTransform: (RedstartUiState) -> RedstartUiState,
    ): Boolean = synchronized(lock) {
        if (!isStillCurrent()) return false
        resetBufferLocked(targetSessionId)
        var applied = false
        state.update { cur ->
            if (!isStillCurrent()) {
                applied = false
                cur
            } else {
                applied = true
                stateTransform(cur)
            }
        }
        if (!applied) {
            if (sessionId == targetSessionId) drainLocked()
            return false
        }
        true
    }

    private fun resetBufferLocked(targetSessionId: String?) {
        buffering = true
        sessionId = targetSessionId
        items = mutableListOf()
        planSteps = emptyList()
        resolvedInteractive = mutableListOf()
        completedElicitationIds = mutableSetOf()
        hasBufferedTurnFinished = false
        bufferedTurnFinishedReason = null
    }

    fun discard(onlyIfSessionId: String? = null) {
        synchronized(lock) {
            if (onlyIfSessionId != null && sessionId != onlyIfSessionId) return
            drainLocked()
        }
    }

    fun clearBufferedPlanIfBuffering(isStillCurrent: () -> Boolean = { true }) {
        synchronized(lock) {
            if (isStillCurrent() && buffering) planSteps = emptyList()
        }
    }

    fun bufferPlanIfReplaying(
        steps: List<PlanStep>,
        isStillCurrent: () -> Boolean = { true },
    ): Boolean = synchronized(lock) {
        if (!isStillCurrent() || !buffering) return false
        planSteps = steps
        true
    }

    fun recordTurnFinishedIfBuffering(
        eventSessionId: String,
        stopReason: String?,
        isStillCurrent: () -> Boolean = { true },
    ): Boolean = synchronized(lock) {
        if (!isStillCurrent() || !buffering) return false
        if (sessionId == null || eventSessionId.isBlank() || sessionId == eventSessionId) {
            hasBufferedTurnFinished = true
            bufferedTurnFinishedReason = stopReason
        }
        true
    }

    fun mutateTimeline(
        state: MutableStateFlow<RedstartUiState>,
        eventSessionId: String = "",
        clearsBufferedTurnFinished: Boolean = false,
        isStillCurrent: () -> Boolean = { true },
        mutator: (MutableList<TimelineItem>) -> Unit,
        uiUpdater: (RedstartUiState, List<TimelineItem>) -> RedstartUiState = { cur, list ->
            cur.copy(items = list)
        },
    ): Boolean = synchronized(lock) {
        if (!isStillCurrent()) return false
        if (buffering) {
            if (sessionId == null || eventSessionId.isBlank() || sessionId == eventSessionId) {
                if (clearsBufferedTurnFinished) {
                    hasBufferedTurnFinished = false
                    bufferedTurnFinishedReason = null
                }
                mutator(items)
            }
            return false
        }
        var applied = false
        state.update { current ->
            if (!isStillCurrent() || (eventSessionId.isNotBlank() && current.sessionId != eventSessionId)) {
                applied = false
                return@update current
            }
            applied = true
            val list = current.items.toMutableList()
            mutator(list)
            uiUpdater(current, list)
        }
        applied
    }

    @Suppress("LongParameterList")
    fun recordInteractiveResolved(
        state: MutableStateFlow<RedstartUiState>,
        eventSessionId: String,
        kind: String,
        requestIdJson: String,
        requestId: ULong? = null,
        elicitationId: String? = null,
        isStillCurrent: () -> Boolean = { true },
    ): Boolean = synchronized(lock) {
        if (!isStillCurrent()) return false
        if (buffering) {
            if (sessionId == null || eventSessionId.isBlank() || sessionId == eventSessionId) {
                ElicitationReplyHelper.markInteractiveResolvedInList(items, kind, requestIdJson, requestId, elicitationId)
                resolvedInteractive.add(BufferedInteractiveResolution(kind, requestId, requestIdJson, elicitationId))
            }
            return true
        }
        var applied = false
        state.update { current ->
            if (!isStillCurrent() || (eventSessionId.isNotBlank() && current.sessionId != eventSessionId)) {
                applied = false
                return@update current
            }
            applied = true
            val list = current.items.toMutableList()
            if (ElicitationReplyHelper.markInteractiveResolvedInList(list, kind, requestIdJson, requestId, elicitationId)) {
                current.copy(items = list)
            } else {
                current
            }
        }
        applied
    }

    fun recordElicitationCompleted(
        state: MutableStateFlow<RedstartUiState>,
        eventSessionId: String,
        elicitationId: String,
        isStillCurrent: () -> Boolean = { true },
    ): Boolean = synchronized(lock) {
        if (!isStillCurrent()) return false
        if (buffering) {
            if (sessionId == null || eventSessionId.isBlank() || sessionId == eventSessionId) {
                ElicitationStateReducers.markElicitationCompletedInList(items, elicitationId)
                completedElicitationIds.add(elicitationId)
            }
            return true
        }
        var applied = false
        state.update { current ->
            if (!isStillCurrent() || (eventSessionId.isNotBlank() && current.sessionId != eventSessionId)) {
                applied = false
                return@update current
            }
            applied = true
            val list = current.items.toMutableList()
            ElicitationStateReducers.markElicitationCompletedInList(list, elicitationId)
            current.copy(items = list)
        }
        applied
    }

    fun commitSnapshot(
        state: MutableStateFlow<RedstartUiState>,
        targetSessionId: String,
        snapshot: SessionSnapshotUi,
        isStillCurrent: () -> Boolean,
    ): Boolean = commitSnapshotItems(state, targetSessionId, snapshot, isStillCurrent) != null

    fun commitSnapshotItems(
        state: MutableStateFlow<RedstartUiState>,
        targetSessionId: String,
        snapshot: SessionSnapshotUi,
        isStillCurrent: () -> Boolean,
    ): List<TimelineItem>? = synchronized(lock) {
        if (!isStillCurrent()) return null
        val drained = if (buffering && sessionId == targetSessionId) {
            drainLocked()
        } else {
            DrainedReplay(emptyList(), emptyList(), emptyList(), emptySet())
        }
        var committedItems: List<TimelineItem>? = null
        state.update { cur ->
            if (!isStillCurrent() || cur.sessionId != targetSessionId) {
                committedItems = null
                cur
            } else {
                val applied = SessionHostApi.applySnapshotToState(cur, snapshot, drained.items, drained.plan)
                val resolved = applyBufferedResolutions(applied, drained.resolvedInteractive, drained.completedElicitationIds)
                applyBufferedTurnFinish(resolved, targetSessionId, drained).also { committedItems = it.items }
            }
        }
        committedItems
    }

    fun commitReconciled(
        state: MutableStateFlow<RedstartUiState>,
        targetSessionId: String,
        useReplay: Boolean,
        persistedHistory: SessionHistoryUi?,
        isStillCurrent: () -> Boolean,
    ): List<TimelineItem>? = synchronized(lock) {
        if (!isStillCurrent()) return null
        val drained = if (useReplay && buffering && sessionId == targetSessionId) {
            drainLocked()
        } else {
            val fallback = if (sessionId == targetSessionId) drainLocked() else null
            DrainedReplay(
                items = emptyList(),
                plan = emptyList(),
                resolvedInteractive = fallback?.resolvedInteractive.orEmpty(),
                completedElicitationIds = fallback?.completedElicitationIds.orEmpty(),
                hasTurnFinished = fallback?.hasTurnFinished ?: false,
                turnFinishedReason = fallback?.turnFinishedReason,
            )
        }
        val reconciled = applyBufferedResolutionsToList(
            SessionHistoryReconciler.reconcile(drained.items, persistedHistory),
            drained.resolvedInteractive,
            drained.completedElicitationIds,
        )
        val finalPlan = SessionHistoryReconciler.reconcilePlanSteps(
            drained.plan,
            persistedHistory?.planJson,
            persistedHistory?.activeTurn != null && !drained.hasTurnFinished,
        )
        var committed = false
        state.update { cur ->
            if (!isStillCurrent() || cur.sessionId != targetSessionId) {
                committed = false
                cur
            } else {
                committed = true
                val base = cur.copy(
                    items = reconciled,
                    isLoadingSession = false,
                    planSteps = finalPlan,
                    isGenerating = persistedHistory?.activeTurn != null,
                    activityLabel = persistedHistory?.activeTurn?.label,
                    sessionRenderRevision = cur.sessionRenderRevision + 1,
                )
                applyBufferedTurnFinish(base, targetSessionId, drained)
            }
        }
        if (committed) reconciled else null
    }

    fun rollbackSelection(
        state: MutableStateFlow<RedstartUiState>,
        targetSessionId: String,
        previousState: RedstartUiState,
        errorMessage: String,
        isStillCurrent: () -> Boolean,
    ) {
        synchronized(lock) {
            if (!isStillCurrent()) return
            if (sessionId == targetSessionId) drainLocked()
            state.update { cur ->
                if (!isStillCurrent()) cur
                else SessionHistoryReconciler.rollbackSessionSelection(cur, previousState, errorMessage)
            }
        }
    }

    private fun applyBufferedResolutions(
        state: RedstartUiState,
        resolved: List<BufferedInteractiveResolution>,
        completedElicitations: Set<String>,
    ): RedstartUiState {
        if (resolved.isEmpty() && completedElicitations.isEmpty()) return state
        return state.copy(items = applyBufferedResolutionsToList(state.items, resolved, completedElicitations))
    }

    private fun applyBufferedResolutionsToList(
        source: List<TimelineItem>,
        resolved: List<BufferedInteractiveResolution>,
        completedElicitations: Set<String>,
    ): List<TimelineItem> {
        if (resolved.isEmpty() && completedElicitations.isEmpty()) return source
        val list = source.toMutableList()
        for (res in resolved) {
            ElicitationReplyHelper.markInteractiveResolvedInList(list, res.kind, res.requestIdJson, res.requestId, res.elicitationId)
        }
        for (elicitationId in completedElicitations) {
            ElicitationStateReducers.markElicitationCompletedInList(list, elicitationId)
        }
        return list
    }

    private fun applyBufferedTurnFinish(
        state: RedstartUiState,
        targetSessionId: String,
        drained: DrainedReplay,
    ): RedstartUiState {
        if (!drained.hasTurnFinished) return state
        return SessionHistoryReconciler.applyTurnFinished(state, drained.turnFinishedReason)
            .copy(activeTurns = state.activeTurns - targetSessionId)
    }

    private fun drainLocked(): DrainedReplay {
        buffering = false
        sessionId = null
        val out = items.toList()
        val plan = planSteps
        val resolved = resolvedInteractive.toList()
        val completed = completedElicitationIds.toSet()
        val turnFinished = hasBufferedTurnFinished
        val turnFinishedReason = bufferedTurnFinishedReason
        items = mutableListOf()
        planSteps = emptyList()
        resolvedInteractive = mutableListOf()
        completedElicitationIds = mutableSetOf()
        hasBufferedTurnFinished = false
        bufferedTurnFinishedReason = null
        return DrainedReplay(out, plan, resolved, completed, turnFinished, turnFinishedReason)
    }
}
