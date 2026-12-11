package cc.westness.redstart

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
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
import androidx.compose.material.icons.filled.RadioButtonUnchecked
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material.icons.rounded.Speed
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import cc.westness.redstart.ui.theme.LocalRedstartTokens
import uniffi.redstart_core.PlanStep

internal fun isChecklistToolTitle(title: String): Boolean {
    val low = title.lowercase()
    return low.contains("update_steps") ||
        low.contains("update_plan") ||
        low.contains("todo_write") ||
        low.contains("todowrite") ||
        low.contains("write_todos")
}

internal fun extractPlanStepsFromTool(title: String, detail: String?): List<PlanStep>? {
    val parsed = parseWellKnownToolDetail(title, detail) as? WellKnownToolView.Checklist ?: return null
    if (parsed.steps.isEmpty()) return null
    return parsed.steps.map { step ->
        val normalized = when (step.status.lowercase()) {
            "done", "completed" -> "completed"
            "in_progress", "in-progress", "active" -> "in_progress"
            else -> step.status.lowercase()
        }
        PlanStep(content = step.title, status = normalized)
    }
}

@Composable
fun PlanTrackerBanner(steps: List<PlanStep>) {
    if (steps.isEmpty()) return
    var expanded by rememberSaveable { mutableStateOf(false) }
    val completed = steps.count { it.status == "completed" || it.status == "done" }
    val allDone = completed == steps.size
    val activeStep = steps.firstOrNull {
        it.status == "in_progress" || it.status == "in-progress" || it.status == "active"
    } ?: steps.firstOrNull { !SessionHistoryReconciler.isTerminalPlanStatus(it.status) }
    val progress = (completed.toFloat() / steps.size.coerceAtLeast(1).toFloat()).coerceIn(0f, 1f)

    Surface(
        color = MaterialTheme.colorScheme.surfaceVariant,
        shape = MaterialTheme.shapes.medium,
        modifier = Modifier
            .fillMaxWidth()
            .clickable { expanded = !expanded },
    ) {
        Column(
            modifier = Modifier
                .animateContentSize(tween(RedstartMotion.DUR_MED_MS, easing = FastOutSlowInEasing))
                .padding(10.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = "Plan $completed/${steps.size}",
                    style = MaterialTheme.typography.labelMedium.copy(
                        fontFamily = FontFamily.Monospace,
                        fontWeight = FontWeight.SemiBold,
                    ),
                    color = MaterialTheme.colorScheme.primary,
                )
                Text(
                    text = activeStep?.content ?: if (allDone) "All steps complete" else "Plan finished",
                    style = MaterialTheme.typography.bodySmall,
                    color = if (activeStep == null && allDone) Color(0xFF4ADE80) else MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                RotatingChevron(
                    expanded = expanded,
                    contentDescription = if (expanded) "Collapse plan" else "Expand plan",
                    tint = MaterialTheme.colorScheme.primary,
                )
            }
            LinearProgressIndicator(
                progress = { progress },
                modifier = Modifier.fillMaxWidth().height(3.dp).clip(RoundedCornerShape(999.dp)),
                color = if (allDone) Color(0xFF4ADE80) else MaterialTheme.colorScheme.primary,
                trackColor = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.4f),
            )
            if (expanded) {
                steps.forEach { step ->
                    val low = step.status.lowercase()
                    val isDone = low == "completed" || low == "done"
                    val isInProgress = low == "in_progress" || low == "in-progress" || low == "active"
                    val isFailed = low == "failed" || low == "cancelled" || low == "canceled"
                    val (icon, tint) = when {
                        isDone -> Icons.Default.Check to Color(0xFF4ADE80)
                        isInProgress -> Icons.AutoMirrored.Filled.KeyboardArrowRight to MaterialTheme.colorScheme.primary
                        isFailed -> Icons.Default.Close to MaterialTheme.colorScheme.error
                        else -> Icons.Default.RadioButtonUnchecked to MaterialTheme.colorScheme.onSurfaceVariant
                    }
                    Row(
                        modifier = Modifier.padding(top = 2.dp),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(14.dp))
                        Text(
                            text = step.content,
                            style = MaterialTheme.typography.bodySmall.copy(
                                fontWeight = if (isInProgress) FontWeight.SemiBold else FontWeight.Normal,
                            ),
                            color = if (SessionHistoryReconciler.isTerminalPlanStatus(low)) {
                                MaterialTheme.colorScheme.onSurfaceVariant
                            } else {
                                MaterialTheme.colorScheme.onSurface
                            },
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
        val tokens = LocalRedstartTokens.current
        Surface(
            color = tokens.tonalFill,
            shape = RoundedCornerShape(14.dp),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                val (displayText, resolvedAttachments) = UserAttachments.resolveForDisplay(
                    body = item.body,
                    attachments = item.attachments,
                    legacyImageCount = item.imageCount,
                )
                if (displayText.isNotBlank()) {
                    Text(
                        text = displayText,
                        style = MaterialTheme.typography.bodyMedium,
                    )
                }
                UserAttachmentChipsRow(chips = UserAttachments.summarizeChips(resolvedAttachments))
            }
        }
        return
    }

    // Full-width TUI agent output stream with collapsible Thinking trace, rendered Markdown,
    // and compact visualized turn statistics + copy button.
    val context = LocalContext.current
    val (showThought, toggleThought) = rememberTimelineCardExpanded(item.id)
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
                val thoughtRail = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.75f)
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .drawBehind {
                            drawLine(
                                color = thoughtRail,
                                start = Offset(0f, 3.dp.toPx()),
                                end = Offset(0f, (size.height - 3.dp.toPx()).coerceAtLeast(3.dp.toPx())),
                                strokeWidth = 2.dp.toPx(),
                            )
                        }
                        .clip(RoundedCornerShape(4.dp))
                        .clickable(onClick = toggleThought)
                        .padding(start = 10.dp, end = 4.dp, top = 3.dp, bottom = 3.dp),
                ) {
                    val isActivelyThinking = isLive &&
                        item.thoughtDurationMs == null &&
                        item.body.isBlank() &&
                        item.stats == null
                    val thoughtLabel = when {
                        item.thoughtDurationMs != null -> "Thought for ${TurnTelemetryApi.formatDurationMs(item.thoughtDurationMs)}"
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
                        RotatingChevron(
                            expanded = showThought,
                            contentDescription = if (showThought) "Collapse thought" else "Expand thought",
                            tint = MaterialTheme.colorScheme.secondary,
                            size = 16.dp,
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
            if (item.body.isNotBlank()) {
                MarkdownText(
                    markdown = item.body,
                    isStreaming = isLive && item.sender == "Agent",
                )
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
        val telem = stats.telemetry
        if (telem != null) {
            add(TurnTelemetryApi.formatTurnPillSummary(stats))
            if (telem.toolCount > 0) {
                add(if (telem.toolCount == 1) "1 tool" else "${telem.toolCount} tools")
            }
        } else {
            stats.durationMs?.let { ms -> add(TurnTelemetryApi.formatDurationMs(ms)) }
            if (stats.thoughtTokens > 0) add("~${stats.thoughtTokens} think")
            if (stats.outputTokens > 0) add("~${stats.outputTokens} out")
            if (stats.toolCalls > 0) {
                add(if (stats.toolCalls == 1) "1 tool" else "${stats.toolCalls} tools")
            }
        }
        stats.stopReason?.takeIf { it.isNotBlank() && it != "end_turn" }?.let { reason ->
            add(reason)
        }
    }
    var showTelemetrySheet by remember { mutableStateOf(false) }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            modifier = Modifier
                .weight(1f)
                .clip(RoundedCornerShape(4.dp))
                .clickable { showTelemetrySheet = true }
                .padding(vertical = 3.dp, horizontal = 2.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = Icons.Rounded.Speed,
                contentDescription = "Inspect turn telemetry",
                tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.72f),
                modifier = Modifier.size(13.dp),
            )
            if (stats.thoughtTokens > 0 || stats.outputTokens > 0) {
                Row(
                    modifier = Modifier
                        .width(36.dp)
                        .height(4.dp)
                        .clip(RoundedCornerShape(2.dp))
                        .background(MaterialTheme.colorScheme.surfaceVariant),
                ) {
                    if (thinkRatio > 0f) {
                        Box(modifier = Modifier.weight(thinkRatio).fillMaxHeight().background(Color(0xFFF59E0B)))
                    }
                    if (outRatio > 0f) {
                        Box(modifier = Modifier.weight(outRatio).fillMaxHeight().background(Color(0xFF38BDF8)))
                    }
                }
            }
            Text(
                text = parts.joinToString(" · "),
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.85f),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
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
    if (showTelemetrySheet) {
        TurnTelemetrySheet(stats = stats, onDismiss = { showTelemetrySheet = false })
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
