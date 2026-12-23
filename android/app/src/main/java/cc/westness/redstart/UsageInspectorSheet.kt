package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Compress
import androidx.compose.material.icons.filled.DataUsage
import androidx.compose.material.icons.filled.Download
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.LocalRedstartTokens
import cc.westness.redstart.ui.theme.RedstartTokens
import uniffi.redstart_core.RedstartEvent
import java.text.NumberFormat
import java.time.Instant
import java.util.Locale

data class SessionUsageUi(
    val usedTokens: ULong? = null,
    val maxTokens: ULong? = null,
    val inputTokens: ULong? = null,
    val outputTokens: ULong? = null,
    val thoughtTokens: ULong? = null,
    val cachedReadTokens: ULong? = null,
    val cachedWriteTokens: ULong? = null,
    val costAmount: Double? = null,
    val costCurrency: String? = null,
    val rateLimitLabel: String? = null,
    val rateLimitStatus: String? = null,
    val rateLimitUtilization: Double? = null,
    val rateLimitResetsAt: String? = null,
) {
    fun merge(event: RedstartEvent.UsageUpdated): SessionUsageUi =
        mergeTokens(event).mergeRateLimit(event)

    private fun mergeTokens(event: RedstartEvent.UsageUpdated): SessionUsageUi {
        val hasNewUsed = event.usedTokens > 0u || event.maxTokens > 0u
        return copy(
            usedTokens = if (hasNewUsed) event.usedTokens else usedTokens,
            maxTokens = event.maxTokens.takeIf { it > 0u } ?: maxTokens,
            inputTokens = event.inputTokens ?: inputTokens,
            outputTokens = event.outputTokens ?: outputTokens,
            thoughtTokens = event.thoughtTokens ?: thoughtTokens,
            cachedReadTokens = event.cachedReadTokens ?: cachedReadTokens,
            cachedWriteTokens = event.cachedWriteTokens ?: cachedWriteTokens,
        )
    }

    private fun mergeRateLimit(event: RedstartEvent.UsageUpdated): SessionUsageUi = copy(
        costAmount = event.costAmount ?: costAmount,
        costCurrency = event.costCurrency ?: costCurrency,
        rateLimitLabel = event.rateLimitLabel ?: rateLimitLabel,
        rateLimitStatus = event.rateLimitStatus ?: rateLimitStatus,
        rateLimitUtilization = event.rateLimitUtilization ?: rateLimitUtilization,
        rateLimitResetsAt = event.rateLimitResetsAt ?: rateLimitResetsAt,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun UsageInspectorBottomSheet(
    usage: SessionUsageUi,
    activeAgentId: String? = null,
    hasMultipleAgents: Boolean = false,
    onFetchQuota: (suspend (String?, Boolean) -> AgentQuotaSnapshotUi?)? = null,
    onExportTranscript: (() -> Unit)? = null,
    onCompactContext: (() -> Unit)? = null,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(start = 20.dp, end = 20.dp, bottom = 28.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Default.DataUsage,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(20.dp),
                )
                Text(
                    text = "Context & Usage",
                    style = MaterialTheme.typography.titleMedium,
                )
            }

            val hasSessionUsage = usage.usedTokens != null ||
                usage.rateLimitUtilization != null ||
                usage.rateLimitStatus != null ||
                usage.rateLimitResetsAt != null
            if (hasSessionUsage) {
                ContextWindowMeterCard(usage)
                UsageBreakdownGrid(usage)
            } else {
                Text(
                    text = "No session token telemetry reported yet.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            if (usage.rateLimitUtilization != null || usage.rateLimitStatus != null || usage.rateLimitResetsAt != null) {
                HorizontalDivider()
                RateLimitWindowCard(usage)
            }
            if (onFetchQuota != null) {
                HorizontalDivider()
                AccountQuotaPanel(
                    activeAgentId = activeAgentId,
                    hasMultipleAgents = hasMultipleAgents,
                    onFetchQuota = onFetchQuota,
                )
            }
            if (onExportTranscript != null || onCompactContext != null) {
                HorizontalDivider()
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (onExportTranscript != null) {
                        OutlinedButton(
                            onClick = {
                                onDismiss()
                                onExportTranscript()
                            },
                            modifier = Modifier.weight(1f),
                        ) {
                            Icon(
                                imageVector = Icons.Default.Download,
                                contentDescription = null,
                                modifier = Modifier.size(16.dp),
                            )
                            Text(text = "Export", modifier = Modifier.padding(start = 8.dp))
                        }
                    }
                    if (onCompactContext != null) {
                        OutlinedButton(
                            onClick = {
                                onDismiss()
                                onCompactContext()
                            },
                            modifier = Modifier.weight(1f),
                        ) {
                            Icon(
                                imageVector = Icons.Default.Compress,
                                contentDescription = null,
                                modifier = Modifier.size(16.dp),
                            )
                            Text(text = "Compact", modifier = Modifier.padding(start = 8.dp))
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ContextWindowMeterCard(usage: SessionUsageUi) {
    val used = usage.usedTokens ?: return
    val max = usage.maxTokens?.takeIf { it > 0u }
    val numFmt = NumberFormat.getIntegerInstance(Locale.US)
    val pct = if (max != null) ((used.toDouble() / max.toDouble()) * 100.0).toInt().coerceIn(0, 100) else 0
    val tokens = LocalRedstartTokens.current
    val barTint = when {
        pct >= 95 -> tokens.errText
        pct >= 90 -> tokens.cautionText
        pct >= 75 -> tokens.warnText
        else -> MaterialTheme.colorScheme.primary
    }

    Surface(
        shape = MaterialTheme.shapes.medium,
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = if (max != null) {
                        "${numFmt.format(used.toLong())} / ${numFmt.format(max.toLong())}"
                    } else {
                        "${numFmt.format(used.toLong())} tokens"
                    },
                    style = MaterialTheme.typography.bodyMedium.copy(
                        fontFamily = FontFamily.Monospace,
                        fontWeight = FontWeight.SemiBold,
                    ),
                )
                if (max != null) {
                    val rem = if (max > used) max - used else 0u
                    Text(
                        text = "$pct% · ${formatCompactTokens(rem)} left",
                        style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                        color = barTint,
                    )
                }
            }
            if (max != null) {
                SegmentedContextBar(usage = usage, max = max, primaryTint = barTint)
            }
        }
    }
}

@Composable
private fun SegmentedContextBar(
    usage: SessionUsageUi,
    max: ULong,
    primaryTint: Color,
) {
    val maxD = max.toDouble().coerceAtLeast(1.0)
    val cached = (usage.cachedReadTokens ?: 0u).toDouble()
    val inp = (usage.inputTokens ?: 0u).toDouble()
    val uncached = (inp - cached).coerceAtLeast(0.0)
    val thought = (usage.thoughtTokens ?: 0u).toDouble()
    val out = (usage.outputTokens ?: 0u).toDouble()
    val hasBreakdown = usage.inputTokens != null || usage.outputTokens != null || usage.thoughtTokens != null

    val tokens = LocalRedstartTokens.current
    val segments = if (hasBreakdown) {
        listOf(
            (cached / maxD).toFloat() to tokens.infoText,
            (uncached / maxD).toFloat() to primaryTint,
            (thought / maxD).toFloat() to tokens.purpleText,
            (out / maxD).toFloat() to tokens.okText,
        ).filter { it.first > 0.001f }
    } else {
        val ratio = ((usage.usedTokens ?: 0u).toDouble() / maxD).toFloat().coerceIn(0f, 1f)
        if (ratio > 0f) listOf(ratio.coerceAtLeast(0.015f) to primaryTint) else emptyList()
    }
    val usedSum = segments.sumOf { it.first.toDouble() }.toFloat().coerceIn(0f, 1f)
    val freeRatio = (1f - usedSum).coerceAtLeast(0f)

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(8.dp)
            .clip(RoundedCornerShape(999.dp))
            .background(MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.35f)),
    ) {
        segments.forEach { (weight, color) ->
            Box(
                modifier = Modifier
                    .weight(weight)
                    .fillMaxHeight()
                    .background(color),
            )
        }
        if (freeRatio > 0.001f) {
            Box(modifier = Modifier.weight(freeRatio).fillMaxHeight())
        }
    }
}

private data class UsageTileData(
    val label: String,
    val value: String,
    val subtitle: String? = null,
    val accent: Color? = null,
)

private fun buildUsageTiles(usage: SessionUsageUi, tokens: RedstartTokens): List<UsageTileData> {
    val numFmt = NumberFormat.getIntegerInstance(Locale.US)
    val tiles = mutableListOf<UsageTileData>()
    usage.inputTokens?.let { inp ->
        tiles += UsageTileData("Input", numFmt.format(inp.toLong()), formatCacheHitSubtitle(inp, usage.cachedReadTokens))
    }
    usage.outputTokens?.let { out ->
        tiles += UsageTileData("Output", numFmt.format(out.toLong()), accent = tokens.okText)
    }
    usage.thoughtTokens?.let { th ->
        tiles += UsageTileData("Thinking", numFmt.format(th.toLong()), accent = tokens.purpleText)
    }
    buildCostOrRemainingTile(usage, numFmt)?.let { tiles += it }
    return tiles
}

private fun formatCacheHitSubtitle(input: ULong, cachedRead: ULong?): String? {
    val cached = cachedRead ?: return null
    if (input == 0uL || cached == 0uL) return null
    val pct = ((cached.toDouble() / input.toDouble()) * 100.0).toInt().coerceIn(0, 100)
    return "$pct% cached (${formatCompactTokens(cached)})"
}

private fun buildCostOrRemainingTile(usage: SessionUsageUi, numFmt: NumberFormat): UsageTileData? {
    val costAmt = usage.costAmount?.takeIf { it.isFinite() && it >= 0.0 }
    if (costAmt != null) {
        val cur = (usage.costCurrency?.takeIf { it.isNotBlank() } ?: "USD").uppercase()
        val fmt = if (costAmt >= 0.01) String.format("%.2f", costAmt) else String.format("%.4f", costAmt)
        return UsageTileData("Session Cost", if (cur == "USD") "\$$fmt" else "$fmt $cur")
    }
    val used = usage.usedTokens ?: return null
    val max = usage.maxTokens?.takeIf { it > 0u } ?: return null
    val rem = if (max > used) max - used else 0u
    return UsageTileData("Remaining", numFmt.format(rem.toLong()), "tokens left")
}

@Composable
private fun UsageBreakdownGrid(usage: SessionUsageUi) {
    val tiles = buildUsageTiles(usage, LocalRedstartTokens.current)
    if (tiles.isEmpty()) return

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        tiles.chunked(2).forEach { rowTiles ->
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                rowTiles.forEach { tile -> UsageMetricTile(tile = tile, modifier = Modifier.weight(1f)) }
                if (rowTiles.size == 1) Box(modifier = Modifier.weight(1f))
            }
        }
    }
}

