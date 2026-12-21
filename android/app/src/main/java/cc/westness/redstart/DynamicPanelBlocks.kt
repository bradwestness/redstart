package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.OpenInNew
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material3.Checkbox
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import uniffi.redstart_core.CorePanelBlock
import uniffi.redstart_core.CorePanelChecklistItem
import uniffi.redstart_core.CorePanelKeyValue
import uniffi.redstart_core.CorePanelMetric
import uniffi.redstart_core.CoreSparklinePoint

private val ToneOkColor = Color(0xFF22C55E)
private val ToneWarnColor = Color(0xFFF59E0B)
private val ToneErrorColor = Color(0xFFEF4444)
private val ToneInfoColor = Color(0xFF38BDF8)

@Composable
internal fun panelToneAccent(tone: String): Color = when (tone) {
    "ok" -> ToneOkColor
    "warn" -> ToneWarnColor
    "error" -> ToneErrorColor
    "info" -> ToneInfoColor
    else -> MaterialTheme.colorScheme.primary
}

@Composable
internal fun panelToneBorder(tone: String): Color = when (tone) {
    "ok" -> ToneOkColor.copy(alpha = 0.45f)
    "warn" -> ToneWarnColor.copy(alpha = 0.5f)
    "error" -> ToneErrorColor.copy(alpha = 0.5f)
    "info" -> ToneInfoColor.copy(alpha = 0.45f)
    else -> MaterialTheme.colorScheme.outlineVariant
}

@Composable
internal fun DynamicPanelBlockView(
    block: CorePanelBlock,
    onCopyText: (String) -> Unit,
    onToggleChecklist: (checklistId: String, itemId: String, checked: Boolean) -> Unit,
    onTriggerAction: (actionId: String, value: String?, confirmPrompt: String?) -> Unit,
    onOpenFile: (String) -> Unit,
) {
    when (block) {
        is CorePanelBlock.Metrics -> PanelMetricsBlock(block.title, block.items)
        is CorePanelBlock.KeyValues -> PanelKeyValuesBlock(block.title, block.items, onCopyText)
        is CorePanelBlock.Table -> PanelTableBlock(block.title, block.columns, block.rows)
        is CorePanelBlock.Checklist -> PanelChecklistBlock(block.id, block.title, block.items, onToggleChecklist)
        is CorePanelBlock.Text -> PanelTextCallout(block.title, block.body, block.tone)
        is CorePanelBlock.Code -> PanelCodeBlock(
            title = block.title,
            language = block.language,
            content = block.content,
            filePath = block.filePath,
            onCopyText = onCopyText,
            onOpenFile = onOpenFile,
        )
        is CorePanelBlock.Mermaid -> PanelCodeBlock(
            title = block.title ?: "Mermaid Diagram",
            language = "mermaid",
            content = block.diagram,
            filePath = null,
            onCopyText = onCopyText,
            onOpenFile = onOpenFile,
        )
        is CorePanelBlock.Actions -> PanelActionsBlock(block.title, block.items, onTriggerAction)
    }
}

@Composable
internal fun BlockSectionTitle(title: String?) {
    title?.takeIf { it.isNotBlank() }?.let { t ->
        Text(
            text = t.uppercase(),
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun PanelMetricsBlock(title: String?, items: List<CorePanelMetric>) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        BlockSectionTitle(title)
        items.chunked(2).forEach { pair ->
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                pair.forEach { metric ->
                    PanelMetricCard(metric = metric, modifier = Modifier.weight(1f))
                }
                if (pair.size == 1) Spacer(Modifier.weight(1f))
            }
        }
    }
}

