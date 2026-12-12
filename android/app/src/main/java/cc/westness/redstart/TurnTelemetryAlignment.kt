package cc.westness.redstart

/**
 * Pure timeline alignment, live telemetry attachment, and snapshot stats preservation helpers for
 * per-turn telemetry records.
 */
internal object TurnTelemetryAlignment {
    private const val MAX_TURNS = 200

    private data class TurnSlot(
        val userBody: String?,
        val finalAgentIdx: Int?,
        val thoughtAgentIndices: List<Int>,
    )

    private fun collectFinalAssistantTurnIndices(items: List<TimelineItem>): List<Int> {
        val indices = mutableListOf<Int>()
        var lastAgentIdxInTurn = -1
        items.forEachIndexed { idx, item ->
            val chat = item as? TimelineItem.Chat ?: return@forEachIndexed
            if (chat.sender == "You") {
                if (lastAgentIdxInTurn >= 0) {
                    indices.add(lastAgentIdxInTurn)
                    lastAgentIdxInTurn = -1
                }
            } else if (chat.sender == "Agent" && chat.body.isNotBlank()) {
                lastAgentIdxInTurn = idx
            }
        }
        if (lastAgentIdxInTurn >= 0) indices.add(lastAgentIdxInTurn)
        return indices
    }

    private fun attachTelemetryToChat(chat: TimelineItem.Chat, rec: TurnTelemetryUi): TimelineItem.Chat {
        val existingStats = chat.stats
        if (existingStats == null || (existingStats.telemetry != null && existingStats.telemetry != rec)) {
            return chat.copy(
                stats = TurnStats(
                    durationMs = rec.durationMs,
                    thoughtTokens = rec.thoughtTokens.toInt().coerceAtLeast(0),
                    outputTokens = rec.outputTokens.toInt().coerceAtLeast(1),
                    toolCalls = rec.toolCount,
                    stopReason = rec.stopReason,
                    telemetry = rec,
                ),
            )
        }
        return chat.copy(
            stats = existingStats.copy(
                durationMs = existingStats.durationMs ?: rec.durationMs,
                outputTokens = rec.outputTokens.toInt().coerceAtLeast(existingStats.outputTokens),
                thoughtTokens = rec.thoughtTokens.toInt().coerceAtLeast(existingStats.thoughtTokens),
                toolCalls = maxOf(existingStats.toolCalls, rec.toolCount),
                telemetry = rec,
            ),
        )
    }

    private fun collectTurnSlots(items: List<TimelineItem>): List<TurnSlot> {
        val slots = mutableListOf<TurnSlot>()
        var currentUserBody: String? = null
        var lastAgentIdx: Int? = null
        var thoughtIndices = mutableListOf<Int>()
        var sawTurnContent = false
        fun flush() {
            if (sawTurnContent) {
                slots.add(TurnSlot(currentUserBody, lastAgentIdx, thoughtIndices.toList()))
            }
            lastAgentIdx = null
            thoughtIndices = mutableListOf()
            sawTurnContent = false
        }
        items.forEachIndexed { idx, item ->
            val chat = item as? TimelineItem.Chat ?: return@forEachIndexed
            if (chat.sender == "You") {
                flush()
                currentUserBody = chat.body
                sawTurnContent = true
            } else if (chat.sender == "Agent") {
                sawTurnContent = true
                if (chat.thought.isNotBlank()) thoughtIndices.add(idx)
                if (chat.body.isNotBlank()) lastAgentIdx = idx
            }
        }
        flush()
        return slots
    }

    private fun compareTelemetryOrder(a: TurnTelemetryUi, b: TurnTelemetryUi): Int {
        if (a.turnIndex > 0 && b.turnIndex > 0 && a.turnIndex != b.turnIndex) {
            return a.turnIndex.compareTo(b.turnIndex)
        }
        return a.id.compareTo(b.id)
    }

    private fun sameTelemetryTurn(a: TurnTelemetryUi, b: TurnTelemetryUi): Boolean =
        (a.id > 0L && b.id > 0L && a.id == b.id) ||
            (a.turnIndex > 0 && b.turnIndex > 0 && a.turnIndex == b.turnIndex)

