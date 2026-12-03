package cc.westness.redstart

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.RadioButtonUnchecked
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.PlanStep

@Composable
fun PlanTrackerBanner(steps: List<PlanStep>) {
    if (steps.isEmpty()) return
    var expanded by remember { mutableStateOf(false) }
    val completed = steps.count { it.status == "completed" }

    Surface(
        color = MaterialTheme.colorScheme.surfaceVariant,
        shape = MaterialTheme.shapes.medium,
        modifier = Modifier
            .fillMaxWidth()
            .clickable { expanded = !expanded },
    ) {
        Column(modifier = Modifier.padding(10.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = "Plan: $completed / ${steps.size} steps",
                    style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.primary,
                )
                Icon(
                    imageVector = if (expanded) Icons.Default.KeyboardArrowUp else Icons.Default.KeyboardArrowDown,
                    contentDescription = if (expanded) "Collapse plan" else "Expand plan",
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(18.dp),
                )
            }
            if (expanded) {
                steps.forEach { step ->
                    val (icon, tint) = when (step.status) {
                        "completed" -> Icons.Default.Check to Color(0xFF4ADE80)
                        "in_progress" -> Icons.AutoMirrored.Filled.KeyboardArrowRight to MaterialTheme.colorScheme.primary
                        else -> Icons.Default.RadioButtonUnchecked to MaterialTheme.colorScheme.onSurfaceVariant
                    }
                    Row(
                        modifier = Modifier.padding(top = 6.dp),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(
                            imageVector = icon,
                            contentDescription = null,
                            tint = tint,
                            modifier = Modifier.size(14.dp),
                        )
                        Text(
                            text = step.content,
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        )
                    }
                }
            }
        }
    }
}

@Composable
fun ChatMessageCard(
    item: TimelineItem.Chat,
    isLive: Boolean = false,
    isSpeakingThis: Boolean = false,
    onToggleSpeak: (() -> Unit)? = null,
) {
    if (item.sender == "You") {
        // TUI-style user prompt row with flame-orange ❯ prompt chevron
        Surface(
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.65f),
            shape = MaterialTheme.shapes.small,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 8.dp, end = 12.dp, top = 10.dp, bottom = 10.dp),
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                verticalAlignment = Alignment.Top,
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Filled.KeyboardArrowRight,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(20.dp),
                )
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = item.body,
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    if (item.imageCount > 0) {
                        Row(
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(
                                imageVector = Icons.Default.Image,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.primary,
                                modifier = Modifier.size(14.dp),
                            )
                            Text(
                                text = if (item.imageCount == 1) "1 image attached" else "${item.imageCount} images attached",
                                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                color = MaterialTheme.colorScheme.primary,
                            )
                        }
                    }
                }
            }
        }
        return
    }

    // Full-width TUI agent output stream with collapsible Thinking trace, rendered Markdown,
    // and compact visualized turn statistics + copy button.
    val context = LocalContext.current
    var showThought by remember { mutableStateOf(false) }
    var justCopied by remember { mutableStateOf(false) }

    LaunchedEffect(justCopied) {
        if (justCopied) {
            delay(1500)
            justCopied = false
        }
    }

    fun copyToClipboard(label: String, text: String) {
        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
        cm?.setPrimaryClip(ClipData.newPlainText(label, text))
        justCopied = true
    }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 4.dp, vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
            if (item.sender != "Agent") {
                Text(
                    text = item.sender,
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.error,
                )
            }
            if (item.thought.isNotBlank()) {
                Surface(
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                    shape = MaterialTheme.shapes.small,
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { showThought = !showThought },
                ) {
                    Column(modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp)) {
                        val isActivelyThinking = isLive &&
                            item.thoughtDurationMs == null &&
                            item.body.isBlank() &&
                            item.stats == null
                        val thoughtLabel = when {
                            item.thoughtDurationMs != null -> "Thought for ${formatCompactDuration(item.thoughtDurationMs)}"
                            !isActivelyThinking -> "Thought"
                            else -> "Thinking…"
                        }
                        val liveTicker = if (isActivelyThinking && !showThought) {
                            extractLiveThoughtTicker(item.thought)
                        } else {
                            null
                        }
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(
                                imageVector = if (showThought) {
                                    Icons.Default.KeyboardArrowDown
                                } else {
                                    Icons.AutoMirrored.Filled.KeyboardArrowRight
                                },
                                contentDescription = if (showThought) "Collapse thought" else "Expand thought",
                                tint = MaterialTheme.colorScheme.secondary,
                                modifier = Modifier.size(16.dp),
                            )
                            Text(
                                text = thoughtLabel,
                                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                color = MaterialTheme.colorScheme.secondary,
                                maxLines = 1,
                            )
                            if (liveTicker != null) {
                                Text(
                                    text = liveTicker,
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.8f),
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier
                                        .padding(start = 4.dp)
                                        .weight(1f),
                                )
                            }
                        }
                        if (showThought) {
                            Text(
                                text = item.thought,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(top = 4.dp),
                            )
                        }
                    }
                }
            }
            if (item.body.isNotBlank()) {
                MarkdownText(markdown = item.body)
            }
            if (item.sender == "Agent" && item.body.isNotBlank()) {
                val effectiveStats = item.stats ?: TurnStats(
                    thoughtTokens = if (item.thought.isNotBlank()) (item.thought.length / 4).coerceAtLeast(1) else 0,
                    outputTokens = (item.body.length / 4).coerceAtLeast(1),
                )
                AgentTurnFooter(
                    stats = effectiveStats,
                    justCopied = justCopied,
                    isSpeakingThis = isSpeakingThis,
                    onToggleSpeak = onToggleSpeak,
                    onCopy = { copyToClipboard("reply", item.body) },
                )
            }
        }
}

