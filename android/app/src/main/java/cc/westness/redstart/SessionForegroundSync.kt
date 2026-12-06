package cc.westness.redstart

import kotlinx.coroutines.Job

/**
 * Thread-safe single-flight coalescer for silent session snapshot refreshes across Main, IO, and
 * UniFFI callback threads. Cancelling resets the generation so prior-session fetches never block
 * or drop refreshes for a newly selected session.
 */
internal class SilentSnapshotGate {
    private val lock = Any()
    private var generation = 0L
    private var inFlight = false
    private var pending = false
    private var activeJob: Job? = null

    fun cancelAndReset() {
        val toCancel = synchronized(lock) {
            generation += 1
            inFlight = false
            pending = false
            val job = activeJob
            activeJob = null
            job
        }
        toCancel?.cancel()
    }

    fun trigger(launchJob: (onFinally: () -> Boolean) -> Job?) {
        val myGen = synchronized(lock) {
            if (inFlight) {
                pending = true
                return
            }
            inFlight = true
            pending = false
            generation
        }
        val onFinally: () -> Boolean = {
            synchronized(lock) {
                if (generation != myGen) {
                    false
                } else {
                    val rerun = pending
                    pending = false
                    inFlight = false
                    activeJob = null
                    rerun
                }
            }
        }
        val launched = try {
            launchJob(onFinally)
        } catch (err: Throwable) {
            onFinally()
            throw err
        }
        if (launched == null) {
            onFinally()
            return
        }
        val stale = synchronized(lock) {
            if (generation == myGen && inFlight) {
                activeJob = launched
                false
            } else {
                generation != myGen
            }
        }
        if (stale) launched.cancel()
    }
}

/**
 * Pure state reducers for seamless cross-device live session sync and silent foreground catch-up.
 */
object SessionForegroundSync {
    data class ActiveTurnsUpdate(
        val state: RedstartUiState,
        val shouldSilentCatchUp: Boolean,
    )

    fun applyActiveTurnsResult(
        current: RedstartUiState,
        turnMap: Map<String, ActiveTurnUi>,
        hasLocalPrompt: Boolean,
    ): ActiveTurnsUpdate {
        val match = current.sessionId?.let { turnMap[it] }
        val wasGenerating = current.isGenerating
        val next = when {
            match != null -> current.copy(
                activeTurns = turnMap,
                isGenerating = true,
                activityLabel = if (current.isLoadingSession) current.activityLabel else match.label.ifBlank { "Working…" },
            )
            !hasLocalPrompt && !current.isLoadingSession -> current.copy(
                activeTurns = turnMap,
                isGenerating = false,
                activityLabel = null,
            )
            else -> current.copy(activeTurns = turnMap)
        }
        val shouldCatchUp = current.sessionId != null &&
            !current.isLoadingSession &&
            !hasLocalPrompt &&
            ((match != null && !wasGenerating) || (match == null && wasGenerating))
        return ActiveTurnsUpdate(state = next, shouldSilentCatchUp = shouldCatchUp)
    }

    private data class SilentActivityState(
        val activeTurns: Map<String, ActiveTurnUi>,
        val isGenerating: Boolean,
        val activityLabel: String?,
    )

    private fun resolveSilentActivity(
        current: RedstartUiState,
        snapshot: SessionSnapshotUi,
        hasLocalPrompt: Boolean,
    ): SilentActivityState {
        val turn = snapshot.activeTurn
        return when {
            turn != null -> SilentActivityState(
                activeTurns = current.activeTurns + (snapshot.sessionId to turn),
                isGenerating = true,
                activityLabel = turn.label.ifBlank { "Working…" },
            )
            !hasLocalPrompt -> SilentActivityState(
                activeTurns = current.activeTurns - snapshot.sessionId,
                isGenerating = false,
                activityLabel = null,
            )
            else -> SilentActivityState(
                activeTurns = current.activeTurns,
                isGenerating = current.isGenerating,
                activityLabel = current.activityLabel,
            )
        }
    }