    private fun isDifferentKnownTurn(a: TurnTelemetryUi, b: TurnTelemetryUi): Boolean =
        (a.turnIndex > 0 && b.turnIndex > 0 && a.turnIndex != b.turnIndex) ||
            (a.id > 0L && b.id > 0L && a.id != b.id)

    fun completedAssistantTurnIndices(
        items: List<TimelineItem>,
        isGenerating: Boolean = false,
    ): List<Int> {
        val allIndices = collectFinalAssistantTurnIndices(items)
        if (allIndices.isEmpty()) return emptyList()
        val lastUserIdx = items.indexOfLast { it is TimelineItem.Chat && it.sender == "You" }
        return if (isGenerating && allIndices.last() > lastUserIdx) {
            allIndices.dropLast(1)
        } else {
            allIndices
        }
    }

    fun mergeTurnTelemetryLists(
        fetched: List<TurnTelemetryUi>,
        existing: List<TurnTelemetryUi>,
    ): List<TurnTelemetryUi> {
        val merged = fetched.toMutableList()
        val maxId = fetched.maxOfOrNull { it.id } ?: 0L
        val maxTurnIndex = fetched.maxOfOrNull { it.turnIndex } ?: 0
        for (cur in existing) {
            val isDup = merged.any { sameTelemetryTurn(it, cur) }
            val isNewer = (cur.id > 0L && cur.id > maxId) || (cur.turnIndex > 0 && cur.turnIndex > maxTurnIndex)
            if (!isDup && isNewer) merged.add(cur)
        }
        merged.sortWith(::compareTelemetryOrder)
        return if (merged.size > MAX_TURNS) merged.takeLast(MAX_TURNS) else merged
    }

    fun upsertLiveTurnTelemetry(
        existing: List<TurnTelemetryUi>,
        record: TurnTelemetryUi,
    ): List<TurnTelemetryUi> {
        val out = existing.toMutableList()
        val dupIdx = out.indexOfFirst { sameTelemetryTurn(it, record) }
        if (dupIdx >= 0) out[dupIdx] = record else out.add(record)
        out.sortWith(::compareTelemetryOrder)
        return if (out.size > MAX_TURNS) out.takeLast(MAX_TURNS) else out
    }

    private fun mergeNewerExistingTelemetry(
        items: List<TimelineItem>,
        assistantIndices: List<Int>,
        fetched: List<TurnTelemetryUi>,
    ): List<TurnTelemetryUi> {
        val existing = assistantIndices.mapNotNull { idx ->
            (items[idx] as? TimelineItem.Chat)?.stats?.telemetry
        }
        val merged = fetched.toMutableList()
        for (cur in existing) {
            if (merged.none { sameTelemetryTurn(it, cur) }) {
                merged.add(cur)
            }
        }
        merged.sortWith(::compareTelemetryOrder)
        return if (merged.size > MAX_TURNS) merged.takeLast(MAX_TURNS) else merged
    }

    private fun findRightmostAnchor(
        items: List<TimelineItem>,
        assistantIndices: List<Int>,
        effectiveTurns: List<TurnTelemetryUi>,
    ): Pair<Int, Int>? {
        for (slotPos in assistantIndices.lastIndex downTo 0) {
            val existing = (items[assistantIndices[slotPos]] as? TimelineItem.Chat)?.stats?.telemetry
                ?: continue
            val turnIdx = effectiveTurns.indexOfFirst { sameTelemetryTurn(it, existing) }
            if (turnIdx >= 0) return slotPos to turnIdx
        }
        return null
    }

    private fun hasTurnIndexGapAfter(turns: List<TurnTelemetryUi>, anchorIdx: Int): Boolean {
        val anchor = turns.getOrNull(anchorIdx) ?: return false
        if (anchor.turnIndex <= 0) return false
        for (i in (anchorIdx + 1) until turns.size) {
            val rec = turns[i]
            if (rec.turnIndex <= 0) continue
            if (rec.turnIndex != anchor.turnIndex + (i - anchorIdx)) return true
        }
        return false
    }

    private fun bindSingleSlot(
        updated: MutableList<TimelineItem>,
        itemIdx: Int,
        rec: TurnTelemetryUi,
    ): Boolean {
        val chat = updated[itemIdx] as? TimelineItem.Chat ?: return false
        if (chat.stats?.telemetry == rec) return false
        updated[itemIdx] = attachTelemetryToChat(chat, rec)
        return true
    }

