package cc.westness.redstart

import org.json.JSONObject
import uniffi.redstart_core.PlanStep
import uniffi.redstart_core.coreBuildTurnStats
import uniffi.redstart_core.coreFinalizePlanSteps
import uniffi.redstart_core.coreIsTerminalPlanStatus
import uniffi.redstart_core.coreIsTerminalToolStatus
import uniffi.redstart_core.coreIsTransientBusyError
import uniffi.redstart_core.coreParsePlanJson
import uniffi.redstart_core.coreParseSessionHistory
import uniffi.redstart_core.coreReconcilePlanSteps

/**
 * Pure Kotlin reconciler merging ACP `session/load` replayed timeline items with Redstart's
 * server-persisted SQLite transcript (`GET /api/sessions/{id}/history`).
 *
 * Mirrors the Web UI's `reconcileSessionHistory` logic so both clients behave identically across
 * restarts, mid-turn cancellations, and agents with partial or unsupported `session/load` replay.
 */
object SessionHistoryReconciler {
    private fun isTerminalToolStatus(status: String?): Boolean =
        status != null && coreIsTerminalToolStatus(status)

    fun parsePlanJson(planJson: String?): List<PlanStep> =
        if (planJson.isNullOrBlank()) emptyList() else coreParsePlanJson(planJson)

    private fun toTimelineItem(ev: PersistedEventUi): TimelineItem? = when (ev.kind) {
        "user" -> UserAttachments.userChatFromPersisted("db-${ev.itemKey}", ev.body, ev.rawJson)
        "agent" -> TimelineItem.Chat(
            id = "db-${ev.itemKey}",
            sender = "Agent",
            body = ev.body,
            thought = ev.thought,
        )
        "tool" -> {
            val title = ev.title?.takeIf { it.isNotBlank() } ?: "Tool call"
            if (isChecklistToolTitle(title) && parsePlanJson(ev.rawJson).isNotEmpty()) {
                null
            } else {
                val tcid = ev.toolCallId?.takeIf { it.isNotBlank() } ?: ev.itemKey
                TimelineItem.Tool(
                    id = "t-$tcid",
                    toolCallId = tcid,
                    title = title,
                    kind = ev.toolKind,
                    status = ev.status?.takeIf { it.isNotBlank() } ?: "completed",
                    detail = ev.body.takeIf { it.isNotBlank() },
                )
            }
        }
        else -> null
    }

    private fun itemMatchKey(item: TimelineItem): String = when (item) {
        is TimelineItem.Tool -> if (item.toolCallId.isNotBlank()) "call:${item.toolCallId}" else ""
        is TimelineItem.Subagent -> if (item.subagentId.isNotBlank()) "call:${item.subagentId}" else ""
        is TimelineItem.Elicitation -> "elicitation:${item.requestIdJson}"
        is TimelineItem.Permission -> "perm:${item.rawRequestIdJson}"
        is TimelineItem.SystemDivider -> "divider:${item.label}"
        is TimelineItem.SharedMedia -> "media:${item.cwd}:${item.path}"
        is TimelineItem.Chat -> if (item.sender == "You") {
            ""
        } else {
            "agent:${item.body.trim().take(160).ifEmpty { item.thought.trim().take(80) }}"
        }
    }

    private fun itemsMatchForAnchor(baseItem: TimelineItem, extraItem: TimelineItem): Boolean {
        if (baseItem is TimelineItem.Chat && extraItem is TimelineItem.Chat && baseItem.sender == "You") {
            return UserAttachmentsReconcile.userItemsMatch(baseItem, extraItem)
        }
        val bk = itemMatchKey(baseItem)
        val ek = itemMatchKey(extraItem)
        return (bk.isNotEmpty() && bk == ek) || sameOrExtendedChat(baseItem, extraItem)
    }

    private fun sameOrExtendedChat(baseItem: TimelineItem, extraItem: TimelineItem): Boolean {
        if (baseItem !is TimelineItem.Chat || extraItem !is TimelineItem.Chat) return false
        if (baseItem.sender != extraItem.sender || baseItem.sender == "You") return false
        if (baseItem.id == extraItem.id) return true
        val bb = baseItem.body.trim()
        val eb = extraItem.body.trim()
        val bt = baseItem.thought.trim()
        val et = extraItem.thought.trim()
        return (bb.isNotEmpty() && eb.isNotEmpty() && (eb.startsWith(bb) || bb.startsWith(eb))) ||
            (bb.isEmpty() && bt.isNotEmpty() && et.isNotEmpty() && (et.startsWith(bt) || bt.startsWith(et)))
    }

