package cc.westness.redstart

import org.json.JSONObject
import uniffi.redstart_core.PlanStep

/**
 * Pure Kotlin reconciler merging ACP `session/load` replayed timeline items with Redstart's
 * server-persisted SQLite transcript (`GET /api/sessions/{id}/history`).
 *
 * Mirrors the Web UI's `reconcileSessionHistory` logic so both clients behave identically across
 * restarts, mid-turn cancellations, and agents with partial or unsupported `session/load` replay.
 */
object SessionHistoryReconciler {
    private fun isTerminalToolStatus(status: String?): Boolean {
        val low = status?.lowercase().orEmpty()
        return low == "completed" ||
            low == "failed" ||
            low == "error" ||
            low == "cancelled" ||
            low == "canceled"
    }

    fun parsePlanJson(planJson: String?): List<PlanStep> {
        if (planJson.isNullOrBlank()) return emptyList()
        val obj = runCatching { JSONObject(planJson) }.getOrNull() ?: return emptyList()
        val arr = obj.optJSONArray("steps")
            ?: obj.optJSONArray("todos")
            ?: obj.optJSONArray("plan")
            ?: obj.optJSONArray("entries")
            ?: return emptyList()
        return buildList {
            for (i in 0 until arr.length()) {
                val entry = arr.optJSONObject(i) ?: continue
                val title = entry.optString("title").ifBlank {
                    entry.optString("content").ifBlank {
                        entry.optString("step").ifBlank { entry.optString("description") }
                    }
                }.trim()
                if (title.isEmpty()) continue
                val rawStatus = entry.optString("status", "pending").lowercase()
                val normalized = when (rawStatus) {
                    "done", "completed" -> "completed"
                    "in_progress", "in-progress", "active" -> "in_progress"
                    else -> rawStatus
                }
                add(PlanStep(content = title, status = normalized))
            }
        }
    }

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
        is TimelineItem.Tool -> if (item.toolCallId.isNotBlank()) "tool:${item.toolCallId}" else ""
        is TimelineItem.Subagent -> if (item.subagentId.isNotBlank()) "subagent:${item.subagentId}" else ""
        is TimelineItem.Elicitation -> "elicitation:${item.requestIdJson}"
        is TimelineItem.Permission -> "perm:${item.requestId}"
        is TimelineItem.SystemDivider -> "divider:${item.label}"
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