    private fun bindTailAligned(
        updated: MutableList<TimelineItem>,
        slots: List<Int>,
        turns: List<TurnTelemetryUi>,
    ): Boolean {
        var changed = false
        val count = minOf(slots.size, turns.size)
        val slotStart = slots.size - count
        val turnStart = turns.size - count
        for (i in 0 until count) {
            if (bindSingleSlot(updated, slots[slotStart + i], turns[turnStart + i])) {
                changed = true
            }
        }
        return changed
    }

    private fun bindSparseSuffixAfterAnchor(
        updated: MutableList<TimelineItem>,
        assistantIndices: List<Int>,
        effectiveTurns: List<TurnTelemetryUi>,
        anchorSlotPos: Int,
        anchorTurnIdx: Int,
    ): Boolean {
        val anchorTurn = effectiveTurns[anchorTurnIdx]
        if (anchorTurn.turnIndex <= 0) return false
        var changed = false
        for (i in (anchorTurnIdx + 1) until effectiveTurns.size) {
            val rec = effectiveTurns[i]
            if (rec.turnIndex <= anchorTurn.turnIndex) continue
            val targetPos = anchorSlotPos + (rec.turnIndex - anchorTurn.turnIndex)
            if (targetPos in (anchorSlotPos + 1) until assistantIndices.size &&
                bindSingleSlot(updated, assistantIndices[targetPos], rec)
            ) {
                changed = true
            }
        }
        return changed
    }

    private fun bindAroundAnchor(
        updated: MutableList<TimelineItem>,
        assistantIndices: List<Int>,
        effectiveTurns: List<TurnTelemetryUi>,
        anchorSlotPos: Int,
        anchorTurnIdx: Int,
    ): Boolean {
        var changed = bindTailAligned(
            updated,
            assistantIndices.subList(0, anchorSlotPos + 1),
            effectiveTurns.subList(0, anchorTurnIdx + 1),
        )
        if (hasTurnIndexGapAfter(effectiveTurns, anchorTurnIdx)) {
            return bindSparseSuffixAfterAnchor(
                updated,
                assistantIndices,
                effectiveTurns,
                anchorSlotPos,
                anchorTurnIdx,
            ) || changed
        }
        val newSlots = assistantIndices.lastIndex - anchorSlotPos
        val newTurns = effectiveTurns.lastIndex - anchorTurnIdx
        val pairCount = minOf(newSlots, newTurns)
        for (k in 1..pairCount) {
            if (bindSingleSlot(updated, assistantIndices[anchorSlotPos + k], effectiveTurns[anchorTurnIdx + k])) {
                changed = true
            }
        }
        return changed
    }

    fun mergeTurnTelemetryIntoTimeline(
        items: List<TimelineItem>,
        turns: List<TurnTelemetryUi>,
        isGenerating: Boolean = false,
    ): List<TimelineItem> {
        if (turns.isEmpty() || items.isEmpty()) return items
        val assistantIndices = completedAssistantTurnIndices(items, isGenerating)
        if (assistantIndices.isEmpty()) return items

        val effectiveTurns = mergeNewerExistingTelemetry(items, assistantIndices, turns)
        val updated = items.toMutableList()
        val anchor = findRightmostAnchor(items, assistantIndices, effectiveTurns)
        val changed = if (anchor != null) {
            bindAroundAnchor(updated, assistantIndices, effectiveTurns, anchor.first, anchor.second)
        } else {
            bindTailAligned(updated, assistantIndices, effectiveTurns)
        }
        return if (changed) updated else items
    }

    fun applyLiveTurnTelemetry(
        items: List<TimelineItem>,
        record: TurnTelemetryUi,
        isGenerating: Boolean = false,
    ): List<TimelineItem> {
        val targetIdx = if (isGenerating) {
            completedAssistantTurnIndices(items, isGenerating = true).lastOrNull() ?: return items
        } else {
            val lastUserIdx = items.indexOfLast { it is TimelineItem.Chat && it.sender == "You" }
            val searchStart = if (lastUserIdx >= 0) lastUserIdx + 1 else 0
            var found = -1
            for (i in items.lastIndex downTo searchStart) {
                val item = items[i]
                if (item is TimelineItem.Chat && item.sender == "Agent" && item.body.isNotBlank()) {
                    found = i
                    break
                }
            }
            if (found < 0) return items
            found
        }
        val chat = items[targetIdx] as TimelineItem.Chat
        val existing = chat.stats?.telemetry
        if (existing == record || (existing != null && isDifferentKnownTurn(existing, record))) {
            return items
        }
        val updated = items.toMutableList()
        updated[targetIdx] = attachTelemetryToChat(chat, record)
        return updated
    }