    private fun mergeChatInPlace(base: TimelineItem.Chat, incoming: TimelineItem.Chat): TimelineItem.Chat {
        val mergedAtts = UserAttachments.mergeAttachments(base.attachments, incoming.attachments)
        return base.copy(
            body = if (incoming.body.length > base.body.length) incoming.body else base.body,
            thought = if (incoming.thought.length > base.thought.length) incoming.thought else base.thought,
            stats = base.stats ?: incoming.stats,
            thoughtDurationMs = base.thoughtDurationMs ?: incoming.thoughtDurationMs,
            imageCount = mergedAtts.count { it.kind == "image" }.coerceAtLeast(maxOf(base.imageCount, incoming.imageCount)),
            attachments = mergedAtts,
        )
    }

    private fun callIdOf(item: TimelineItem): String? = when (item) {
        is TimelineItem.Tool -> item.toolCallId.takeIf { it.isNotBlank() }
        is TimelineItem.Subagent -> item.subagentId.takeIf { it.isNotBlank() }
        else -> null
    }

    private fun mergeToolInPlace(
        cur: TimelineItem.Tool,
        extraTools: Map<String, TimelineItem.Tool>,
        extraSubagents: Map<String, TimelineItem.Subagent>,
    ): TimelineItem {
        extraSubagents[cur.toolCallId]?.let { return it }
        val p = extraTools[cur.toolCallId] ?: return cur
        val nextStatus = if (!isTerminalToolStatus(cur.status) && isTerminalToolStatus(p.status)) p.status else cur.status
        val nextDetail = if (cur.detail.isNullOrBlank() || (p.detail != null && p.detail.length > cur.detail.length)) {
            p.detail ?: cur.detail
        } else {
            cur.detail
        }
        return if (nextStatus != cur.status || nextDetail != cur.detail) {
            cur.copy(status = nextStatus, detail = nextDetail)
        } else {
            cur
        }
    }

    private fun enrichExistingItemsInPlace(
        out: MutableList<TimelineItem>,
        extra: List<TimelineItem>,
        existingCallIds: MutableSet<String>,
    ) {
        val extraTools = extra.filterIsInstance<TimelineItem.Tool>().associateBy { it.toolCallId }
        val extraSubagents = extra.filterIsInstance<TimelineItem.Subagent>().associateBy { it.subagentId }
        val extraChatsById = extra.filterIsInstance<TimelineItem.Chat>().associateBy { it.id }
        for (i in out.indices) {
            val cur = out[i]
            callIdOf(cur)?.let { existingCallIds.add(it) }
            when (cur) {
                is TimelineItem.Tool -> out[i] = mergeToolInPlace(cur, extraTools, extraSubagents)
                is TimelineItem.Chat -> {
                    val sameId = extraChatsById[cur.id]
                    if (sameId != null && sameId.sender == cur.sender) {
                        out[i] = mergeChatInPlace(cur, sameId)
                    }
                }
                else -> Unit
            }
        }
    }

    private fun mergeTailItems(
        base: List<TimelineItem>,
        extra: List<TimelineItem>,
    ): MutableList<TimelineItem> {
        if (extra.isEmpty()) return base.toMutableList()
        if (base.isEmpty()) return extra.toMutableList()
        val out = base.toMutableList()
        val existingCallIds = HashSet<String>()
        enrichExistingItemsInPlace(out, extra, existingCallIds)
        UserAttachmentsReconcile.enrichReplayedUserAttachments(out, extra)
        val tailStart = (out.size - 6).coerceAtLeast(0)
        var anchorBaseIdx = -1
        var anchorExtraIdx = -1
        for (b in out.lastIndex downTo tailStart) {
            for (e in extra.lastIndex downTo 0) {
                if (itemsMatchForAnchor(out[b], extra[e])) {
                    anchorBaseIdx = b
                    anchorExtraIdx = e
                    break
                }
            }
            if (anchorExtraIdx >= 0) break
        }
        if (anchorBaseIdx >= 0 && out[anchorBaseIdx] is TimelineItem.Chat && extra[anchorExtraIdx] is TimelineItem.Chat) {
            out[anchorBaseIdx] = mergeChatInPlace(out[anchorBaseIdx] as TimelineItem.Chat, extra[anchorExtraIdx] as TimelineItem.Chat)
        }
        val toAppend = when {
            anchorExtraIdx >= 0 && anchorExtraIdx < extra.lastIndex -> extra.subList(anchorExtraIdx + 1, extra.size)
            anchorExtraIdx == -1 && extra.size > out.size -> extra.drop(out.size)
            else -> emptyList()
        }
        val existingIds = out.mapTo(HashSet()) { it.id }
        for (p in toAppend) {
            val callId = callIdOf(p)
            if (callId != null && callId in existingCallIds) continue
            if (p.id in existingIds) continue
            out.add(p)
            existingIds.add(p.id)
            if (callId != null) existingCallIds.add(callId)
        }
        return out
    }