@Composable
private fun UsageMetricTile(tile: UsageTileData, modifier: Modifier = Modifier) {
    Surface(
        shape = MaterialTheme.shapes.small,
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.38f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = modifier,
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                text = tile.label.uppercase(),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Text(
                text = tile.value,
                style = MaterialTheme.typography.titleSmall.copy(fontFamily = FontFamily.Monospace),
                color = tile.accent ?: MaterialTheme.colorScheme.onSurface,
            )
            tile.subtitle?.let { sub ->
                Text(
                    text = sub,
                    style = MaterialTheme.typography.labelSmall,
                    color = LocalRedstartTokens.current.infoText,
                )
            }
        }
    }
}

@Composable
private fun RateLimitWindowCard(usage: SessionUsageUi) {
    val label = formatRateLimitWindowLabel(usage.rateLimitLabel)
    val pct = usage.rateLimitUtilization?.let { (it * 100.0).toInt().coerceIn(0, 100) }
    val tokens = LocalRedstartTokens.current
    val tint = when {
        pct == null -> MaterialTheme.colorScheme.primary
        pct >= 95 -> tokens.errText
        pct >= 85 -> tokens.cautionText
        pct >= 70 -> tokens.warnText
        else -> tokens.okText
    }
    val resetCountdown = usage.rateLimitResetsAt?.let(::formatResetCountdown)
    val rightText = buildList {
        if (pct != null) add("$pct% used · ${100 - pct}% left")
        else usage.rateLimitStatus?.let { add(it) }
        if (!resetCountdown.isNullOrBlank()) add("resets $resetCountdown")
    }.joinToString(" · ")

    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = label.uppercase(),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Text(
                text = rightText,
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                color = tint,
            )
        }
        if (pct != null) {
            val usedFrac = (pct / 100f).coerceIn(0f, 1f)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(7.dp)
                    .clip(RoundedCornerShape(999.dp))
                    .background(MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.35f)),
            ) {
                if (usedFrac > 0.001f) {
                    Box(modifier = Modifier.weight(usedFrac).fillMaxHeight().background(tint))
                }
                if (1f - usedFrac > 0.001f) {
                    Box(modifier = Modifier.weight(1f - usedFrac).fillMaxHeight())
                }
            }
        }
    }
}

