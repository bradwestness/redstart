package cc.westness.redstart

import java.util.Locale
import kotlin.math.roundToInt
import org.json.JSONObject
import uniffi.redstart_core.CoreTurnTelemetry
import uniffi.redstart_core.coreFetchTurnTelemetry
import uniffi.redstart_core.coreParseTurnTelemetry
import uniffi.redstart_core.coreParseTurnTelemetryRecord

data class TurnTelemetryUi(
    val id: Long = 0L,
    val sessionId: String = "",
    val turnIndex: Int = 0,
    val agentId: String? = null,
    val modelId: String? = null,
    val stopReason: String? = null,
    val startedAtMs: Long = 0L,
    val completedAtMs: Long = 0L,
    val ttftMs: Long? = null,
    val durationMs: Long = 0L,
    val thinkingMs: Long = 0L,
    val streamingMs: Long = 0L,
    val toolMs: Long = 0L,
    val toolCount: Int = 0,
    val inputTokens: Long? = null,
    val outputTokens: Long = 0L,
    val thoughtTokens: Long = 0L,
    val cachedReadTokens: Long? = null,
    val cachedWriteTokens: Long? = null,
    val costAmount: Double? = null,
    val costCurrency: String? = null,
    val isEstimated: Boolean = true,
    val activeTpsX10: Long? = null,
    val e2eTpsX10: Long? = null,
    val sparklineTpsX10: List<Long> = emptyList(),
)

private fun CoreTurnTelemetry.toUi(): TurnTelemetryUi = TurnTelemetryUi(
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

/**
 * Thin UniFFI facade, formatter, and timeline merger for `/api/sessions/{session_id}/telemetry`.
 */
object TurnTelemetryApi {
    fun fetchSessionTelemetry(
        wsUrl: String,
        token: String?,
        sessionId: String,
    ): List<TurnTelemetryUi>? =
        coreFetchTurnTelemetry(wsUrl, token, sessionId)?.map(CoreTurnTelemetry::toUi)

    fun parseSessionTelemetryJson(obj: JSONObject): List<TurnTelemetryUi> =
        coreParseTurnTelemetry(obj.toString())?.map(CoreTurnTelemetry::toUi).orEmpty()

    fun parseTurnTelemetryRecord(obj: JSONObject): TurnTelemetryUi? =
        coreParseTurnTelemetryRecord(obj.toString())?.toUi()

    fun completedAssistantTurnIndices(
        items: List<TimelineItem>,
        isGenerating: Boolean = false,
    ): List<Int> = TurnTelemetryAlignment.completedAssistantTurnIndices(items, isGenerating)

    fun mergeTurnTelemetryLists(
        fetched: List<TurnTelemetryUi>,
        existing: List<TurnTelemetryUi>,
    ): List<TurnTelemetryUi> = TurnTelemetryAlignment.mergeTurnTelemetryLists(fetched, existing)

    fun upsertLiveTurnTelemetry(
        existing: List<TurnTelemetryUi>,
        record: TurnTelemetryUi,
    ): List<TurnTelemetryUi> = TurnTelemetryAlignment.upsertLiveTurnTelemetry(existing, record)

    fun mergeTurnTelemetryIntoTimeline(
        items: List<TimelineItem>,
        turns: List<TurnTelemetryUi>,
        isGenerating: Boolean = false,
    ): List<TimelineItem> = TurnTelemetryAlignment.mergeTurnTelemetryIntoTimeline(items, turns, isGenerating)

    fun applyLiveTurnTelemetry(
        items: List<TimelineItem>,
        record: TurnTelemetryUi,
        isGenerating: Boolean = false,
    ): List<TimelineItem> = TurnTelemetryAlignment.applyLiveTurnTelemetry(items, record, isGenerating)

    fun mergeCompletedStatsPreservingTelemetry(
        existing: TurnStats?,
        completed: TurnStats,
    ): TurnStats = TurnTelemetryAlignment.mergeCompletedStatsPreservingTelemetry(existing, completed)

    fun preserveChatStatsAcrossSnapshot(
        current: List<TimelineItem>,
        candidate: List<TimelineItem>,
    ): List<TimelineItem> = TurnTelemetryAlignment.preserveChatStatsAcrossSnapshot(current, candidate)

    fun formatCompactCount(n: Long): String = when {
        n >= 1_000_000L -> String.format(Locale.US, "%.1fM", n / 1_000_000.0)
        n >= 10_000L -> String.format(Locale.US, "%.1fk", n / 1_000.0)
        n >= 1_000L -> String.format(Locale.US, "%.2fk", n / 1_000.0)
        else -> n.toString()
    }

    fun formatDurationMs(ms: Long): String = when {
        ms < 1000L -> "${ms.coerceAtLeast(1L)}ms"
        ms < 60_000L -> {
            val secs = ms / 1000.0
            if (secs < 10.0) String.format(Locale.US, "%.1fs", secs) else "${secs.roundToInt()}s"
        }
        else -> {
            val mins = ms / 60_000L
            val rem = ((ms % 60_000L) / 1000L)
            if (rem > 0L) "${mins}m ${rem}s" else "${mins}m"
        }
    }

    fun formatTps(tpsX10: Long?): String {
        if (tpsX10 == null || tpsX10 <= 0L) return "—"
        val v = tpsX10 / 10.0
        return if (v >= 100.0) "${v.roundToInt()} tok/s" else String.format(Locale.US, "%.1f tok/s", v)
    }

    fun computeCacheHitPct(rec: TurnTelemetryUi): Int? {
        val cached = rec.cachedReadTokens ?: 0L
        val input = rec.inputTokens ?: 0L
        val denom = if (cached > input) cached + input else input
        if (cached <= 0L || denom <= 0L) return null
        return ((cached.toDouble() / denom.toDouble()) * 100.0).roundToInt().coerceIn(0, 100)
    }

    fun formatTurnPillSummary(stats: TurnStats): String {
        val telem = stats.telemetry
        val prefix = if (telem == null || telem.isEstimated) "~" else ""
        val outTokens = (telem?.outputTokens ?: stats.outputTokens.toLong()).coerceAtLeast(1L)
        val outPart = "$prefix${formatCompactCount(outTokens)} out"
        val tps = telem?.activeTpsX10 ?: telem?.e2eTpsX10
        if (tps != null && tps > 0L) {
            return "$outPart · ${formatTps(tps)}"
        }
        val durMs = telem?.durationMs ?: stats.durationMs
        return if (durMs != null && durMs > 0L) {
            "$outPart · ${formatDurationMs(durMs)}"
        } else {
            outPart
        }
    }
}
