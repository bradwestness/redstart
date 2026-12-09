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
import androidx.compose.material.icons.filled.RadioButtonUnchecked
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material.icons.rounded.Speed
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import uniffi.redstart_core.PermissionOption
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
                Surface(
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                    shape = MaterialTheme.shapes.small,
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable(onClick = toggleThought),
                ) {
                    Column(modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp)) {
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

internal sealed interface WellKnownToolView {
    data class Checklist(val steps: List<StepItem>) : WellKnownToolView {
        data class StepItem(val title: String, val status: String)
        val completedCount: Int get() = steps.count { it.status == "done" || it.status == "completed" }
    }

    data class Subagent(
        val role: String?,
        val typeName: String?,
        val model: String?,
        val prompt: String?,
    ) : WellKnownToolView

    data class KeyValueSummary(
        val badges: List<String>,
        val body: String?,
    ) : WellKnownToolView

    data class QuestionPrompt(
        val questions: List<QuestionItem>,
    ) : WellKnownToolView {
        data class OptionItem(
            val label: String,
            val description: String? = null,
        )

        data class QuestionItem(
            val question: String,
            val header: String? = null,
            val options: List<OptionItem>,
            val multiSelect: Boolean = false,
        )
    }
}

internal fun parseWellKnownToolDetail(title: String, detail: String?): WellKnownToolView? {
    if (detail.isNullOrBlank()) return null
    val lowerTitle = title.lowercase()
    val trimmed = detail.trim()

    // 0. Interactive question tools across agents (`ask_question`, `AskUserQuestion`, `request_user_input`, `question`)
    if (isAskQuestionToolTitle(title) || trimmed.startsWith("questions:") || trimmed.startsWith("{\"questions\"")) {
        parseAskQuestionDetail(trimmed)?.takeIf { it.isNotEmpty() }?.let {
            return WellKnownToolView.QuestionPrompt(it)
        }
    }

    // 1. Checklist / Plan tools across agents:
    //    - Antigravity (`update_steps`), Claude (`TodoWrite`), Qwen (`todo_write`),
    //      Gemini (`write_todos`), OpenCode (`todowrite`), Codex (`update_plan`)
    if (
        lowerTitle.contains("update_steps") ||
        lowerTitle.contains("update_plan") ||
        lowerTitle.contains("todo") ||
        trimmed.startsWith("steps:") ||
        trimmed.startsWith("todos:") ||
        trimmed.startsWith("plan:") ||
        trimmed.startsWith("{\"steps\"") ||
        trimmed.startsWith("{\"todos\"") ||
        trimmed.startsWith("{\"plan\"")
    ) {
        parseChecklistDetail(trimmed)?.takeIf { it.isNotEmpty() }?.let {
            return WellKnownToolView.Checklist(it)
        }
    }

    // 2. Subagent tools (`invoke_subagent`, `Agent`, `Task`)
    if (lowerTitle.contains("invoke_subagent") || lowerTitle.contains("subagent") || lowerTitle == "run agent" || lowerTitle == "run task") {
        val kv = extractFlatKeyValues(trimmed)
        val role = kv["Role"] ?: kv["role"] ?: kv["description"]
        val typeName = kv["TypeName"] ?: kv["typeName"] ?: kv["subagent_type"]
        val model = kv["Model"] ?: kv["model"]
        val prompt = kv["Prompt"] ?: kv["prompt"]
        if (role != null || typeName != null || prompt != null) {
            return WellKnownToolView.Subagent(role = role, typeName = typeName, model = model, prompt = prompt)
        }
    }

    // 3. Web search / Web fetch / Memory / Plan-exit / Message / Phone MCP tools
    if (lowerTitle.contains("send_message")) {
        val kv = extractFlatKeyValues(trimmed)
        val recipient = kv["Recipient"] ?: kv["recipient"]
        val message = kv["Message"] ?: kv["message"]
        if (recipient != null || message != null) {
            return WellKnownToolView.KeyValueSummary(
                badges = listOfNotNull(recipient?.let { "To: ${it.take(12)}" }),
                body = message,
            )
        }
    }
    if (lowerTitle.contains("search_web") || lowerTitle.contains("web_search") || lowerTitle.contains("websearch")) {
        val kv = extractFlatKeyValues(trimmed)
        val query = kv["query"] ?: kv["Query"]
        val domain = kv["domain"] ?: kv["Domain"]
        if (query != null) {
            return WellKnownToolView.KeyValueSummary(
                badges = listOfNotNull("Web search", domain?.let { "site:$it" }),
                body = query,
            )
        }
    }
    if (lowerTitle.contains("web_fetch") || lowerTitle.contains("webfetch") || lowerTitle.contains("fetch_url")) {
        val kv = extractFlatKeyValues(trimmed)
        val url = kv["url"] ?: kv["Url"] ?: kv["uri"]
        val prompt = kv["prompt"] ?: kv["Prompt"]
        if (url != null || prompt != null) {
            return WellKnownToolView.KeyValueSummary(
                badges = listOfNotNull("Web fetch", url?.take(48)),
                body = prompt ?: url,
            )
        }
    }
    if (lowerTitle.contains("save_memory")) {
        val kv = extractFlatKeyValues(trimmed)
        val fact = kv["fact"] ?: kv["memory"] ?: kv["content"]
        if (fact != null) {
            return WellKnownToolView.KeyValueSummary(
                badges = listOf("Memory"),
                body = fact,
            )
        }
    }
    if (lowerTitle.contains("exitplanmode") || lowerTitle.contains("exit_plan_mode")) {
        val kv = extractFlatKeyValues(trimmed)
        val planText = kv["plan"] ?: kv["summary"]
        if (planText != null) {
            return WellKnownToolView.KeyValueSummary(
                badges = listOf("Plan ready"),
                body = planText,
            )
        }
    }
    if (lowerTitle.contains("notify_phone") ||
        lowerTitle.contains("open_url_on_phone") ||
        lowerTitle.contains("speak_on_phone") ||
        lowerTitle.contains("copy_to_phone_clipboard") ||
        lowerTitle.contains("send_file_to_phone")
    ) {
        val kv = extractFlatKeyValues(trimmed)
        val titleVal = kv["title"] ?: kv["label"]
        val bodyVal = kv["body"] ?: kv["url"] ?: kv["text"] ?: kv["path"]
        if (titleVal != null || bodyVal != null) {
            return WellKnownToolView.KeyValueSummary(
                badges = listOfNotNull(titleVal),
                body = bodyVal,
            )
        }
    }

    return null
}

private fun parseChecklistDetail(trimmed: String): List<WellKnownToolView.Checklist.StepItem>? {
    // Try strict JSON first
    if (trimmed.startsWith("{")) {
        val core = trimmed
            .removeSuffix("\n… (truncated)")
            .removeSuffix("\n... (truncated)")
            .removeSuffix("... (truncated)")
            .trim()
        val obj = parseJsonValue(core) as? Map<*, *>
        val arr = (obj?.get("steps") ?: obj?.get("todos") ?: obj?.get("plan")) as? List<*>
        if (arr != null && arr.isNotEmpty()) {
            return buildList {
                for (rawItem in arr) {
                    val item = rawItem as? Map<*, *> ?: continue
                    val stepTitle = (item["title"] as? String)?.takeIf { it.isNotBlank() }
                        ?: (item["content"] as? String)?.takeIf { it.isNotBlank() }
                        ?: (item["step"] as? String)?.takeIf { it.isNotBlank() }
                        ?: (item["description"] as? String).orEmpty()
                    val status = (item["status"] as? String)?.lowercase().orEmpty().ifBlank { "pending" }
                    if (stepTitle.isNotBlank()) {
                        add(WellKnownToolView.Checklist.StepItem(title = stepTitle, status = status))
                    }
                }
            }
        }
    }
    // Parse structured KV format emitted by redstart-protocol
    val items = mutableListOf<WellKnownToolView.Checklist.StepItem>()
    var curStatus: String? = null
    var curTitle: String? = null
    fun flush() {
        val t = curTitle?.takeIf { it.isNotBlank() } ?: return
        items.add(WellKnownToolView.Checklist.StepItem(title = t, status = (curStatus ?: "pending").lowercase()))
        curStatus = null
        curTitle = null
    }
    for (line in trimmed.lines()) {
        val s = line.trim()
        if (s.startsWith("- ")) {
            flush()
            val rest = s.removePrefix("- ").trim()
            val colon = rest.indexOf(':')
            if (colon > 0) {
                val k = rest.substring(0, colon).trim().lowercase()
                val v = rest.substring(colon + 1).trim()
                when (k) {
                    "status" -> curStatus = v
                    "title", "content", "step", "description" -> curTitle = v
                }
            }
        } else {
            val colon = s.indexOf(':')
            if (colon > 0) {
                val k = s.substring(0, colon).trim().lowercase()
                val v = s.substring(colon + 1).trim()
                when (k) {
                    "status" -> curStatus = v
                    "title", "content", "step", "description" -> curTitle = v
                }
            }
        }
    }
    flush()
    return items.takeIf { it.isNotEmpty() }
}

private fun extractFlatKeyValues(trimmed: String): Map<String, String> {
    if (trimmed.startsWith("{")) {
        val core = trimmed
            .removeSuffix("\n… (truncated)")
            .removeSuffix("\n... (truncated)")
            .removeSuffix("... (truncated)")
            .trim()
        val obj = parseJsonValue(core) as? Map<*, *>
        if (obj != null) {
            val map = linkedMapOf<String, String>()
            for ((k, v) in obj) {
                val str = v?.toString().orEmpty()
                if (str.isNotBlank()) map[k.toString()] = str
            }
            return map
        }
        // Fallback for truncated JSON via formatToolJsonToKv
        val formatted = formatToolJsonToKv(trimmed) ?: return emptyMap()
        return parseKvLines(formatted)
    }
    return parseKvLines(trimmed)
}

private fun parseKvLines(text: String): Map<String, String> {
    val map = linkedMapOf<String, String>()
    var currentKey: String? = null
    val currentVal = StringBuilder()
    fun flush() {
        val k = currentKey ?: return
        val v = currentVal.toString().trim()
        if (v.isNotEmpty()) map[k] = v
        currentKey = null
        currentVal.clear()
    }
    for (line in text.lines()) {
        if (line.startsWith("  ") && currentKey != null) {
            if (currentVal.isNotEmpty()) currentVal.append('\n')
            currentVal.append(line.trimStart())
            continue
        }
        val colon = line.indexOf(':')
        if (colon in 1..40 && line.substring(0, colon).all { it.isLetterOrDigit() || it == '_' || it == '-' }) {
            flush()
            currentKey = line.substring(0, colon)
            currentVal.append(line.substring(colon + 1).trim())
        } else if (currentKey != null) {
            if (currentVal.isNotEmpty()) currentVal.append('\n')
            currentVal.append(line)
        }
    }
    flush()
    return map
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
    val detail = item.detail?.takeIf { it.isNotBlank() }
    val isDiff = remember(item.kind, detail) { isToolDetailUnifiedDiff(item.kind, detail) }
    val diffStats = remember(detail, isDiff) {
        if (isDiff && detail != null) summarizeDiff(detail) else null
    }
    val mediaTarget = remember(item.title, item.kind, detail, sessionCwd) {
        if (!isDiff) resolveToolMediaTarget(item.title, item.kind, detail, sessionCwd) else null
    }
    val wellKnown = remember(item.title, detail, isDiff, mediaTarget) {
        if (!isDiff && mediaTarget == null) parseWellKnownToolDetail(item.title, detail) else null
    }
    val questionPrompt = wellKnown as? WellKnownToolView.QuestionPrompt
    val questionAnswered = questionPrompt != null && (hasSubsequentUserMessage || item.status == "completed")

    if (questionPrompt != null && !questionAnswered && onAnswerQuestion != null) {
        ToolAskQuestionCard(
            toolCallId = item.toolCallId,
            questions = questionPrompt.questions,
            onSubmit = onAnswerQuestion,
        )
        return
    }

    val effectiveStatus = when {
        questionPrompt != null && questionAnswered -> "completed"
        questionPrompt != null && !isAgentGenerating -> "waiting"
        else -> item.status
    }
    val isRunning = effectiveStatus == "in_progress" || effectiveStatus == "pending"
    val statusColor = when (effectiveStatus) {
        "completed" -> Color(0xFF4ADE80)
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
    val lineCount = remember(detail) { detail?.lines()?.size ?: 0 }
    val hasExpandableBody = detail != null || mediaTarget != null
    val headerTitle = when {
        !expanded && mediaTarget != null -> "File ${mediaTarget.fileName}"
        !expanded && questionPrompt != null -> questionPrompt.questions.firstOrNull()?.question ?: item.title
        !expanded -> formatCompactToolTitle(item.title)
        else -> item.title
    }

    Surface(
        color = MaterialTheme.colorScheme.surface, shape = MaterialTheme.shapes.small,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth().clickable(enabled = hasExpandableBody, onClick = toggleExpanded),
    ) {
        Column(
            modifier = Modifier
                .animateContentSize(tween(RedstartMotion.DUR_MED_MS, easing = FastOutSlowInEasing))
                .padding(horizontal = 10.dp, vertical = 8.dp),
        ) {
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
                    text = headerTitle,
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    maxLines = if (expanded) Int.MAX_VALUE else 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (diffStats != null && (diffStats.added > 0 || diffStats.removed > 0)) {
                    ToolDiffStatsBadge(diffStats.added, diffStats.removed, detail)
                } else if (mediaTarget != null) {
                    Text(
                        text = mediaTarget.badgeLabel,
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.primary,
                    )
                } else if (questionPrompt != null) {
                    Text(
                        text = if (questionAnswered) "Answered" else "Question",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = if (questionAnswered) Color(0xFF4ADE80) else MaterialTheme.colorScheme.primary,
                    )
                } else if (wellKnown is WellKnownToolView.Checklist) {
                    val allDone = wellKnown.completedCount == wellKnown.steps.size
                    Text(
                        text = "${wellKnown.completedCount}/${wellKnown.steps.size}",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = if (allDone) Color(0xFF4ADE80) else MaterialTheme.colorScheme.primary,
                    )
                } else if (wellKnown is WellKnownToolView.Subagent && !wellKnown.role.isNullOrBlank() && !expanded) {
                    Text(
                        text = wellKnown.role.take(20),
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.primary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                } else if (detail != null && lineCount > 1 && !expanded) {
                    Text(
                        text = "${lineCount}L",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.7f),
                    )
                }
                if (hasExpandableBody) {
                    RotatingChevron(
                        expanded = expanded,
                        contentDescription = if (expanded) "Collapse details" else "Expand details",
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (expanded && mediaTarget != null) {
                ToolMediaPreviewCard(
                    target = mediaTarget,
                    fallbackDetail = detail.orEmpty(),
                    loadMediaBytes = loadMediaBytes,
                    modifier = Modifier.padding(top = 8.dp),
                )
            } else if (expanded && detail != null) {
                when (wellKnown) {
                    is WellKnownToolView.Checklist -> {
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
                                wellKnown.steps.forEach { step ->
                                    val (sIcon, sTint) = when (step.status) {
                                        "done", "completed" -> Icons.Default.Check to Color(0xFF4ADE80)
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
                    }
                    is WellKnownToolView.Subagent -> {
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
                                val pills = listOfNotNull(
                                    wellKnown.role,
                                    wellKnown.typeName,
                                    wellKnown.model?.takeIf { it != "inherit" },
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
                                wellKnown.prompt?.takeIf { it.isNotBlank() }?.let { promptText ->
                                    Text(
                                        text = promptText,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            }
                        }
                    }
                    is WellKnownToolView.KeyValueSummary -> {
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
                                if (wellKnown.badges.isNotEmpty()) {
                                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                        wellKnown.badges.forEach { badge ->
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
                                wellKnown.body?.takeIf { it.isNotBlank() }?.let { bodyText ->
                                    Text(
                                        text = bodyText,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurface,
                                    )
                                }
                            }
                        }
                    }
                    is WellKnownToolView.QuestionPrompt -> {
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
                                wellKnown.questions.forEach { q ->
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
                    }
                    null -> {
                        val formattedKv = remember(detail, isDiff) {
                            if (!isDiff) formatToolJsonToKv(detail) else null
                        }
                        val displayCode = formattedKv ?: detail
                        val displayLang = when {
                            isDiff -> "diff"
                            formattedKv != null -> item.kind?.takeIf { it.isNotBlank() && it != "other" } ?: "details"
                            else -> item.kind ?: "output"
                        }
                        val isStructuredKv = formattedKv != null || (
                            !isDiff &&
                                (item.kind == "other" || item.kind == null) &&
                                displayCode.lineSequence().take(4).any { l ->
                                    val t = l.trimStart().removePrefix("- ")
                                    val c = t.indexOf(':')
                                    c in 1..32 && t.substring(0, c).all { it.isLetterOrDigit() || it == '_' || it == '-' }
                                }
                            )
                        val syntaxHint = when {
                            isStructuredKv -> "yaml"
                            else -> item.title.ifBlank { displayLang }
                        }
                        CodeBlockCard(
                            language = displayLang,
                            code = displayCode,
                            syntaxHint = syntaxHint,
                            softWrap = isStructuredKv,
                            isDiff = isDiff,
                            modifier = Modifier.padding(top = 8.dp),
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun PermissionRequestCard(
    item: TimelineItem.Permission,
    onRespond: (ULong, PermissionOption?, Map<String, String>) -> Unit,
) {
    if (item.questions.isNotEmpty()) {
        AskUserQuestionCard(item = item, onRespond = onRespond)
        return
    }
    val hasRejectOption = item.options.any {
        it.kind?.contains("reject", ignoreCase = true) == true ||
            it.optionId.equals("cancel", ignoreCase = true)
    }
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
                        val isReject = opt.kind?.contains("reject", ignoreCase = true) == true ||
                            opt.optionId.equals("cancel", ignoreCase = true)
                        if (isReject) {
                            OutlinedButton(onClick = { onRespond(item.requestId, opt, emptyMap()) }) {
                                Text(opt.name)
                            }
                        } else {
                            Button(onClick = { onRespond(item.requestId, opt, emptyMap()) }) {
                                Text(opt.name)
                            }
                        }
                    }
                    if (!hasRejectOption) {
                        OutlinedButton(onClick = { onRespond(item.requestId, null, emptyMap()) }) {
                            Text("Deny")
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun AskUserQuestionCard(
    item: TimelineItem.Permission,
    onRespond: (ULong, PermissionOption?, Map<String, String>) -> Unit,
) {
    val submitOption = remember(item.options) {
        item.options.firstOrNull { it.kind?.contains("allow", ignoreCase = true) == true }
            ?: item.options.firstOrNull()
    }
    val cancelOption = remember(item.options) {
        item.options.firstOrNull {
            it.kind?.contains("reject", ignoreCase = true) == true ||
                it.optionId.equals("cancel", ignoreCase = true)
        }
    }
    var selectedMap by remember(item.requestId) {
        mutableStateOf<Map<Int, Set<String>>>(
            item.questions.mapIndexedNotNull { idx, q ->
                val first = q.options.firstOrNull()?.label
                if (!q.multiSelect && first != null) idx to setOf(first) else null
            }.toMap(),
        )
    }
    var customSelected by remember(item.requestId) { mutableStateOf<Set<Int>>(emptySet()) }
    var customTexts by remember(item.requestId) { mutableStateOf<Map<Int, String>>(emptyMap()) }

    fun collectAnswers(): Map<String, String> = buildMap {
        item.questions.forEachIndexed { idx, q ->
            val picked = selectedMap[idx].orEmpty().toMutableList()
            if (idx in customSelected) {
                val custom = customTexts[idx]?.trim().orEmpty()
                if (custom.isNotEmpty()) picked.add(custom)
            }
            if (picked.isNotEmpty()) {
                put(idx.toString(), if (q.multiSelect) picked.joinToString(", ") else picked.last())
            }
        }
    }

    Card(
        modifier = Modifier.fillMaxWidth(),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.65f)),
        colors = CardDefaults.cardColors(
            containerColor = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.22f),
        ),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                text = if (item.questions.size == 1) "Question" else "Questions (${item.questions.size})",
                style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.primary,
            )

            if (item.resolvedLabel != null) {
                item.questions.forEach { q ->
                    Text(
                        text = q.question,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Text(
                    text = "Answered: ${item.resolvedLabel}",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                )
            } else {
                item.questions.forEachIndexed { qIdx, q ->
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        val headerText = q.header
                        if (!headerText.isNullOrBlank()) {
                            Surface(
                                shape = RoundedCornerShape(6.dp),
                                color = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.7f),
                            ) {
                                Text(
                                    text = headerText,
                                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                    color = MaterialTheme.colorScheme.onSecondaryContainer,
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                                )
                            }
                        }
                        Text(
                            text = q.question,
                            style = MaterialTheme.typography.bodyMedium,
                            fontWeight = FontWeight.Medium,
                        )
                        q.options.forEach { opt ->
                            val isSelected = opt.label in selectedMap[qIdx].orEmpty() && (q.multiSelect || qIdx !in customSelected)
                            Surface(
                                shape = RoundedCornerShape(10.dp),
                                color = if (isSelected) {
                                    MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.55f)
                                } else {
                                    MaterialTheme.colorScheme.surface.copy(alpha = 0.55f)
                                },
                                border = BorderStroke(
                                    width = if (isSelected) 1.5.dp else 1.dp,
                                    color = if (isSelected) {
                                        MaterialTheme.colorScheme.primary
                                    } else {
                                        MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f)
                                    },
                                ),
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable {
                                        if (q.multiSelect) {
                                            val cur = selectedMap[qIdx].orEmpty()
                                            val next = if (opt.label in cur) cur - opt.label else cur + opt.label
                                            selectedMap = selectedMap + (qIdx to next)
                                        } else {
                                            customSelected = customSelected - qIdx
                                            selectedMap = selectedMap + (qIdx to setOf(opt.label))
                                        }
                                    },
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp),
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    if (q.multiSelect) {
                                        Checkbox(
                                            checked = isSelected,
                                            onCheckedChange = null,
                                        )
                                    } else {
                                        RadioButton(
                                            selected = isSelected,
                                            onClick = null,
                                        )
                                    }
                                    Column(modifier = Modifier.weight(1f)) {
                                        Text(
                                            text = opt.label,
                                            style = MaterialTheme.typography.bodyMedium,
                                            fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                                        )
                                        val optDesc = opt.description
                                        if (!optDesc.isNullOrBlank()) {
                                            Text(
                                                text = optDesc,
                                                style = MaterialTheme.typography.bodySmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            )
                                        }
                                    }
                                }
                            }
                        }

                        // Built-in "Other..." custom answer option
                        val isCustom = qIdx in customSelected
                        Surface(
                            shape = RoundedCornerShape(10.dp),
                            color = if (isCustom) {
                                MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.55f)
                            } else {
                                MaterialTheme.colorScheme.surface.copy(alpha = 0.55f)
                            },
                            border = BorderStroke(
                                width = if (isCustom) 1.5.dp else 1.dp,
                                color = if (isCustom) {
                                    MaterialTheme.colorScheme.primary
                                } else {
                                    MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f)
                                },
                            ),
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable {
                                    if (q.multiSelect) {
                                        customSelected = if (isCustom) customSelected - qIdx else customSelected + qIdx
                                    } else {
                                        selectedMap = selectedMap - qIdx
                                        customSelected = customSelected + qIdx
                                    }
                                },
                        ) {
                            Column(modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp)) {
                                Row(
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    if (q.multiSelect) {
                                        Checkbox(checked = isCustom, onCheckedChange = null)
                                    } else {
                                        RadioButton(selected = isCustom, onClick = null)
                                    }
                                    Text(
                                        text = "Other…",
                                        style = MaterialTheme.typography.bodyMedium,
                                    )
                                }
                                if (isCustom) {
                                    OutlinedTextField(
                                        value = customTexts[qIdx].orEmpty(),
                                        onValueChange = { customTexts = customTexts + (qIdx to it) },
                                        placeholder = { Text("Type your answer…") },
                                        singleLine = true,
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .padding(top = 6.dp),
                                    )
                                }
                            }
                        }
                    }
                }

                val answers = collectAnswers()
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Button(
                        enabled = answers.isNotEmpty(),
                        onClick = { onRespond(item.requestId, submitOption, answers) },
                    ) {
                        Text(submitOption?.name ?: "Submit")
                    }
                    OutlinedButton(
                        onClick = { onRespond(item.requestId, cancelOption, emptyMap()) },
                    ) {
                        Text(cancelOption?.name ?: "Cancel")
                    }
                }
            }
        }
    }
}