internal fun formatCompactTokens(v: ULong): String = when {
    v >= 1_000_000u -> String.format("%.1fM", v.toDouble() / 1_000_000.0)
    v >= 1_000u -> "${v / 1_000u}k"
    else -> v.toString()
}

private fun formatRateLimitWindowLabel(raw: String?): String = when (val s = raw?.trim().orEmpty()) {
    "" -> "Quota window"
    "five_hour" -> "5-hour window"
    "seven_day" -> "7-day window"
    else -> s.replace('_', ' ')
}

internal fun formatResetCountdown(raw: String): String {
    val targetEpochMs = raw.trim().toLongOrNull()?.let { n ->
        if (n > 1_000_000_000_000L) n else n * 1000L
    } ?: runCatching { Instant.parse(raw.trim()).toEpochMilli() }.getOrNull() ?: return raw
    val diffSecs = ((targetEpochMs - System.currentTimeMillis()) / 1000L).coerceAtLeast(0L)
    if (diffSecs < 60L) return "in <1m"
    val mins = diffSecs / 60L
    val hrs = mins / 60L
    val remMins = mins % 60L
    return if (hrs >= 24L) {
        "in ${hrs / 24L}d ${hrs % 24L}h"
    } else if (hrs > 0L) {
        "in ${hrs}h ${remMins}m"
    } else {
        "in ${mins}m"
    }
}