@Composable
private fun AgentTurnFooter(
    stats: TurnStats,
    justCopied: Boolean,
    isSpeakingThis: Boolean,
    onToggleSpeak: (() -> Unit)?,
    onCopy: () -> Unit,
) {
    val totalEst = (stats.thoughtTokens + stats.outputTokens).coerceAtLeast(1)
    val thinkRatio = (stats.thoughtTokens.toFloat() / totalEst.toFloat()).coerceIn(0f, 1f)
    val outRatio = (1f - thinkRatio).coerceIn(0f, 1f)

    val parts = buildList {
        stats.durationMs?.let { ms -> add(formatCompactDuration(ms)) }
        if (stats.thoughtTokens > 0) add("~${stats.thoughtTokens} think")
        if (stats.outputTokens > 0) add("~${stats.outputTokens} out")
        if (stats.toolCalls > 0) {
            add(if (stats.toolCalls == 1) "1 tool" else "${stats.toolCalls} tools")
        }
        stats.stopReason?.takeIf { it.isNotBlank() && it != "end_turn" }?.let { reason ->
            add(reason)
        }
    }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (stats.thoughtTokens > 0 || stats.outputTokens > 0) {
            Row(
                modifier = Modifier
                    .width(44.dp)
                    .height(4.dp)
                    .clip(RoundedCornerShape(2.dp))
                    .background(MaterialTheme.colorScheme.surfaceVariant),
            ) {
                if (thinkRatio > 0f) {
                    Box(
                        modifier = Modifier
                            .weight(thinkRatio)
                            .fillMaxHeight()
                            .background(Color(0xFFF59E0B)),
                    )
                }
                if (outRatio > 0f) {
                    Box(
                        modifier = Modifier
                            .weight(outRatio)
                            .fillMaxHeight()
                            .background(Color(0xFF38BDF8)),
                    )
                }
            }
        }
        Text(
            text = parts.joinToString(" · "),
            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
            color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.8f),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (onToggleSpeak != null) {
            IconButton(
                onClick = onToggleSpeak,
                modifier = Modifier.size(28.dp),
            ) {
                Icon(
                    imageVector = if (isSpeakingThis) Icons.Default.Stop else Icons.AutoMirrored.Filled.VolumeUp,
                    contentDescription = if (isSpeakingThis) "Stop reading" else "Read reply aloud",
                    tint = if (isSpeakingThis) {
                        MaterialTheme.colorScheme.primary
                    } else {
                        MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.7f)
                    },
                    modifier = Modifier.size(16.dp),
                )
            }
        }
        IconButton(
            onClick = onCopy,
            modifier = Modifier.size(28.dp),
        ) {
            Icon(
                imageVector = if (justCopied) Icons.Default.Check else Icons.Default.ContentCopy,
                contentDescription = if (justCopied) "Copied" else "Copy reply",
                tint = if (justCopied) Color(0xFF4ADE80) else MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(15.dp),
            )
        }
    }
}

