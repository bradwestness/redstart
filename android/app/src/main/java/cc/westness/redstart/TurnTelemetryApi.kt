package cc.westness.redstart

import java.util.Locale
import kotlin.math.roundToInt
import org.json.JSONArray
import org.json.JSONObject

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

/**
 * Pure JSON parser, formatter, timeline merger, and HTTP fetcher for
 * `/api/sessions/{session_id}/telemetry`.
 */
object TurnTelemetryApi {
    private const val MAX_SPARKLINE_POINTS = 24
    private const val MAX_TURNS = 200

    fun fetchSessionTelemetry(
        wsUrl: String,
        token: String?,
        sessionId: String,
    ): List<TurnTelemetryUi>? {
        val cleanSid = sessionId.trim()
        if (cleanSid.isEmpty()) return null
        val encoded = ServerUrlResolver.encodePathSegment(cleanSid)
        val obj = WorkspaceClient.getJson(wsUrl, token, "/api/sessions/$encoded/telemetry", "")
            ?: return null
        return parseSessionTelemetryJson(obj)
    }

    fun parseSessionTelemetryJson(obj: JSONObject): List<TurnTelemetryUi> {
        val arr = obj.optJSONArray("turns") ?: return emptyList()
        val out = ArrayList<TurnTelemetryUi>(arr.length().coerceAtMost(MAX_TURNS))
        for (i in 0 until arr.length().coerceAtMost(MAX_TURNS)) {
            val item = arr.optJSONObject(i) ?: continue
            parseTurnTelemetryRecord(item)?.let(out::add)
        }
        return out
    }

    fun parseTurnTelemetryRecord(obj: JSONObject): TurnTelemetryUi? {
        val sessionId = obj.optString("session_id").trim()
        if (sessionId.isEmpty()) return null
        val durationMs = obj.optLong("duration_ms", -1L)
        val outputTokens = obj.optLong("output_tokens", -1L)
        if (durationMs < 0L || outputTokens < 0L) return null
        return TurnTelemetryUi(
            id = obj.optLong("id", 0L),
            sessionId = sessionId,
            turnIndex = obj.optInt("turn_index", 0),
            agentId = obj.optNullableString("agent_id"),
            modelId = obj.optNullableString("model_id"),
            stopReason = obj.optNullableString("stop_reason"),
            startedAtMs = obj.optLong("started_at_ms", 0L),
            completedAtMs = obj.optLong("completed_at_ms", 0L),
            ttftMs = obj.optNullableLong("ttft_ms"),
            durationMs = durationMs.coerceAtLeast(1L),
            thinkingMs = obj.optLong("thinking_ms", 0L).coerceAtLeast(0L),
            streamingMs = obj.optLong("streaming_ms", 0L).coerceAtLeast(0L),
            toolMs = obj.optLong("tool_ms", 0L).coerceAtLeast(0L),
            toolCount = obj.optInt("tool_count", 0).coerceAtLeast(0),
            inputTokens = obj.optNullableLong("input_tokens"),
            outputTokens = outputTokens,
            thoughtTokens = obj.optLong("thought_tokens", 0L).coerceAtLeast(0L),
            cachedReadTokens = obj.optNullableLong("cached_read_tokens"),
            cachedWriteTokens = obj.optNullableLong("cached_write_tokens"),
            costAmount = obj.optNullableDouble("cost_amount"),
            costCurrency = obj.optNullableString("cost_currency"),
            isEstimated = obj.optBoolean("is_estimated", true),
            activeTpsX10 = obj.optNullableLong("active_tps_x10"),
            e2eTpsX10 = obj.optNullableLong("e2e_tps_x10"),
            sparklineTpsX10 = parseSparkline(obj.optJSONArray("sparkline_tps_x10")),
        )
    }

    private fun parseSparkline(arr: JSONArray?): List<Long> {
        if (arr == null || arr.length() == 0) return emptyList()
        val out = ArrayList<Long>(arr.length().coerceAtMost(MAX_SPARKLINE_POINTS))
        for (i in 0 until arr.length().coerceAtMost(MAX_SPARKLINE_POINTS)) {
            val v = arr.optLong(i, -1L)
            if (v >= 0L) out.add(v)
        }
        return out
    }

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

    /**
     * Attaches persisted turn telemetry records onto the matching top-level assistant turns
     * in `items`, anchoring on the rightmost already-matched slot to avoid tail-shifting or
     * clobbering across partial caches and ahead-of-snapshot fetches.
     */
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

private fun JSONObject.optNullableString(key: String): String? {
    if (isNull(key)) return null
    val raw = optString(key, "").trim()
    return raw.ifEmpty { null }
}

private fun JSONObject.optNullableLong(key: String): Long? {
    if (isNull(key) || !has(key)) return null
    val v = optLong(key, Long.MIN_VALUE)
    return if (v == Long.MIN_VALUE) null else v
}

private fun JSONObject.optNullableDouble(key: String): Double? {
    if (isNull(key) || !has(key)) return null
    val v = optDouble(key, Double.NaN)
    return if (v.isFinite()) v else null
}