    fun applySilentSnapshot(
        current: RedstartUiState,
        snapshot: SessionSnapshotUi,
        hasLocalPrompt: Boolean,
        preFetchPendingKeys: Set<String>? = null,
    ): RedstartUiState {
        if (current.sessionId != snapshot.sessionId || current.isLoadingSession) return current
        val midFetchPending = if (preFetchPendingKeys != null) {
            current.items.filter { item ->
                val key = unresolvedInteractiveKey(item)
                key != null && key !in preFetchPendingKeys
            }
        } else {
            emptyList()
        }
        val ephemerals = current.items.filter {
            it is TimelineItem.SystemDivider || it is TimelineItem.Subagent
        } + midFetchPending
        val mergedItems = preserveLocallyResolvedInteractive(
            current = current.items,
            candidate = SessionHostApi.appendLiveDeltas(snapshot.items, ephemerals),
        )
        val nextItems = if (shouldReplaceItems(current.items, mergedItems)) {
            mergedItems
        } else {
            reconcileInteractiveOnLocalTimeline(current.items, snapshot.items, preFetchPendingKeys)
        }
        val nextUsage = snapshot.usage ?: current.sessionUsage
        val activity = resolveSilentActivity(current, snapshot, hasLocalPrompt)
        val bumpRev = current.items.isEmpty() && nextItems.isNotEmpty()
        return current.copy(
            items = nextItems,
            planSteps = snapshot.plan.ifEmpty { current.planSteps },
            configOptions = snapshot.configOptions.ifEmpty { current.configOptions },
            slashCommands = snapshot.availableCommands.ifEmpty { current.slashCommands },
            usedTokens = nextUsage?.usedTokens ?: current.usedTokens,
            maxTokens = nextUsage?.maxTokens ?: current.maxTokens,
            sessionCostAmount = nextUsage?.costAmount ?: current.sessionCostAmount,
            sessionCostCurrency = nextUsage?.costCurrency ?: current.sessionCostCurrency,
            sessionUsage = nextUsage,
            activeTurns = activity.activeTurns,
            isGenerating = activity.isGenerating,
            activityLabel = activity.activityLabel,
            sessionRenderRevision = current.sessionRenderRevision + if (bumpRev) 1 else 0,
        )
    }

    private val terminalToolStatuses = setOf("completed", "failed", "error", "cancelled", "canceled")

    private fun isTerminalToolStatus(status: String): Boolean = status.trim().lowercase() in terminalToolStatuses

    private fun itemRegressed(cur: TimelineItem, nxt: TimelineItem): Boolean = when {
        cur is TimelineItem.Chat && nxt is TimelineItem.Chat && cur.sender == nxt.sender ->
            nxt.body.length < cur.body.length || nxt.thought.length < cur.thought.length
        cur is TimelineItem.Tool && nxt is TimelineItem.Tool && cur.toolCallId == nxt.toolCallId ->
            (nxt.detail?.length ?: 0) < (cur.detail?.length ?: 0) ||
                (isTerminalToolStatus(cur.status) && !isTerminalToolStatus(nxt.status))
        else -> false
    }

    private fun isInteractiveItem(item: TimelineItem): Boolean =
        item is TimelineItem.Permission || item is TimelineItem.Elicitation

    private fun unresolvedInteractiveKey(item: TimelineItem): String? = when {
        item is TimelineItem.Permission && item.resolvedLabel == null -> "p:${item.requestId}"
        item is TimelineItem.Elicitation && item.resolvedLabel == null -> "e:${item.requestIdJson}"
        else -> null
    }

    fun unresolvedInteractiveKeys(items: List<TimelineItem>): Set<String> =
        items.mapNotNull(::unresolvedInteractiveKey).toSet()

    private fun hasDroppedUnresolvedInteractive(
        current: List<TimelineItem>,
        next: List<TimelineItem>,
    ): Boolean {
        val curPending = unresolvedInteractiveKeys(current)
        if (curPending.isEmpty()) return false
        val nxtPending = unresolvedInteractiveKeys(next)
        return curPending.any { it !in nxtPending }
    }

    private fun reconcileInteractiveOnLocalTimeline(
        current: List<TimelineItem>,
        snapshotItems: List<TimelineItem>,
        preFetchPendingKeys: Set<String>?,
    ): List<TimelineItem> {
        val prunedCurrent = if (preFetchPendingKeys != null) {
            val snapPending = unresolvedInteractiveKeys(snapshotItems)
            current.filterNot { item ->
                val key = unresolvedInteractiveKey(item)
                key != null && key in preFetchPendingKeys && key !in snapPending
            }
        } else {
            current
        }
        return attachNewPendingInteractive(prunedCurrent, snapshotItems)
    }