    private fun ensureUniqueIds(items: MutableList<TimelineItem>): List<TimelineItem> {
        val seen = HashSet<String>(items.size)
        return items.mapIndexed { idx, item ->
            if (seen.add(item.id)) {
                item
            } else {
                val uniqueId = "${item.id}#dup$idx"
                seen.add(uniqueId)
                when (item) {
                    is TimelineItem.Chat -> item.copy(id = uniqueId)
                    is TimelineItem.Tool -> item.copy(id = uniqueId)
                    is TimelineItem.Permission -> item.copy(id = uniqueId)
                    is TimelineItem.Elicitation -> item.copy(id = uniqueId)
                    is TimelineItem.SystemDivider -> item.copy(id = uniqueId)
                    is TimelineItem.Subagent -> item.copy(id = uniqueId)
                    is TimelineItem.SharedMedia -> item.copy(id = uniqueId)
                }
            }
        }
    }

    fun isTerminalPlanStatus(status: String?): Boolean =
        status != null && coreIsTerminalPlanStatus(status)

    fun finalizePlanSteps(steps: List<PlanStep>, stopReason: String?): List<PlanStep> =
        coreFinalizePlanSteps(steps, stopReason)

    fun reconcilePlanSteps(
        replayedPlan: List<PlanStep>,
        persistedPlanJson: String?,
        hasActiveTurn: Boolean,
    ): List<PlanStep> = coreReconcilePlanSteps(replayedPlan, persistedPlanJson, hasActiveTurn)

    fun clearSessionAttention(current: RedstartUiState, sessionId: String): RedstartUiState {
        val base = if (current.bannerSessionId == sessionId) current.clearBanner() else current
        return base.copy(sessionsAwaitingAttention = current.sessionsAwaitingAttention - sessionId)
    }

    fun applyResumedHistory(
        current: RedstartUiState,
        persisted: SessionHistoryUi,
    ): RedstartUiState {
        val hasActive = persisted.activeTurn != null
        val reconciled = reconcile(current.items, persisted)
        val persistedPlan = parsePlanJson(persisted.planJson)
        val nextPlan = when {
            persistedPlan.isNotEmpty() -> reconcilePlanSteps(current.planSteps, persisted.planJson, hasActive)
            // Server filtered out or cleared stale plan when no longer valid for latest turn.
            persisted.planJson == null && current.items.size < reconciled.size -> emptyList()
            !hasActive -> finalizePlanSteps(current.planSteps, "end_turn")
            else -> current.planSteps
        }
        return current.copy(
            items = reconciled,
            planSteps = nextPlan,
            isGenerating = hasActive,
            activityLabel = persisted.activeTurn?.label,
        )
    }

    fun parseSessionHistoryJson(obj: JSONObject, sessionId: String): SessionHistoryUi =
        parseSessionHistoryJson(obj.toString(), sessionId)

    fun parseSessionHistoryJson(rawJson: String, sessionId: String): SessionHistoryUi {
        val parsed = coreParseSessionHistory(rawJson, sessionId)
            ?: return SessionHistoryUi(sessionId = sessionId, items = emptyList(), planJson = null, activeTurn = null)
        return SessionHistoryUi(
            sessionId = parsed.sessionId,
            items = parsed.items.map {
                PersistedEventUi(
                    itemKey = it.itemKey,
                    kind = it.kind,
                    toolCallId = it.toolCallId,
                    title = it.title,
                    toolKind = it.toolKind,
                    status = it.status,
                    thought = it.thought,
                    body = it.body,
                    rawJson = it.rawJson,
                )
            },
            planJson = parsed.planJson,
            activeTurn = parsed.activeTurn?.let {
                ActiveTurnUi(
                    agentId = it.agentId,
                    sessionId = it.sessionId,
                    label = it.label,
                    startedAt = it.startedAt,
                )
            },
        )
    }

