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
        "user" -> TimelineItem.Chat(
            id = "db-${ev.itemKey}",
            sender = "You",
            body = ev.body,
        )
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
        is TimelineItem.Chat -> if (item.sender == "You") {
            "user:${item.body.trim().take(160)}"
        } else {
            val bodyKey = item.body.trim().take(160)
            val thoughtKey = item.thought.trim().take(80)
            "agent:${bodyKey.ifEmpty { thoughtKey }}"
        }
        else -> ""
    }

    private fun mergeTailItems(
        base: List<TimelineItem>,
        extra: List<TimelineItem>,
    ): MutableList<TimelineItem> {
        if (extra.isEmpty()) return base.toMutableList()
        if (base.isEmpty()) return extra.toMutableList()
        val out = base.toMutableList()
        val extraTools = extra
            .filterIsInstance<TimelineItem.Tool>()
            .associateBy { it.toolCallId }
        for (i in out.indices) {
            val cur = out[i]
            if (cur is TimelineItem.Tool) {
                val p = extraTools[cur.toolCallId] ?: continue
                val nextStatus = if (!isTerminalToolStatus(cur.status) && isTerminalToolStatus(p.status)) {
                    p.status
                } else {
                    cur.status
                }
                val nextDetail = if (cur.detail.isNullOrBlank() || (p.detail != null && p.detail.length > cur.detail.length)) {
                    p.detail ?: cur.detail
                } else {
                    cur.detail
                }
                if (nextStatus != cur.status || nextDetail != cur.detail) {
                    out[i] = cur.copy(status = nextStatus, detail = nextDetail)
                }
            }
        }
        val mergedKeys = out.map(::itemMatchKey).filter { it.isNotEmpty() }.toHashSet()
        var anchorIdx = -1
        for (i in extra.indices.reversed()) {
            val k = itemMatchKey(extra[i])
            if (k.isNotEmpty() && k in mergedKeys) {
                anchorIdx = i
                break
            }
        }
        val toAppend = when {
            anchorIdx >= 0 && anchorIdx < extra.lastIndex -> extra.subList(anchorIdx + 1, extra.size)
            anchorIdx == -1 && extra.size > out.size -> extra.drop(out.size)
            else -> emptyList()
        }
        for (p in toAppend) {
            val k = itemMatchKey(p)
            if (k.isNotEmpty() && k in mergedKeys) continue
            out.add(p)
            if (k.isNotEmpty()) mergedKeys.add(k)
        }
        return out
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
        val clearBanner = current.bannerSessionId == sessionId
        return current.copy(
            sessionsAwaitingAttention = current.sessionsAwaitingAttention - sessionId,
            bannerMessage = if (clearBanner) null else current.bannerMessage,
            bannerSessionId = if (clearBanner) null else current.bannerSessionId,
        )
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
            cached.isNotEmpty() -> mergeTailItems(cached, persistedItems)
            else -> persistedItems.toMutableList()
        }

        if (!hasActiveTurn) {
            for (i in merged.indices) {
                val item = merged[i]
                if (item is TimelineItem.Tool && !isTerminalToolStatus(item.status)) {
                    merged[i] = item.copy(status = "cancelled")
                }
            }
        }
        return merged
    }
}
