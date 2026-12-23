package cc.westness.redstart

import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.RadioButtonUnchecked
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.LocalRedstartTokens

private data class ToolCardMeta(
    val detail: String?,
    val isDiff: Boolean,
    val diffStats: DiffSummary?,
    val mediaTarget: ToolMediaTarget?,
    val wellKnown: WellKnownToolView?,
    val lineCount: Int,
) {
    val questionPrompt: WellKnownToolView.QuestionPrompt?
        get() = wellKnown as? WellKnownToolView.QuestionPrompt
    val hasExpandableBody: Boolean
        get() = detail != null || mediaTarget != null
}

@Composable
private fun rememberToolCardMeta(item: TimelineItem.Tool, sessionCwd: String): ToolCardMeta {
    val detail = item.detail?.takeIf { it.isNotBlank() }
    val isDiff = remember(item.kind, detail) { isToolDetailUnifiedDiff(item.kind, detail) }
    val diffStats = remember(detail, isDiff) { if (isDiff && detail != null) summarizeDiff(detail) else null }
    val mediaTarget = remember(item.title, item.kind, detail, sessionCwd) {
        if (!isDiff) resolveToolMediaTarget(item.title, item.kind, detail, sessionCwd) else null
    }
    val wellKnown = remember(item.title, detail, isDiff, mediaTarget) {
        if (!isDiff && mediaTarget == null) parseWellKnownToolDetail(item.title, detail) else null
    }
    val lineCount = remember(detail) { detail?.lines()?.size ?: 0 }
    return ToolCardMeta(detail, isDiff, diffStats, mediaTarget, wellKnown, lineCount)
}

@Composable
fun ToolCallCard(
    item: TimelineItem.Tool,
    sessionCwd: String = "",
    hasSubsequentUserMessage: Boolean = false,
    isAgentGenerating: Boolean = false,
    onAnswerQuestion: ((String) -> Unit)? = null,
    loadMediaBytes: (suspend (cwd: String, path: String) -> ByteArray?)? = null,
) {
    val (expanded, toggleExpanded) = rememberTimelineCardExpanded(item.id)
    val meta = rememberToolCardMeta(item, sessionCwd)
    val questionPrompt = meta.questionPrompt
    val questionAnswered = questionPrompt != null && (hasSubsequentUserMessage || item.status == "completed")

    if (questionPrompt != null && !questionAnswered && onAnswerQuestion != null) {
        ToolAskQuestionCard(
            toolCallId = item.toolCallId,
            questions = questionPrompt.questions,
            onSubmit = onAnswerQuestion,
        )
        return
    }

    val effectiveStatus = resolveToolEffectiveStatus(item.status, questionPrompt != null, questionAnswered, isAgentGenerating)
    val headerTitle = resolveToolHeaderTitle(item.title, expanded, meta.mediaTarget, questionPrompt)

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .animateContentSize(tween(RedstartMotion.DUR_MED_MS, easing = FastOutSlowInEasing)),
    ) {
        ToolCallHeaderRow(
            effectiveStatus = effectiveStatus,
            rawStatus = item.status,
            headerTitle = headerTitle,
            expanded = expanded,
            hasExpandableBody = meta.hasExpandableBody,
            diffStats = meta.diffStats,
            detail = meta.detail,
            lineCount = meta.lineCount,
            mediaTarget = meta.mediaTarget,
            wellKnown = meta.wellKnown,
            questionPrompt = questionPrompt,
            questionAnswered = questionAnswered,
            onToggleExpanded = toggleExpanded,
        )
        if (expanded) {
            ToolCallExpandedContent(item = item, meta = meta, loadMediaBytes = loadMediaBytes)
        }
    }
}

@Composable
private fun ToolCallExpandedContent(
    item: TimelineItem.Tool,
    meta: ToolCardMeta,
    loadMediaBytes: (suspend (cwd: String, path: String) -> ByteArray?)?,
) {
    if (meta.mediaTarget != null) {
        ToolMediaPreviewCard(
            target = meta.mediaTarget,
            fallbackDetail = meta.detail.orEmpty(),
            loadMediaBytes = loadMediaBytes,
            modifier = Modifier.padding(top = 8.dp),
        )
    } else if (meta.detail != null) {
        ToolCallExpandedBody(
            item = item,
            detail = meta.detail,
            isDiff = meta.isDiff,
            wellKnown = meta.wellKnown,
        )
    }
}


private fun resolveToolEffectiveStatus(
    rawStatus: String,
    hasQuestion: Boolean,
    questionAnswered: Boolean,
    isAgentGenerating: Boolean,
): String = when {
    hasQuestion && questionAnswered -> "completed"
    hasQuestion && !isAgentGenerating -> "waiting"
    else -> rawStatus
}
private fun resolveToolHeaderTitle(
    rawTitle: String,
    expanded: Boolean,
    mediaTarget: ToolMediaTarget?,
    questionPrompt: WellKnownToolView.QuestionPrompt?,
): String = when {
    !expanded && mediaTarget != null -> "File ${mediaTarget.fileName}"
    !expanded && questionPrompt != null -> questionPrompt.questions.firstOrNull()?.question ?: rawTitle
    !expanded -> formatCompactToolTitle(rawTitle)
    else -> rawTitle
}