    fun buildPromptDisplayBody(
        trimmed: String,
        audioClip: RecordedAudioClip?,
        images: List<PendingImageAttachment>,
        resources: List<uniffi.redstart_core.PromptResourceAttachment>,
    ): String = trimmed.ifEmpty {
        when {
            audioClip != null -> "[Voice clip · ${(audioClip.durationMs / 1000L).coerceAtLeast(1)}s]"
            images.isNotEmpty() -> if (images.size == 1) "[Image attached]" else "[${images.size} images attached]"
            else -> resources.joinToString("\n") { "[Attached ${it.uri}]" }
        }
    }

    fun buildTurnStats(
        elapsedMs: Long,
        startTok: ULong?,
        endTok: ULong?,
        thoughtChars: Int,
        outputChars: Int,
        toolCalls: Int,
    ): TurnStats {
        val core = coreBuildTurnStats(elapsedMs, startTok, endTok, thoughtChars, outputChars, toolCalls)
        return TurnStats(
            durationMs = core.durationMs,
            thoughtTokens = core.thoughtTokens,
            outputTokens = core.outputTokens,
            toolCalls = core.toolCalls,
            exactDeltaTokens = core.exactDeltaTokens,
        )
    }

    fun cancelOpenInteractiveItems(items: List<TimelineItem>): List<TimelineItem> {
        var changed = false
        val updated = items.map { item ->
            when {
                item is TimelineItem.Permission && item.resolvedLabel == null -> {
                    changed = true
                    item.copy(resolvedLabel = "Cancelled")
                }
                item is TimelineItem.Elicitation && item.resolvedLabel == null -> {
                    changed = true
                    item.copy(resolvedLabel = "Cancelled")
                }
                else -> item
            }
        }
        return if (changed) updated else items
    }

    fun applyCompletedStats(
        current: RedstartUiState,
        completedStats: TurnStats,
        computedThoughtMs: Long?,
        stopReason: String? = null,
    ): RedstartUiState {
        val reason = stopReason?.takeIf { it.isNotBlank() && it != "end_turn" }
        val effectiveStats = if (reason != null && completedStats.stopReason == null) {
            completedStats.copy(stopReason = reason)
        } else {
            completedStats
        }
        val list = current.items.toMutableList()
        val lastUserIdx = list.indexOfLast { it is TimelineItem.Chat && it.sender == "You" }
        val lastAgentIdx = list.indexOfLast { it is TimelineItem.Chat && it.sender == "Agent" }
            .takeIf { it > lastUserIdx } ?: -1
        if (lastAgentIdx >= 0) {
            val agentItem = list[lastAgentIdx] as TimelineItem.Chat
            list[lastAgentIdx] = agentItem.copy(
                stats = TurnTelemetryApi.mergeCompletedStatsPreservingTelemetry(agentItem.stats, effectiveStats),
                thoughtDurationMs = agentItem.thoughtDurationMs ?: computedThoughtMs,
            )
        }
        return current.copy(
            items = cancelOpenInteractiveItems(list),
            planSteps = finalizePlanSteps(current.planSteps, stopReason ?: "end_turn"),
            isGenerating = false,
            activityLabel = null,
            activeTurns = current.sessionId?.let { current.activeTurns - it } ?: current.activeTurns,
            hapticEventSeq = current.hapticEventSeq + 1,
        )
    }

    fun withWorkspaceCwd(current: RedstartUiState, targetCwd: String): RedstartUiState =
        if (targetCwd == current.cwd) current
        else current.copy(cwd = targetCwd, workspaceDiagnostics = null)

    fun rollbackSessionSelection(
        current: RedstartUiState,
        previousState: RedstartUiState,
        errorMessage: String,
    ): RedstartUiState = current.copy(
        sessionId = previousState.sessionId,
        cwd = previousState.cwd,
        workspaceDiagnostics = previousState.workspaceDiagnostics,
        items = previousState.items,
        isLoadingSession = false,
        planSteps = previousState.planSteps,
        usedTokens = previousState.usedTokens,
        maxTokens = previousState.maxTokens,
        sessionCostAmount = previousState.sessionCostAmount,
        sessionCostCurrency = previousState.sessionCostCurrency,
        sessionUsage = previousState.sessionUsage,
        isGenerating = previousState.isGenerating,
        activityLabel = previousState.activityLabel,
        composerDraft = previousState.composerDraft,
        pendingImages = previousState.pendingImages,
        pendingResources = previousState.pendingResources,
        queuedPrompts = previousState.queuedPrompts,
    ).withBanner("Failed to load session: $errorMessage")

