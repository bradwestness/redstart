package cc.westness.redstart

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Speed
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.util.Locale

private val PhasePrefillColor = Color(0xFF64748B)
private val PhaseThinkingColor = Color(0xFFF59E0B)
private val PhaseDecodeColor = Color(0xFF38BDF8)
private val PhaseToolsColor = Color(0xFFA855F7)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun TurnTelemetrySheet(
    stats: TurnStats,
    onDismiss: () -> Unit,
) {
    @Suppress("DEPRECATION")
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val rec = stats.telemetry ?: TurnTelemetryUi(
        durationMs = stats.durationMs ?: 0L,
        outputTokens = stats.outputTokens.toLong().coerceAtLeast(1L),
        thoughtTokens = stats.thoughtTokens.toLong().coerceAtLeast(0L),
        toolCount = stats.toolCalls,
        stopReason = stats.stopReason,
        isEstimated = true,
    )

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = MaterialTheme.colorScheme.surface,
        shape = RoundedCornerShape(topStart = 12.dp, topEnd = 12.dp),
    ) {
        TurnTelemetrySheetContent(rec = rec, onDismiss = onDismiss)
    }
}

@Composable
internal fun TurnTelemetrySheetContent(
    rec: TurnTelemetryUi,
    onDismiss: () -> Unit,
) {
    val modelLabel = rec.modelId ?: rec.agentId ?: "Agent turn"
    val sourceBadge = if (rec.isEstimated) "Estimated" else "Exact ACP"
    val cacheHit = TurnTelemetryApi.computeCacheHitPct(rec)
    val kpi4Label = if (cacheHit != null) "CACHE HIT" else "END-TO-END"
    val kpi4Value = if (cacheHit != null) "$cacheHit%" else TurnTelemetryApi.formatTps(rec.e2eTpsX10)

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp)
            .padding(bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.weight(1f),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Speed,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = modelLabel,
                    style = MaterialTheme.typography.titleSmall.copy(
                        fontFamily = FontFamily.Monospace,
                        fontWeight = FontWeight.SemiBold,
                    ),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Surface(
                    color = if (rec.isEstimated) {
                        MaterialTheme.colorScheme.surfaceVariant
                    } else {
                        MaterialTheme.colorScheme.primary.copy(alpha = 0.16f)
                    },
                    shape = RoundedCornerShape(4.dp),
                ) {
                    Text(
                        text = sourceBadge,
                        style = MaterialTheme.typography.labelSmall,
                        color = if (rec.isEstimated) {
                            MaterialTheme.colorScheme.onSurfaceVariant
                        } else {
                            MaterialTheme.colorScheme.primary
                        },
                        modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                    )
                }
            }
            IconButton(onClick = onDismiss, modifier = Modifier.size(32.dp)) {
                Icon(
                    imageVector = Icons.Rounded.Close,
                    contentDescription = "Close telemetry",
                    modifier = Modifier.size(18.dp),
                )
            }
        }

        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                TelemetryKpiTile(
                    label = "DECODE",
                    value = TurnTelemetryApi.formatTps(rec.activeTpsX10),
                    modifier = Modifier.weight(1f),
                )
                TelemetryKpiTile(
                    label = "TTFT",
                    value = rec.ttftMs?.let(TurnTelemetryApi::formatDurationMs) ?: "—",
                    modifier = Modifier.weight(1f),
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                TelemetryKpiTile(
                    label = "DURATION",
                    value = if (rec.durationMs > 0L) {
                        TurnTelemetryApi.formatDurationMs(rec.durationMs)
                    } else {
                        "—"
                    },
                    modifier = Modifier.weight(1f),
                )
                TelemetryKpiTile(
                    label = kpi4Label,
                    value = kpi4Value,
                    modifier = Modifier.weight(1f),
                )
            }
        }

        if (rec.durationMs > 0L) {
            TelemetryPhaseBreakdownSection(rec = rec)
        }

        if (rec.sparklineTpsX10.size >= 2) {
            TelemetrySparklineSection(points = rec.sparklineTpsX10)
        }

        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        TelemetryTokenBreakdownGrid(rec = rec)
    }
}

@Composable
private fun TelemetryKpiTile(label: String, value: String, modifier: Modifier = Modifier) {
    Column(
        modifier = modifier
            .clip(RoundedCornerShape(6.dp))
            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f))
            .border(1.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(6.dp))
            .padding(horizontal = 10.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Text(
            text = value,
            style = MaterialTheme.typography.titleSmall.copy(
                fontFamily = FontFamily.Monospace,
                fontWeight = FontWeight.SemiBold,
            ),
            color = MaterialTheme.colorScheme.onSurface,
        )
    }
}

