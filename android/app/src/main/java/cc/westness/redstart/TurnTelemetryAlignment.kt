package cc.westness.redstart

import uniffi.redstart_core.CoreTimelineSlotSummary
import uniffi.redstart_core.CoreTurnTelemetry
import uniffi.redstart_core.coreCompletedAssistantTurnIndices
import uniffi.redstart_core.coreComputeSnapshotStatsPreservation
import uniffi.redstart_core.coreComputeTurnTelemetryBindings
import uniffi.redstart_core.coreFindLiveTelemetryTarget
import uniffi.redstart_core.coreMergeTurnTelemetryLists
import uniffi.redstart_core.coreUpsertLiveTurnTelemetry

internal fun TurnTelemetryUi.toCore(): CoreTurnTelemetry = CoreTurnTelemetry(
    id = id,
    sessionId = sessionId,
    turnIndex = turnIndex,
    agentId = agentId,
    modelId = modelId,
    stopReason = stopReason,
    startedAtMs = startedAtMs,
    completedAtMs = completedAtMs,
    ttftMs = ttftMs,
    durationMs = durationMs,
    thinkingMs = thinkingMs,
    streamingMs = streamingMs,
    toolMs = toolMs,
    toolCount = toolCount,
    inputTokens = inputTokens,
    outputTokens = outputTokens,
    thoughtTokens = thoughtTokens,
    cachedReadTokens = cachedReadTokens,
    cachedWriteTokens = cachedWriteTokens,
    costAmount = costAmount,
    costCurrency = costCurrency,
    isEstimated = isEstimated,
    activeTpsX10 = activeTpsX10,
    e2eTpsX10 = e2eTpsX10,
    sparklineTpsX10 = sparklineTpsX10,
)

internal fun CoreTurnTelemetry.toUi(): TurnTelemetryUi = TurnTelemetryUi(
    id = id,
    sessionId = sessionId,
    turnIndex = turnIndex,
    agentId = agentId,
    modelId = modelId,
    stopReason = stopReason,
    startedAtMs = startedAtMs,
    completedAtMs = completedAtMs,
    ttftMs = ttftMs,
    durationMs = durationMs,
    thinkingMs = thinkingMs,
    streamingMs = streamingMs,
    toolMs = toolMs,
    toolCount = toolCount,
    inputTokens = inputTokens,
    outputTokens = outputTokens,
    thoughtTokens = thoughtTokens,
    cachedReadTokens = cachedReadTokens,
    cachedWriteTokens = cachedWriteTokens,
    costAmount = costAmount,
    costCurrency = costCurrency,
    isEstimated = isEstimated,
    activeTpsX10 = activeTpsX10,
    e2eTpsX10 = e2eTpsX10,
    sparklineTpsX10 = sparklineTpsX10,
)

private fun List<TimelineItem>.toCoreSlotSummaries(): List<CoreTimelineSlotSummary> =
    mapIndexedNotNull { idx, item ->
        val chat = item as? TimelineItem.Chat ?: return@mapIndexedNotNull null
        CoreTimelineSlotSummary(
            itemIdx = idx,
            sender = chat.sender,
            body = if (chat.sender == "You") chat.body else "",
            hasBody = chat.body.isNotBlank(),
            hasThought = chat.thought.isNotBlank(),
            hasStats = chat.stats != null,
            hasThoughtDuration = chat.thoughtDurationMs != null,
            existingTelemetry = chat.stats?.telemetry?.toCore(),
        )
    }

/**
 * Thin UniFFI facade over `redstart-core`'s per-turn telemetry alignment and stats preservation.
 */
internal object TurnTelemetryAlignment {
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

    fun completedAssistantTurnIndices(
        items: List<TimelineItem>,
        isGenerating: Boolean = false,
    ): List<Int> = coreCompletedAssistantTurnIndices(items.toCoreSlotSummaries(), isGenerating)