    private fun preserveLocallyResolvedInteractive(
        current: List<TimelineItem>,
        candidate: List<TimelineItem>,
    ): List<TimelineItem> {
        val resolvedPerms = HashMap<ULong, String>()
        val resolvedElicits = HashMap<String, String>()
        for (item in current) {
            when {
                item is TimelineItem.Permission && item.resolvedLabel != null ->
                    resolvedPerms[item.requestId] = item.resolvedLabel
                item is TimelineItem.Elicitation && item.resolvedLabel != null ->
                    resolvedElicits[item.requestIdJson] = item.resolvedLabel
            }
        }
        if (resolvedPerms.isEmpty() && resolvedElicits.isEmpty()) return candidate
        return candidate.map { item ->
            when {
                item is TimelineItem.Permission && item.resolvedLabel == null ->
                    resolvedPerms[item.requestId]?.let { item.copy(resolvedLabel = it) } ?: item
                item is TimelineItem.Elicitation && item.resolvedLabel == null ->
                    resolvedElicits[item.requestIdJson]?.let { item.copy(resolvedLabel = it) } ?: item
                else -> item
            }
        }
    }

    private fun attachNewPendingInteractive(
        current: List<TimelineItem>,
        snapshotItems: List<TimelineItem>,
    ): List<TimelineItem> {
        val existingPermIds = current.mapNotNull { (it as? TimelineItem.Permission)?.requestId }.toSet()
        val existingElicitIds = current.mapNotNull { (it as? TimelineItem.Elicitation)?.requestIdJson }.toSet()
        val newPending = snapshotItems.filter {
            (it is TimelineItem.Permission && it.resolvedLabel == null && it.requestId !in existingPermIds) ||
                (it is TimelineItem.Elicitation && it.resolvedLabel == null && it.requestIdJson !in existingElicitIds)
        }
        return if (newPending.isEmpty()) current else SessionHostApi.appendLiveDeltas(current, newPending)
    }

    private fun shouldReplaceItems(current: List<TimelineItem>, next: List<TimelineItem>): Boolean {
        val cur = current.filterNot(::isInteractiveItem)
        val nxt = next.filterNot(::isInteractiveItem)
        if (nxt.isEmpty()) return false
        if (cur.isEmpty()) return true
        if (nxt.size > cur.size) return true
        if (nxt.size < cur.size) return false
        if (cur.indices.any { idx -> itemRegressed(cur[idx], nxt[idx]) }) return false
        if (itemsSignature(nxt) != itemsSignature(cur)) return true
        return hasDroppedUnresolvedInteractive(current, next)
    }

    private fun itemsSignature(items: List<TimelineItem>): String = items.joinToString("|") { item ->
        when (item) {
            is TimelineItem.Chat -> "c:${item.sender}:${item.body.length}:${item.thought.length}"
            is TimelineItem.Tool -> "t:${item.toolCallId}:${item.status}:${item.detail?.length ?: 0}"
            is TimelineItem.Subagent -> "s:${item.subagentId}:${item.status}:${item.role}:${item.summary?.length ?: 0}"
            is TimelineItem.Permission -> "p:${item.requestId}:${item.title}:${item.resolvedLabel.orEmpty()}"
            is TimelineItem.Elicitation -> "e:${item.requestIdJson}:${item.message.length}:${item.resolvedLabel.orEmpty()}"
            is TimelineItem.SystemDivider -> "d:${item.label}"
        }
    }

    fun applyNotifyBanner(
        current: RedstartUiState,
        title: String,
        body: String,
        sessionId: String?,
        isActiveSession: Boolean,
        isAppInForeground: Boolean,
        systemNotificationsEnabled: Boolean = false,
    ): RedstartUiState {
        val awaiting = if (sessionId != null && !isActiveSession) {
            current.sessionsAwaitingAttention + sessionId
        } else {
            current.sessionsAwaitingAttention
        }
        val showBanner = isAppInForeground && (
            sessionId == null || (!isActiveSession && !systemNotificationsEnabled)
        )
        return if (showBanner) {
            current.copy(
                sessionsAwaitingAttention = awaiting,
                bannerMessage = if (body.isNotBlank()) "$title: $body" else title,
                bannerSessionId = sessionId ?: current.bannerSessionId,
                hapticEventSeq = current.hapticEventSeq + 1,
            )
        } else {
            current.copy(sessionsAwaitingAttention = awaiting)
        }
    }
}