private data class PhaseSegment(val label: String, val ms: Long, val color: Color)

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun TelemetryPhaseBreakdownSection(rec: TurnTelemetryUi) {
    val activeSum = rec.thinkingMs + rec.streamingMs + rec.toolMs
    val prefillMs = rec.ttftMs?.coerceAtMost((rec.durationMs - activeSum).coerceAtLeast(0L))
        ?: (rec.durationMs - activeSum).coerceAtLeast(0L)
    val segs = listOf(
        PhaseSegment("Prefill", prefillMs, PhasePrefillColor),
        PhaseSegment("Thinking", rec.thinkingMs, PhaseThinkingColor),
        PhaseSegment("Decode", rec.streamingMs, PhaseDecodeColor),
        PhaseSegment("Tools", rec.toolMs, PhaseToolsColor),
    ).filter { it.ms > 0L }
    if (segs.isEmpty()) return

    val total = segs.sumOf { it.ms }.coerceAtLeast(1L).toFloat()
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
            text = "PHASE BREAKDOWN",
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(8.dp)
                .clip(RoundedCornerShape(4.dp))
                .background(MaterialTheme.colorScheme.surfaceVariant),
            horizontalArrangement = Arrangement.spacedBy(1.dp),
        ) {
            segs.forEach { seg ->
                val weight = (seg.ms.toFloat() / total).coerceAtLeast(0.03f)
                Box(
                    modifier = Modifier
                        .weight(weight)
                        .fillMaxHeight()
                        .background(seg.color),
                )
            }
        }
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            segs.forEach { seg ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Box(
                        modifier = Modifier
                            .size(8.dp)
                            .clip(RoundedCornerShape(2.dp))
                            .background(seg.color),
                    )
                    Spacer(Modifier.width(4.dp))
                    Text(
                        text = "${seg.label} ${TurnTelemetryApi.formatDurationMs(seg.ms)}",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }
}

@Composable
private fun TelemetrySparklineSection(points: List<Long>) {
    val peak = points.maxOrNull() ?: 0L
    val accent = MaterialTheme.colorScheme.primary
    val fill = accent.copy(alpha = 0.18f)

    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = "THROUGHPUT",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Text(
                text = "peak ${TurnTelemetryApi.formatTps(peak)}",
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Canvas(
            modifier = Modifier
                .fillMaxWidth()
                .height(52.dp)
                .clip(RoundedCornerShape(6.dp))
                .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f))
                .border(1.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(6.dp))
                .padding(horizontal = 4.dp, vertical = 6.dp),
        ) {
            val maxVal = peak.coerceAtLeast(10L).toFloat()
            val w = size.width
            val h = size.height
            val stepX = w / (points.size - 1).coerceAtLeast(1)
            val linePath = Path()
            val fillPath = Path()
            points.forEachIndexed { idx, value ->
                val x = idx * stepX
                val y = h - (value.toFloat() / maxVal) * h
                if (idx == 0) {
                    linePath.moveTo(x, y)
                    fillPath.moveTo(0f, h)
                    fillPath.lineTo(x, y)
                } else {
                    linePath.lineTo(x, y)
                    fillPath.lineTo(x, y)
                }
            }
            fillPath.lineTo(w, h)
            fillPath.close()
            drawPath(path = fillPath, color = fill)
            drawPath(
                path = linePath,
                color = accent,
                style = Stroke(width = 2.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round),
            )
            val lastY = h - (points.last().toFloat() / maxVal) * h
            drawCircle(color = accent, radius = 2.5.dp.toPx(), center = Offset(w, lastY))
        }
    }
}

@Composable
private fun TelemetryTokenBreakdownGrid(rec: TurnTelemetryUi) {
    val prefix = if (rec.isEstimated) "~" else ""
    val rows = buildList {
        rec.inputTokens?.let { add("Input" to TurnTelemetryApi.formatCompactCount(it)) }
        rec.cachedReadTokens?.takeIf { it > 0L }?.let {
            add("Cache read" to TurnTelemetryApi.formatCompactCount(it))
        }
        rec.cachedWriteTokens?.takeIf { it > 0L }?.let {
            add("Cache write" to TurnTelemetryApi.formatCompactCount(it))
        }
        if (rec.thoughtTokens > 0L) {
            add("Thought" to "$prefix${TurnTelemetryApi.formatCompactCount(rec.thoughtTokens)}")
        }
        add("Output" to "$prefix${TurnTelemetryApi.formatCompactCount(rec.outputTokens)}")
        if (rec.toolCount > 0) add("Tool calls" to rec.toolCount.toString())
        rec.costAmount?.takeIf { it > 0.0 }?.let { amt ->
            val cur = if (rec.costCurrency.isNullOrBlank() || rec.costCurrency == "USD") {
                "$"
            } else {
                "${rec.costCurrency} "
            }
            add("Turn cost" to "$cur${String.format(Locale.US, "%.4f", amt)}")
        }
    }

    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        rows.chunked(2).forEach { pair ->
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                pair.forEach { (k, v) ->
                    Row(
                        modifier = Modifier.weight(1f),
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            text = k,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Text(
                            text = v,
                            style = MaterialTheme.typography.bodySmall.copy(
                                fontFamily = FontFamily.Monospace,
                                fontWeight = FontWeight.SemiBold,
                            ),
                            color = MaterialTheme.colorScheme.onSurface,
                        )
                    }
                }
                if (pair.size == 1) Spacer(Modifier.weight(1f))
            }
        }
    }
}
