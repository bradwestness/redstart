package cc.westness.redstart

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
    ): RedstartUiState {
        if (current.sessionId != snapshot.sessionId || current.isLoadingSession) return current
        val ephemerals = current.items.filter { it is TimelineItem.SystemDivider || it is TimelineItem.Subagent }
        val mergedItems = SessionHostApi.appendLiveDeltas(snapshot.items, ephemerals)
        val nextItems = if (shouldReplaceItems(current.items, mergedItems)) mergedItems else current.items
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

    private fun shouldReplaceItems(current: List<TimelineItem>, next: List<TimelineItem>): Boolean {
        if (next.isEmpty()) return false
        if (current.isEmpty()) return true
        if (next.size > current.size) return true
        if (next.size < current.size) return false
        return itemsSignature(next) != itemsSignature(current)
    }

    private fun itemsSignature(items: List<TimelineItem>): String = items.joinToString("|") { item ->
        when (item) {
            is TimelineItem.Chat -> "c:${item.sender}:${item.body.length}:${item.thought.length}"
            is TimelineItem.Tool -> "t:${item.toolCallId}:${item.status}:${item.detail?.length ?: 0}"
            is TimelineItem.Subagent -> "s:${item.subagentId}:${item.status}:${item.role}:${item.summary?.length ?: 0}"
            is TimelineItem.Permission -> "p:${item.requestId}:${item.title}"
            is TimelineItem.Elicitation -> "e:${item.requestIdJson}:${item.message.length}"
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