    fun isTransientBusyError(rawMessage: String?): Boolean = coreIsTransientBusyError(rawMessage)

    fun resetForFreshSession(
        current: RedstartUiState,
        sessionId: String,
        cwd: String,
        sessions: List<uniffi.redstart_core.SessionInfo>,
        bannerMessage: String? = null,
    ): RedstartUiState = current.copy(
        cwd = cwd,
        workspaceDiagnostics = if (cwd != current.cwd) null else current.workspaceDiagnostics,
        sessionId = sessionId,
        sessions = sessions,
        sessionCatalogMeta = current.sessionCatalogMeta + (
            sessionId to SessionCatalogMetaUi(
                updatedAt = System.currentTimeMillis() / 1000L,
                liveState = "live_local",
            )
        ),
        items = emptyList(),
        isLoadingSession = false,
        isGenerating = false,
        activityLabel = null,
        composerDraft = "",
        pendingImages = emptyList(),
        pendingResources = emptyList(),
        queuedPrompts = emptyList(),
        planSteps = emptyList(),
        usedTokens = null,
        maxTokens = null,
        sessionCostAmount = null,
        sessionCostCurrency = null,
        sessionUsage = null,
        sessionRenderRevision = current.sessionRenderRevision + 1,
    ).let { if (bannerMessage != null) it.withBanner(bannerMessage) else it }

    fun applyTurnFinished(current: RedstartUiState, stopReason: String?): RedstartUiState {
        val reason = stopReason?.takeIf { it.isNotBlank() && it != "end_turn" }
        val list = current.items.toMutableList()
        if (reason != null) {
            val lastAgentIdx = list.indexOfLast { it is TimelineItem.Chat && it.sender == "Agent" }
            if (lastAgentIdx >= 0) {
                val agentItem = list[lastAgentIdx] as TimelineItem.Chat
                val nextStats = (agentItem.stats ?: TurnStats()).copy(stopReason = reason)
                list[lastAgentIdx] = agentItem.copy(stats = nextStats)
            }
        }
        return current.copy(
            items = cancelOpenInteractiveItems(list),
            planSteps = finalizePlanSteps(current.planSteps, stopReason),
            isGenerating = false,
            activityLabel = null,
            activeTurns = current.sessionId?.let { current.activeTurns - it } ?: current.activeTurns,
            hapticEventSeq = current.hapticEventSeq + 1,
        )
    }

    fun reconcile(
        replayed: List<TimelineItem>,
        persisted: SessionHistoryUi?,
        cached: List<TimelineItem> = emptyList(),
    ): List<TimelineItem> {
        val persistedItems = persisted?.items?.mapNotNull(::toTimelineItem).orEmpty()
        val hasActiveTurn = persisted?.activeTurn != null

        val merged: MutableList<TimelineItem> = when {
            replayed.isNotEmpty() -> {
                val withPersisted = mergeTailItems(replayed, persistedItems)
                mergeTailItems(withPersisted, cached)
            }
            persistedItems.isNotEmpty() -> mergeTailItems(persistedItems, cached)
            else -> cached.toMutableList()
        }

        if (!hasActiveTurn) {
            cancelOpenTimelineItems(merged)
        }
        return ensureUniqueIds(merged)
    }

    private fun cancelOpenTimelineItems(items: MutableList<TimelineItem>) {
        for (i in items.indices) {
            items[i] = when (val item = items[i]) {
                is TimelineItem.Tool -> if (isTerminalToolStatus(item.status)) item else item.copy(status = "cancelled")
                is TimelineItem.Subagent -> if (isTerminalToolStatus(item.status)) item else item.copy(status = "cancelled")
                is TimelineItem.Permission -> if (item.resolvedLabel != null) item else item.copy(resolvedLabel = "Cancelled")
                is TimelineItem.Elicitation -> if (item.resolvedLabel != null) item else item.copy(resolvedLabel = "Cancelled")
                else -> item
            }
        }
    }
}