private fun formatCompactDuration(ms: Long): String {
    return if (ms >= 60_000L) {
        "${ms / 60_000L}m ${(ms % 60_000L) / 1000L}s"
    } else {
        String.format("%.1fs", ms / 1000.0)
    }
}

internal fun extractLiveThoughtTicker(thought: String): String? {
    val line = thought
        .lineSequence()
        .map { it.trim().removePrefix("- ").removePrefix("* ").removePrefix("#").trim() }
        .lastOrNull { it.isNotEmpty() }
        ?: return null
    return line.take(120)
}

@Composable
fun ToolCallCard(item: TimelineItem.Tool) {
    var expanded by remember { mutableStateOf(false) }
    val isRunning = item.status == "in_progress" || item.status == "pending"
    val statusColor = when (item.status) {
        "completed" -> Color(0xFF4ADE80)
        "failed", "error" -> MaterialTheme.colorScheme.error
        else -> MaterialTheme.colorScheme.secondary
    }
    val statusIcon = when (item.status) {
        "completed" -> Icons.Default.Check
        "failed", "error" -> Icons.Default.Close
        else -> Icons.AutoMirrored.Filled.KeyboardArrowRight
    }
    val detail = item.detail?.takeIf { it.isNotBlank() }
    val isDiff = remember(item.kind, detail) {
        detail != null && isUnifiedDiff(item.kind ?: "", detail)
    }
    val diffStats = remember(detail, isDiff) {
        if (isDiff && detail != null) summarizeDiff(detail) else null
    }
    val lineCount = remember(detail) { detail?.lines()?.size ?: 0 }

    Surface(
        color = MaterialTheme.colorScheme.surface,
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier
            .fillMaxWidth()
            .clickable(enabled = detail != null) { expanded = !expanded },
    ) {
        Column(modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.Top,
            ) {
                if (isRunning) {
                    CircularProgressIndicator(
                        strokeWidth = 2.dp,
                        color = MaterialTheme.colorScheme.primary,
                        modifier = Modifier
                            .padding(top = 2.dp)
                            .size(14.dp),
                    )
                } else {
                    Icon(
                        imageVector = statusIcon,
                        contentDescription = item.status,
                        tint = statusColor,
                        modifier = Modifier
                            .padding(top = 1.dp)
                            .size(16.dp),
                    )
                }
                Text(
                    text = item.title,
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    maxLines = if (expanded) Int.MAX_VALUE else 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (diffStats != null && (diffStats.added > 0 || diffStats.removed > 0)) {
                    Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        if (diffStats.added > 0) {
                            Text(
                                text = "+${diffStats.added}",
                                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                color = Color(0xFF4ADE80),
                            )
                        }
                        if (diffStats.removed > 0) {
                            Text(
                                text = "-${diffStats.removed}",
                                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                color = Color(0xFFF87171),
                            )
                        }
                    }
                } else if (detail != null && lineCount > 1 && !expanded) {
                    Text(
                        text = "${lineCount}L",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.7f),
                    )
                }
                if (detail != null) {
                    Icon(
                        imageVector = if (expanded) Icons.Default.KeyboardArrowUp else Icons.Default.KeyboardArrowDown,
                        contentDescription = if (expanded) "Collapse details" else "Expand details",
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
            if (expanded && detail != null) {
                CodeBlockCard(
                    language = if (isDiff) "diff" else (item.kind ?: "output"),
                    code = detail,
                    modifier = Modifier.padding(top = 8.dp),
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun PermissionRequestCard(
    item: TimelineItem.Permission,
    onRespond: (ULong, PermissionOption?) -> Unit,
) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.6f)),
        colors = CardDefaults.cardColors(
            containerColor = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.25f),
        ),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = "Permission Requested",
                style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.primary,
            )
            Text(
                text = item.title,
                style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
            )
            if (item.resolvedLabel != null) {
                Text(
                    text = "Decision: ${item.resolvedLabel}",
                    style = MaterialTheme.typography.labelSmall,
                )
            } else {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    item.options.forEach { opt ->
                        Button(onClick = { onRespond(item.requestId, opt) }) {
                            Text(opt.name)
                        }
                    }
                    OutlinedButton(onClick = { onRespond(item.requestId, null) }) {
                        Text("Deny")
                    }
                }
            }
        }
    }
}