@Composable
private fun ToolCallHeaderRow(
    effectiveStatus: String,
    rawStatus: String,
    headerTitle: String,
    expanded: Boolean,
    hasExpandableBody: Boolean,
    diffStats: DiffSummary?,
    detail: String?,
    lineCount: Int,
    mediaTarget: ToolMediaTarget?,
    wellKnown: WellKnownToolView?,
    questionPrompt: WellKnownToolView.QuestionPrompt?,
    questionAnswered: Boolean,
    onToggleExpanded: () -> Unit,
) {
    val isRunning = effectiveStatus == "in_progress" || effectiveStatus == "pending"
    val statusColor = when (effectiveStatus) {
        "completed" -> LocalRedstartTokens.current.okText
        "failed", "error" -> MaterialTheme.colorScheme.error
        "cancelled", "canceled" -> MaterialTheme.colorScheme.onSurfaceVariant
        "waiting" -> MaterialTheme.colorScheme.primary
        else -> MaterialTheme.colorScheme.secondary
    }
    val statusIcon = when (effectiveStatus) {
        "completed" -> Icons.Default.Check
        "failed", "error", "cancelled", "canceled" -> Icons.Default.Close
        else -> Icons.AutoMirrored.Filled.KeyboardArrowRight
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(6.dp))
            .clickable(enabled = hasExpandableBody, onClick = onToggleExpanded)
            .padding(horizontal = 4.dp, vertical = 5.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.Top,
    ) {
        if (isRunning) {
            CircularProgressIndicator(
                strokeWidth = 2.dp,
                color = MaterialTheme.colorScheme.primary,
                modifier = Modifier.padding(top = 2.dp).size(14.dp),
            )
        } else {
            Icon(
                imageVector = statusIcon,
                contentDescription = rawStatus,
                tint = statusColor,
                modifier = Modifier.padding(top = 1.dp).size(16.dp),
            )
        }
        Text(
            text = headerTitle,
            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
            maxLines = if (expanded) Int.MAX_VALUE else 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        ToolCallTrailingBadge(
            diffStats = diffStats,
            detail = detail,
            lineCount = lineCount,
            expanded = expanded,
            mediaTarget = mediaTarget,
            wellKnown = wellKnown,
            questionPrompt = questionPrompt,
            questionAnswered = questionAnswered,
        )
        if (hasExpandableBody) {
            RotatingChevron(
                expanded = expanded,
                contentDescription = if (expanded) "Collapse details" else "Expand details",
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun ToolCallTrailingBadge(
    diffStats: DiffSummary?,
    detail: String?,
    lineCount: Int,
    expanded: Boolean,
    mediaTarget: ToolMediaTarget?,
    wellKnown: WellKnownToolView?,
    questionPrompt: WellKnownToolView.QuestionPrompt?,
    questionAnswered: Boolean,
) {
    val labelStyle = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace)
    when {
        diffStats != null && (diffStats.added > 0 || diffStats.removed > 0) ->
            ToolDiffStatsBadge(diffStats.added, diffStats.removed, detail)
        mediaTarget != null ->
            Text(text = mediaTarget.badgeLabel, style = labelStyle, color = MaterialTheme.colorScheme.primary)
        questionPrompt != null -> Text(
            text = if (questionAnswered) "Answered" else "Question",
            style = labelStyle,
            color = if (questionAnswered) LocalRedstartTokens.current.okText else MaterialTheme.colorScheme.primary,
        )
        wellKnown is WellKnownToolView.Checklist -> {
            val allDone = wellKnown.completedCount == wellKnown.steps.size
            Text(
                text = "${wellKnown.completedCount}/${wellKnown.steps.size}",
                style = labelStyle,
                color = if (allDone) LocalRedstartTokens.current.okText else MaterialTheme.colorScheme.primary,
            )
        }
        wellKnown is WellKnownToolView.Subagent && !wellKnown.role.isNullOrBlank() && !expanded -> Text(
            text = wellKnown.role.take(20),
            style = labelStyle,
            color = MaterialTheme.colorScheme.primary,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        detail != null && lineCount > 1 && !expanded -> Text(
            text = "${lineCount}L",
            style = labelStyle,
            color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.7f),
        )
    }
}

@Composable
private fun ToolCallExpandedBody(
    item: TimelineItem.Tool,
    detail: String,
    isDiff: Boolean,
    wellKnown: WellKnownToolView?,
) {
    when (wellKnown) {
        is WellKnownToolView.Checklist -> WellKnownChecklistBody(wellKnown)
        is WellKnownToolView.Subagent -> WellKnownSubagentBody(wellKnown)
        is WellKnownToolView.KeyValueSummary -> WellKnownSummaryBody(wellKnown)
        is WellKnownToolView.QuestionPrompt -> WellKnownQuestionBody(wellKnown)
        null -> ToolCallRawCodeBody(item = item, detail = detail, isDiff = isDiff)
    }
}

@Composable
private fun WellKnownChecklistBody(checklist: WellKnownToolView.Checklist) {
    ToolWellKnownSurface {
        checklist.steps.forEach { step ->
            val (sIcon, sTint) = when (step.status) {
                "done", "completed" -> Icons.Default.Check to LocalRedstartTokens.current.okText
                "in_progress" -> Icons.AutoMirrored.Filled.KeyboardArrowRight to MaterialTheme.colorScheme.primary
                "failed", "error" -> Icons.Default.Close to MaterialTheme.colorScheme.error
                else -> Icons.Default.RadioButtonUnchecked to MaterialTheme.colorScheme.onSurfaceVariant
            }
            Row(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = sIcon,
                    contentDescription = step.status,
                    tint = sTint,
                    modifier = Modifier.size(14.dp),
                )
                Text(
                    text = step.title,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (step.status == "skipped") {
                        MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.6f)
                    } else {
                        MaterialTheme.colorScheme.onSurface
                    },
                )
            }
        }
    }
}

@Composable
private fun WellKnownSubagentBody(subagent: WellKnownToolView.Subagent) {
    ToolWellKnownSurface {
        val pills = listOfNotNull(
            subagent.role,
            subagent.typeName,
            subagent.model?.takeIf { it != "inherit" },
        )
        if (pills.isNotEmpty()) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                pills.forEachIndexed { idx, pill ->
                    Surface(
                        color = if (idx == 0) {
                            MaterialTheme.colorScheme.primaryContainer
                        } else {
                            MaterialTheme.colorScheme.surface
                        },
                        shape = RoundedCornerShape(6.dp),
                    ) {
                        Text(
                            text = pill,
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = if (idx == 0) {
                                MaterialTheme.colorScheme.onPrimaryContainer
                            } else {
                                MaterialTheme.colorScheme.onSurfaceVariant
                            },
                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                        )
                    }
                }
            }
        }
        subagent.prompt?.takeIf { it.isNotBlank() }?.let { promptText ->
            Text(
                text = promptText,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun WellKnownSummaryBody(summary: WellKnownToolView.KeyValueSummary) {
    ToolWellKnownSurface {
        if (summary.badges.isNotEmpty()) {
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                summary.badges.forEach { badge ->
                    Surface(
                        color = MaterialTheme.colorScheme.primaryContainer,
                        shape = RoundedCornerShape(6.dp),
                    ) {
                        Text(
                            text = badge,
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = MaterialTheme.colorScheme.onPrimaryContainer,
                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                        )
                    }
                }
            }
        }
        summary.body?.takeIf { it.isNotBlank() }?.let { bodyText ->
            Text(
                text = bodyText,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurface,
            )
        }
    }
}

@Composable
private fun WellKnownQuestionBody(prompt: WellKnownToolView.QuestionPrompt) {
    ToolWellKnownSurface {
        prompt.questions.forEach { q ->
            Text(
                text = q.question,
                style = MaterialTheme.typography.bodySmall,
                fontWeight = FontWeight.Medium,
                color = MaterialTheme.colorScheme.onSurface,
            )
            q.options.forEach { opt ->
                Text(
                    text = "• ${opt.label}",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun ToolWellKnownSurface(content: @Composable () -> Unit) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
        shape = MaterialTheme.shapes.small,
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 8.dp),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            content()
        }
    }
}

@Composable
private fun ToolCallRawCodeBody(
    item: TimelineItem.Tool,
    detail: String,
    isDiff: Boolean,
) {
    val formattedKv = remember(detail, isDiff) {
        if (!isDiff) formatToolJsonToKv(detail) else null
    }
    val displayCode = formattedKv ?: detail
    val displayLang = when {
        isDiff -> "diff"
        formattedKv != null -> item.kind?.takeIf { it.isNotBlank() && it != "other" } ?: "details"
        else -> item.kind ?: "output"
    }
    val isStructuredKv = formattedKv != null || isStructuredKvFallback(isDiff, item.kind, displayCode)
    val syntaxHint = if (isStructuredKv) "yaml" else item.title.ifBlank { displayLang }
    CodeBlockCard(
        language = displayLang,
        code = displayCode,
        syntaxHint = syntaxHint,
        softWrap = isStructuredKv,
        isDiff = isDiff,
        modifier = Modifier.padding(top = 8.dp),
    )
}

private fun isStructuredKvFallback(isDiff: Boolean, kind: String?, displayCode: String): Boolean {
    if (isDiff || (kind != "other" && kind != null)) return false
    return displayCode.lineSequence().take(4).any { line ->
        val t = line.trimStart().removePrefix("- ")
        val c = t.indexOf(':')
        c in 1..32 && t.substring(0, c).all { it.isLetterOrDigit() || it == '_' || it == '-' }
    }
}