    fun mergeCompletedStatsPreservingTelemetry(
        existing: TurnStats?,
        completed: TurnStats,
    ): TurnStats {
        val rec = existing?.telemetry
        return if (rec != null) {
            completed.copy(
                durationMs = completed.durationMs ?: existing.durationMs ?: rec.durationMs,
                outputTokens = maxOf(completed.outputTokens, existing.outputTokens, rec.outputTokens.toInt()),
                thoughtTokens = maxOf(completed.thoughtTokens, existing.thoughtTokens, rec.thoughtTokens.toInt()),
                toolCalls = maxOf(completed.toolCalls, existing.toolCalls, rec.toolCount),
                stopReason = completed.stopReason ?: existing.stopReason ?: rec.stopReason,
                telemetry = rec,
            )
        } else {
            completed.copy(stopReason = completed.stopReason ?: existing?.stopReason)
        }
    }

    private fun resolveTurnSlotOffset(curSlots: List<TurnSlot>, candSlots: List<TurnSlot>): Int? {
        if (curSlots.isEmpty() || candSlots.isEmpty()) return null
        val curFirst = curSlots[0].userBody
        val candFirst = candSlots[0].userBody
        if (curFirst == null || candFirst == null || curFirst == candFirst) return 0
        if (candSlots.size < curSlots.size) return null
        val tailOffset = candSlots.size - curSlots.size
        return tailOffset.takeIf { candSlots[it].userBody == curFirst }
    }

    private fun copySlotMeta(
        current: List<TimelineItem>,
        curSlot: TurnSlot,
        candSlot: TurnSlot,
        updated: MutableList<TimelineItem>,
    ): Boolean {
        var changed = false
        val curStats = curSlot.finalAgentIdx?.let { (current[it] as? TimelineItem.Chat)?.stats }
        val candFinalIdx = candSlot.finalAgentIdx
        if (curStats != null && candFinalIdx != null) {
            val candAgent = updated[candFinalIdx] as? TimelineItem.Chat
            if (candAgent != null && candAgent.stats == null) {
                updated[candFinalIdx] = candAgent.copy(stats = curStats)
                changed = true
            }
        }
        val thoughtPairs = minOf(curSlot.thoughtAgentIndices.size, candSlot.thoughtAgentIndices.size)
        for (t in 0 until thoughtPairs) {
            val curThoughtMs = (current[curSlot.thoughtAgentIndices[t]] as? TimelineItem.Chat)?.thoughtDurationMs
            val candIdx = candSlot.thoughtAgentIndices[t]
            val candAgent = updated[candIdx] as? TimelineItem.Chat
            if (curThoughtMs != null && candAgent != null && candAgent.thoughtDurationMs == null) {
                updated[candIdx] = candAgent.copy(thoughtDurationMs = curThoughtMs)
                changed = true
            }
        }
        return changed
    }

    fun preserveChatStatsAcrossSnapshot(
        current: List<TimelineItem>,
        candidate: List<TimelineItem>,
    ): List<TimelineItem> {
        val hasAnyMeta = current.any {
            it is TimelineItem.Chat && it.sender == "Agent" && (it.stats != null || it.thoughtDurationMs != null)
        }
        if (!hasAnyMeta || candidate.isEmpty()) return candidate
        val curSlots = collectTurnSlots(current)
        val candSlots = collectTurnSlots(candidate)
        val offset = resolveTurnSlotOffset(curSlots, candSlots) ?: return candidate

        val updated = candidate.toMutableList()
        var changed = false
        val pairCount = minOf(curSlots.size, candSlots.size - offset)
        for (k in 0 until pairCount) {
            if (copySlotMeta(current, curSlots[k], candSlots[offset + k], updated)) {
                changed = true
            }
        }
        return if (changed) updated else candidate
    }
}