@Composable
private fun PanelMetricCard(metric: CorePanelMetric, modifier: Modifier = Modifier) {
    val accent = panelToneAccent(metric.tone)
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, panelToneBorder(metric.tone)),
        modifier = modifier,
    ) {
        Column(modifier = Modifier.padding(8.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                text = metric.label,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Text(
                text = metric.value,
                style = MaterialTheme.typography.titleMedium.copy(
                    fontFamily = FontFamily.Monospace,
                    fontWeight = FontWeight.Bold,
                ),
                color = if (metric.tone == "neutral") MaterialTheme.colorScheme.onSurface else accent,
            )
            metric.delta?.takeIf { it.isNotBlank() }?.let { delta ->
                Text(
                    text = delta,
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (metric.sparklinePoints.size >= 2) {
                PanelSparklineCanvas(points = metric.sparklinePoints, color = accent)
            }
        }
    }
}

@Composable
private fun PanelSparklineCanvas(points: List<CoreSparklinePoint>, color: Color) {
    Canvas(modifier = Modifier.fillMaxWidth().height(22.dp).padding(top = 2.dp)) {
        val pad = 2.dp.toPx()
        val w = (size.width - pad * 2f).coerceAtLeast(1f)
        val h = (size.height - pad * 2f).coerceAtLeast(1f)
        val path = Path()
        points.forEachIndexed { idx, pt ->
            val x = pad + pt.x.toFloat() * w
            val y = (size.height - pad) - pt.y.toFloat() * h
            if (idx == 0) path.moveTo(x, y) else path.lineTo(x, y)
        }
        drawPath(
            path = path,
            color = color,
            style = Stroke(width = 1.75.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round),
        )
        points.lastOrNull()?.let { last ->
            drawCircle(
                color = color,
                radius = 2.2.dp.toPx(),
                center = Offset(pad + last.x.toFloat() * w, (size.height - pad) - last.y.toFloat() * h),
            )
        }
    }
}

@Composable
private fun PanelKeyValuesBlock(
    title: String?,
    items: List<CorePanelKeyValue>,
    onCopyText: (String) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        BlockSectionTitle(title)
        items.forEach { kv ->
            Surface(
                shape = RoundedCornerShape(8.dp),
                color = MaterialTheme.colorScheme.surface,
                border = BorderStroke(1.dp, panelToneBorder(kv.tone)),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(modifier = Modifier.padding(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            text = kv.key,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text(
                                text = kv.value,
                                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            )
                            if (kv.copyable) {
                                IconButton(
                                    onClick = { onCopyText(kv.value) },
                                    modifier = Modifier.size(26.dp),
                                ) {
                                    Icon(
                                        imageVector = Icons.Default.ContentCopy,
                                        contentDescription = "Copy ${kv.key}",
                                        modifier = Modifier.size(14.dp),
                                    )
                                }
                            }
                        }
                    }
                    kv.progressPct?.let { pct ->
                        LinearProgressIndicator(
                            progress = { (pct.toInt().coerceIn(0, 100)) / 100f },
                            modifier = Modifier.fillMaxWidth().height(5.dp),
                            color = panelToneAccent(kv.tone),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun PanelTableBlock(title: String?, columns: List<String>, rows: List<List<String>>) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        BlockSectionTitle(title)
        Surface(
            shape = RoundedCornerShape(8.dp),
            color = MaterialTheme.colorScheme.surface,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(modifier = Modifier.horizontalScroll(rememberScrollState()).padding(8.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    columns.forEach { col ->
                        Text(
                            text = col,
                            style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.SemiBold),
                            modifier = Modifier.width(110.dp),
                        )
                    }
                }
                HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))
                if (rows.isEmpty()) {
                    Text(
                        text = "No rows",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    rows.forEach { row ->
                        Row(
                            modifier = Modifier.padding(vertical = 3.dp),
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            row.forEach { cell ->
                                Text(
                                    text = cell,
                                    style = MaterialTheme.typography.bodySmall,
                                    modifier = Modifier.width(110.dp),
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun PanelChecklistBlock(
    checklistId: String,
    title: String?,
    items: List<CorePanelChecklistItem>,
    onToggleChecklist: (checklistId: String, itemId: String, checked: Boolean) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        BlockSectionTitle(title)
        items.forEach { item ->
            Surface(
                shape = RoundedCornerShape(8.dp),
                color = MaterialTheme.colorScheme.surface,
                border = BorderStroke(1.dp, panelToneBorder(item.tone)),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 6.dp, vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Checkbox(
                        checked = item.checked,
                        onCheckedChange = { next -> onToggleChecklist(checklistId, item.id, next) },
                    )
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = item.label,
                            style = MaterialTheme.typography.bodySmall.copy(
                                textDecoration = if (item.checked) TextDecoration.LineThrough else TextDecoration.None,
                            ),
                            color = if (item.checked) {
                                MaterialTheme.colorScheme.onSurfaceVariant
                            } else {
                                MaterialTheme.colorScheme.onSurface
                            },
                        )
                        item.detail?.takeIf { it.isNotBlank() }?.let { detail ->
                            Text(
                                text = detail,
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun PanelTextCallout(title: String?, body: String, tone: String) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        BlockSectionTitle(title)
        Surface(
            shape = RoundedCornerShape(8.dp),
            color = MaterialTheme.colorScheme.surface,
            border = BorderStroke(1.dp, panelToneBorder(tone)),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(
                text = body,
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.padding(10.dp),
            )
        }
    }
}

@Composable
private fun PanelCodeBlock(
    title: String?,
    language: String?,
    content: String,
    filePath: String?,
    onCopyText: (String) -> Unit,
    onOpenFile: (String) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                BlockSectionTitle(title)
                language?.takeIf { it.isNotBlank() }?.let { lang ->
                    Text(
                        text = lang,
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                filePath?.takeIf { it.isNotBlank() }?.let { path ->
                    IconButton(onClick = { onOpenFile(path) }, modifier = Modifier.size(28.dp)) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Filled.OpenInNew,
                            contentDescription = "Open $path",
                            modifier = Modifier.size(15.dp),
                        )
                    }
                }
                IconButton(onClick = { onCopyText(content) }, modifier = Modifier.size(28.dp)) {
                    Icon(
                        imageVector = Icons.Default.ContentCopy,
                        contentDescription = "Copy code",
                        modifier = Modifier.size(15.dp),
                    )
                }
            }
        }
        Surface(
            shape = RoundedCornerShape(8.dp),
            color = MaterialTheme.colorScheme.surface,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(
                text = content,
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                modifier = Modifier.horizontalScroll(rememberScrollState()).padding(10.dp),
            )
        }
    }
}