    fun mergeTurnTelemetryLists(
        fetched: List<TurnTelemetryUi>,
        existing: List<TurnTelemetryUi>,
    ): List<TurnTelemetryUi> = coreMergeTurnTelemetryLists(
        fetched.map(TurnTelemetryUi::toCore),
        existing.map(TurnTelemetryUi::toCore),
    ).map(CoreTurnTelemetry::toUi)

    fun upsertLiveTurnTelemetry(
        existing: List<TurnTelemetryUi>,
        record: TurnTelemetryUi,
    ): List<TurnTelemetryUi> = coreUpsertLiveTurnTelemetry(
        existing.map(TurnTelemetryUi::toCore),
        record.toCore(),
    ).map(CoreTurnTelemetry::toUi)

    fun mergeTurnTelemetryIntoTimeline(
        items: List<TimelineItem>,
        turns: List<TurnTelemetryUi>,
        isGenerating: Boolean = false,
    ): List<TimelineItem> {
        if (turns.isEmpty() || items.isEmpty()) return items
        val aligned = coreComputeTurnTelemetryBindings(
            slots = items.toCoreSlotSummaries(),
            fetchedTurns = turns.map(TurnTelemetryUi::toCore),
            isGenerating = isGenerating,
        )
        if (aligned.bindings.isEmpty()) return items
        val effectiveUi = aligned.effectiveTurns.map(CoreTurnTelemetry::toUi)
        val updated = items.toMutableList()
        var changed = false
        for (binding in aligned.bindings) {
            val chat = updated.getOrNull(binding.itemIdx) as? TimelineItem.Chat ?: continue
            val rec = effectiveUi.getOrNull(binding.turnIdx) ?: continue
            if (chat.stats?.telemetry == rec) continue
            updated[binding.itemIdx] = attachTelemetryToChat(chat, rec)
            changed = true
        }
        return if (changed) updated else items
    }

    fun applyLiveTurnTelemetry(
        items: List<TimelineItem>,
        record: TurnTelemetryUi,
        isGenerating: Boolean = false,
    ): List<TimelineItem> {
        val targetIdx = coreFindLiveTelemetryTarget(
            slots = items.toCoreSlotSummaries(),
            recordId = record.id,
            recordTurnIndex = record.turnIndex,
            isGenerating = isGenerating,
        ) ?: return items
        val chat = items.getOrNull(targetIdx) as? TimelineItem.Chat ?: return items
        if (chat.stats?.telemetry == record) return items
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

    private fun applyStatsCopy(
        current: List<TimelineItem>,
        updated: MutableList<TimelineItem>,
        cp: uniffi.redstart_core.CoreStatsPreservationCopy,
    ): Boolean {
        val src = current.getOrNull(cp.fromIdx) as? TimelineItem.Chat ?: return false
        val dst = updated.getOrNull(cp.toIdx) as? TimelineItem.Chat ?: return false
        val nextStats = if (cp.copyStats && dst.stats == null) src.stats else dst.stats
        val nextThoughtMs = if (cp.copyThoughtDuration && dst.thoughtDurationMs == null) {
            src.thoughtDurationMs
        } else {
            dst.thoughtDurationMs
        }
        if (nextStats == dst.stats && nextThoughtMs == dst.thoughtDurationMs) return false
        updated[cp.toIdx] = dst.copy(stats = nextStats, thoughtDurationMs = nextThoughtMs)
        return true
    }

    fun preserveChatStatsAcrossSnapshot(
        current: List<TimelineItem>,
        candidate: List<TimelineItem>,
    ): List<TimelineItem> {
        if (current.isEmpty() || candidate.isEmpty()) return candidate
        val copies = coreComputeSnapshotStatsPreservation(
            currentSlots = current.toCoreSlotSummaries(),
            candidateSlots = candidate.toCoreSlotSummaries(),
        )
        if (copies.isEmpty()) return candidate
        val updated = candidate.toMutableList()
        var changed = false
        for (cp in copies) {
            if (applyStatsCopy(current, updated, cp)) changed = true
        }
        return if (changed) updated else candidate
    }
}