    private fun mergeTailItems(
        base: List<TimelineItem>,
        extra: List<TimelineItem>,
    ): MutableList<TimelineItem> {
        if (extra.isEmpty()) return base.toMutableList()
        if (base.isEmpty()) return extra.toMutableList()
        val out = base.toMutableList()
        val existingToolIds = HashSet<String>()
        val extraTools = extra.filterIsInstance<TimelineItem.Tool>().associateBy { it.toolCallId }
        val extraChatsById = extra.filterIsInstance<TimelineItem.Chat>().associateBy { it.id }
        for (i in out.indices) {
            when (val cur = out[i]) {
                is TimelineItem.Tool -> {
                    existingToolIds.add(cur.toolCallId)
                    val p = extraTools[cur.toolCallId] ?: continue
                    val nextStatus = if (!isTerminalToolStatus(cur.status) && isTerminalToolStatus(p.status)) p.status else cur.status
                    val nextDetail = if (cur.detail.isNullOrBlank() || (p.detail != null && p.detail.length > cur.detail.length)) {
                        p.detail ?: cur.detail
                    } else {
                        cur.detail
                    }
                    if (nextStatus != cur.status || nextDetail != cur.detail) {
                        out[i] = cur.copy(status = nextStatus, detail = nextDetail)
                    }
                }
                is TimelineItem.Chat -> {
                    val sameId = extraChatsById[cur.id]
                    if (sameId != null && sameId.sender == cur.sender) {
                        out[i] = mergeChatInPlace(cur, sameId)
                    }
                }
                else -> Unit
            }
        }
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
            if (p is TimelineItem.Tool && p.toolCallId in existingToolIds) continue
            if (p.id in existingIds) continue
            out.add(p)
            existingIds.add(p.id)
            if (p is TimelineItem.Tool) existingToolIds.add(p.toolCallId)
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
                }
            }
        }
    }

    fun isTerminalPlanStatus(status: String?): Boolean {
        val low = status?.lowercase().orEmpty()
        return low == "completed" ||
            low == "done" ||
            low == "skipped" ||
            low == "failed" ||
            low == "cancelled" ||
            low == "canceled"
    }

    fun finalizePlanSteps(steps: List<PlanStep>, stopReason: String?): List<PlanStep> {
        if (steps.isEmpty()) return emptyList()
        val lowReason = stopReason?.lowercase().orEmpty()
        val isCancelled = lowReason == "cancelled" || lowReason == "canceled" || lowReason == "error"
        if (isCancelled) {
            return steps.map { step ->
                if (isTerminalPlanStatus(step.status)) step else step.copy(status = "cancelled")
            }
        }
        val hasPending = steps.any { step ->
            val st = step.status.lowercase()
            st.isEmpty() || st == "pending"
        }
        if (hasPending) return steps
        return steps.map { step ->
            val st = step.status.lowercase()
            if (st == "in_progress" || st == "in-progress" || st == "active") {
                step.copy(status = "completed")
            } else {
                step
            }
        }
    }

    fun reconcilePlanSteps(
        replayedPlan: List<PlanStep>,
        persistedPlanJson: String?,
        hasActiveTurn: Boolean,
    ): List<PlanStep> {
        val persistedPlan = parsePlanJson(persistedPlanJson)
        val chosen = when {
            replayedPlan.isNotEmpty() && persistedPlan.isNotEmpty() -> {
                val repResolved = replayedPlan.count { isTerminalPlanStatus(it.status) }
                val perResolved = persistedPlan.count { isTerminalPlanStatus(it.status) }
                if (perResolved >= repResolved) persistedPlan else replayedPlan
            }
            persistedPlan.isNotEmpty() -> persistedPlan
            else -> replayedPlan
        }
        return if (hasActiveTurn) chosen else finalizePlanSteps(chosen, "end_turn")
    }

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

    private fun JSONObject.optCleanString(key: String): String? =
        if (isNull(key)) null else optString(key).takeIf { it.isNotBlank() }

    private fun parsePersistedEvent(item: JSONObject, index: Int): PersistedEventUi? {
        val kind = item.optCleanString("kind") ?: return null
        return PersistedEventUi(
            itemKey = item.optCleanString("item_key") ?: "$kind-$index",
            kind = kind,
            toolCallId = item.optCleanString("tool_call_id"),
            title = item.optCleanString("title"),
            toolKind = item.optCleanString("tool_kind"),
            status = item.optCleanString("status"),
            thought = if (item.isNull("thought")) "" else item.optString("thought", ""),
            body = if (item.isNull("body")) "" else item.optString("body", ""),
            rawJson = item.optCleanString("raw_json"),
        )
    }

    fun parseSessionHistoryJson(obj: JSONObject, sessionId: String): SessionHistoryUi {
        val arr = obj.optJSONArray("items")
        val items = buildList {
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    arr.optJSONObject(i)?.let { parsePersistedEvent(it, i) }?.let(::add)
                }
            }
        }
        val activeTurn = obj.optJSONObject("active_turn")?.let {
            ActiveTurnUi(
                agentId = "",
                sessionId = it.optCleanString("session_id") ?: sessionId,
                label = it.optCleanString("label") ?: "Working…",
                startedAt = it.optLong("started_at", 0L),
            )
        }
        return SessionHistoryUi(
            sessionId = obj.optCleanString("session_id") ?: sessionId,
            items = items,
            planJson = obj.optCleanString("plan_json"),
            activeTurn = activeTurn,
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
        val exactDelta = if (startTok != null && endTok != null && endTok >= startTok) {
            (endTok - startTok).toInt().takeIf { it > 0 }
        } else {
            null
        }
        return TurnStats(
            durationMs = elapsedMs.coerceAtLeast(1L),
            thoughtTokens = if (thoughtChars > 0) (thoughtChars / 4).coerceAtLeast(1) else 0,
            outputTokens = if (outputChars > 0) (outputChars / 4).coerceAtLeast(1) else 0,
            toolCalls = toolCalls,
            exactDeltaTokens = exactDelta,
        )
    }

    fun applyCompletedStats(
        current: RedstartUiState,
        completedStats: TurnStats,
        computedThoughtMs: Long?,
    ): RedstartUiState {
        val list = current.items.toMutableList()
        val lastUserIdx = list.indexOfLast { it is TimelineItem.Chat && it.sender == "You" }
        val lastAgentIdx = list.indexOfLast { it is TimelineItem.Chat && it.sender == "Agent" }
            .takeIf { it > lastUserIdx } ?: -1
        if (lastAgentIdx >= 0) {
            val agentItem = list[lastAgentIdx] as TimelineItem.Chat
            list[lastAgentIdx] = agentItem.copy(
                stats = TurnTelemetryApi.mergeCompletedStatsPreservingTelemetry(agentItem.stats, completedStats),
                thoughtDurationMs = agentItem.thoughtDurationMs ?: computedThoughtMs,
            )
        }
        return current.copy(items = list, isGenerating = false, activityLabel = null)
    }

    fun rollbackSessionSelection(
        current: RedstartUiState,
        previousState: RedstartUiState,
        errorMessage: String,
    ): RedstartUiState = current.copy(
        sessionId = previousState.sessionId,
        cwd = previousState.cwd,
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

    fun isTransientBusyError(rawMessage: String?): Boolean {
        val low = rawMessage?.lowercase().orEmpty()
        return "being cancelled" in low ||
            "being canceled" in low ||
            "wait for it to finish" in low ||
            "already running" in low ||
            "prompt in progress" in low ||
            "session is busy" in low
    }

    fun resetForFreshSession(
        current: RedstartUiState,
        sessionId: String,
        cwd: String,
        sessions: List<uniffi.redstart_core.SessionInfo>,
        bannerMessage: String? = null,
    ): RedstartUiState = current.copy(
        cwd = cwd,
        sessionId = sessionId,
        sessions = sessions,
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
            items = list,
            planSteps = finalizePlanSteps(current.planSteps, stopReason),
            isGenerating = false,
            activityLabel = null,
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
                else -> item
            }
        }
    }
}
