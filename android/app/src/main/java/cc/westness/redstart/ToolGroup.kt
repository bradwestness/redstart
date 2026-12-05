package cc.westness.redstart

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

internal class TimelineExpansionState(
    private val onUserExpand: () -> Unit = {},
) {
    private val expandedIds = mutableStateMapOf<String, Boolean>()
    private val topLevelIds = mutableStateMapOf<String, Boolean>()

    val expandedTopLevelKeys: Set<String>
        get() = topLevelIds.keys.toSet()

    fun isExpanded(id: String): Boolean = expandedIds[id] == true

    fun toggle(id: String, isTopLevel: Boolean) {
        val next = expandedIds[id] != true
        if (next) {
            expandedIds[id] = true
            if (isTopLevel) topLevelIds[id] = true
            onUserExpand()
        } else {
            expandedIds.remove(id)
            topLevelIds.remove(id)
        }
    }
}

internal val LocalTimelineExpansionState = compositionLocalOf<TimelineExpansionState?> { null }
internal val LocalTimelineIsTopLevel = staticCompositionLocalOf { true }

@Composable
internal fun rememberTimelineCardExpanded(id: String): Pair<Boolean, () -> Unit> {
    val expansionState = LocalTimelineExpansionState.current
    val isTopLevel = LocalTimelineIsTopLevel.current
    var localExpanded by rememberSaveable(id) { mutableStateOf(false) }
    val expanded = expansionState?.isExpanded(id) ?: localExpanded
    val toggle = {
        if (expansionState != null) expansionState.toggle(id, isTopLevel) else localExpanded = !localExpanded
    }
    return expanded to toggle
}

internal data class IndexedTimelineItem(
    val index: Int,
    val item: TimelineItem,
    val splitThought: Boolean = false,
)

internal enum class ActivityGroupStatus { ACTIVE, DONE, ERROR }

internal data class ToolGroupSummary(
    val summary: String,
    val toolCount: Int,
    val status: ActivityGroupStatus,
)

internal sealed interface TimelineDisplayEntry {
    val stableKey: String

    data class Single(
        val entry: IndexedTimelineItem,
    ) : TimelineDisplayEntry {
        override val stableKey: String get() = entry.item.id
    }

    data class ActivityGroup(
        override val stableKey: String,
        val entries: List<IndexedTimelineItem>,
        val summary: String,
        val toolCount: Int,
        val status: ActivityGroupStatus = ActivityGroupStatus.DONE,
    ) : TimelineDisplayEntry
}

private enum class ToolCategory { READ, EDIT, COMMAND, OTHER }

private val EDIT_KINDS = setOf("edit", "write", "delete")
private val EDIT_PREFIXES = listOf("edit ", "write ", "create ", "patch ", "modify ", "delete ")
private val READ_KINDS = setOf("read", "search", "list")
private val READ_PREFIXES = listOf("file ", "read ", "view ", "list ", "find ", "search ")
private val CMD_KINDS = setOf("execute", "bash", "shell", "command")
private val CMD_PREFIXES = listOf("run ", "exec ", "grep ", "git ", "cargo ", "bash ", "./", "sh ")

private fun classifyTool(item: TimelineItem.Tool): ToolCategory {
    val kind = item.kind?.trim()?.lowercase().orEmpty()
    val title = item.title.trim().lowercase()
    return when {
        kind in EDIT_KINDS || EDIT_PREFIXES.any { title.startsWith(it) } -> ToolCategory.EDIT
        kind in READ_KINDS || READ_PREFIXES.any { title.startsWith(it) } -> ToolCategory.READ
        kind in CMD_KINDS || CMD_PREFIXES.any { title.startsWith(it) } -> ToolCategory.COMMAND
        else -> ToolCategory.OTHER
    }
}

private fun isToolDoneStatus(status: String): Boolean {
    val norm = status.trim().lowercase()
    return norm == "completed" || norm == "cancelled" || norm == "canceled" || norm == "failed" || norm == "error"
}

private fun isToolFailedStatus(status: String): Boolean {
    val norm = status.trim().lowercase()
    return norm == "failed" || norm == "error"
}

private class ToolGroupCounts {
    var reads: Int = 0
    var edits: Int = 0
    var cmds: Int = 0
    var others: Int = 0
    var failed: Int = 0
    var thoughts: Int = 0
    var totalTools: Int = 0
    var activeTool: TimelineItem.Tool? = null

    fun record(item: TimelineItem) {
        when (item) {
            is TimelineItem.Tool -> recordTool(item)
            is TimelineItem.Chat -> if (item.thought.isNotBlank()) thoughts++
            is TimelineItem.Permission, is TimelineItem.Elicitation, is TimelineItem.SystemDivider, is TimelineItem.Subagent -> Unit
        }
    }

    private fun recordTool(tool: TimelineItem.Tool) {
        totalTools++
        if (isToolFailedStatus(tool.status)) failed++
        if (!isToolDoneStatus(tool.status)) {
            activeTool = tool
            return
        }
        when (classifyTool(tool)) {
            ToolCategory.READ -> reads++
            ToolCategory.EDIT -> edits++
            ToolCategory.COMMAND -> cmds++
            ToolCategory.OTHER -> others++
        }
    }
}

internal fun summarizeToolGroup(
    entries: List<IndexedTimelineItem>,
    isGenerating: Boolean = false,
    lastIdx: Int = -1,
): ToolGroupSummary {
    val counts = ToolGroupCounts()
    for (entry in entries) counts.record(entry.item)
    val lastEntry = entries.lastOrNull()
    val isThinking = isGenerating &&
        counts.activeTool == null &&
        lastEntry != null &&
        !lastEntry.splitThought &&
        lastEntry.item is TimelineItem.Chat &&
        lastEntry.index == lastIdx
    val parts = buildToolGroupSummaryParts(counts, isThinking)
    val summary = when {
        parts.isNotEmpty() -> parts.joinToString(" · ")
        counts.thoughts > 0 -> if (counts.thoughts == 1) "Thought" else "Thought (${counts.thoughts})"
        else -> "${entries.size} steps"
    }
    val status = when {
        counts.activeTool != null || isThinking -> ActivityGroupStatus.ACTIVE
        counts.failed > 0 -> ActivityGroupStatus.ERROR
        else -> ActivityGroupStatus.DONE
    }
    return ToolGroupSummary(summary = summary, toolCount = counts.totalTools, status = status)
}

private fun buildToolGroupSummaryParts(
    counts: ToolGroupCounts,
    isThinking: Boolean,
): List<String> {
    val parts = mutableListOf<String>()
    if (counts.reads > 0) parts += if (counts.reads == 1) "Read 1 file" else "Read ${counts.reads} files"
    if (counts.edits > 0) parts += if (counts.edits == 1) "Edited 1 file" else "Edited ${counts.edits} files"
    if (counts.cmds > 0) parts += if (counts.cmds == 1) "Ran 1 command" else "Ran ${counts.cmds} commands"
    if (counts.others > 0) parts += if (counts.others == 1) "1 tool" else "${counts.others} tools"
    val active = counts.activeTool
    if (active != null) {
        parts += formatCompactToolTitle(active.title).ifBlank { "Running tool…" }
    } else if (isThinking) {
        parts += "Thinking…"
    }
    if (counts.failed > 0 && active == null) {
        parts += "${counts.failed} failed"
    }
    return parts
}

internal fun formatCompactToolTitle(rawTitle: String): String {
    val trimmed = rawTitle.trim()
    if (!trimmed.contains('/') && !trimmed.contains('\\')) return trimmed
    val verbPrefixes = listOf("File ", "Read ", "Edit ", "Write ", "Create ", "View ", "Delete ", "Patch ")
    val prefix = verbPrefixes.firstOrNull { trimmed.startsWith(it, ignoreCase = true) }.orEmpty()
    val candidate = trimmed.removePrefix(prefix).trim()
    if (candidate.contains(' ') && !candidate.startsWith("/") && !candidate.startsWith("~")) return trimmed
    val normalized = candidate.replace('\\', '/').trimEnd('/')
    val parts = normalized.split('/').filter { it.isNotEmpty() }
    if (parts.size < 2) return trimmed
    val fileName = parts.last()
    val parent = parts[parts.size - 2]
    val hint = if (parts.size > 2) "…/$parent" else parent
    return if (prefix.isNotEmpty()) "$prefix$fileName · $hint" else "$fileName · $hint"
}

private fun isUnansweredQuestionTool(
    item: TimelineItem.Tool,
    index: Int,
    lastUserIdx: Int,
): Boolean {
    val status = item.status.trim().lowercase()
    if (status == "completed" || index < lastUserIdx) return false
    val detail = item.detail?.takeIf { it.isNotBlank() }
    return parseWellKnownToolDetail(item.title, detail) is WellKnownToolView.QuestionPrompt
}

internal fun groupTimelineItems(
    items: List<TimelineItem>,
    isGenerating: Boolean,
    lastUserIdx: Int,
): List<TimelineDisplayEntry> {
    if (items.isEmpty()) return emptyList()
    val out = ArrayList<TimelineDisplayEntry>(items.size)
    val run = mutableListOf<IndexedTimelineItem>()
    val lastIdx = items.lastIndex

    fun flushRun() {
        if (run.isEmpty()) return
        val meta = summarizeToolGroup(run, isGenerating, lastIdx)
        // Anchor group key to its first work step so thoughts/tools start grouped and never flicker.
        val key = "grp:${run.first().item.id}"
        out.add(TimelineDisplayEntry.ActivityGroup(key, run.toList(), meta.summary, meta.toolCount, meta.status))
        run.clear()
    }

    items.forEachIndexed { idx, item ->
        when (item) {
            is TimelineItem.Permission, is TimelineItem.Elicitation, is TimelineItem.SystemDivider, is TimelineItem.Subagent -> {
                flushRun()
                out.add(TimelineDisplayEntry.Single(IndexedTimelineItem(idx, item)))
            }
            is TimelineItem.Tool -> {
                if (isUnansweredQuestionTool(item, idx, lastUserIdx)) {
                    flushRun()
                    out.add(TimelineDisplayEntry.Single(IndexedTimelineItem(idx, item)))
                } else {
                    run.add(IndexedTimelineItem(idx, item))
                }
            }
            is TimelineItem.Chat -> {
                val isAgentThought = item.sender == "Agent" && item.thought.isNotBlank()
                when {
                    isAgentThought && item.body.isBlank() -> {
                        run.add(IndexedTimelineItem(idx, item))
                    }
                    isAgentThought -> {
                        run.add(IndexedTimelineItem(idx, item.copy(body = ""), splitThought = true))
                        flushRun()
                        out.add(TimelineDisplayEntry.Single(IndexedTimelineItem(idx, item.copy(thought = ""))))
                    }
                    else -> {
                        flushRun()
                        out.add(TimelineDisplayEntry.Single(IndexedTimelineItem(idx, item)))
                    }
                }
            }
        }
    }
    flushRun()
    return out
}

@Composable
internal fun ToolGroupCard(
    group: TimelineDisplayEntry.ActivityGroup,
    sessionCwd: String,
    lastUserIdx: Int,
    isAgentGenerating: Boolean,
    onAnswerQuestion: (String) -> Unit,
    loadMediaBytes: suspend (String, String) -> ByteArray?,
) {
    val expansionState = LocalTimelineExpansionState.current
    var localExpanded by rememberSaveable(group.stableKey) { mutableStateOf(false) }
    val expanded = expansionState?.isExpanded(group.stableKey) ?: localExpanded
    val onToggle = {
        if (expansionState != null) {
            expansionState.toggle(group.stableKey, isTopLevel = false)
        } else {
            localExpanded = !localExpanded
        }
    }

    Surface(
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.32f),
        shape = RoundedCornerShape(10.dp),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable(onClick = onToggle)
                    .padding(horizontal = 12.dp, vertical = 9.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                when (group.status) {
                    ActivityGroupStatus.ACTIVE -> CircularProgressIndicator(
                        modifier = Modifier.size(14.dp),
                        strokeWidth = 2.dp,
                        color = MaterialTheme.colorScheme.primary,
                    )
                    ActivityGroupStatus.ERROR -> Icon(
                        imageVector = Icons.Default.ErrorOutline,
                        contentDescription = "Failed",
                        tint = Color(0xFFF87171),
                        modifier = Modifier.size(16.dp),
                    )
                    ActivityGroupStatus.DONE -> Icon(
                        imageVector = Icons.Default.Check,
                        contentDescription = "Completed",
                        tint = Color(0xFF4ADE80),
                        modifier = Modifier.size(16.dp),
                    )
                }
                Text(
                    text = group.summary,
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (group.toolCount > 0) {
                    Surface(
                        shape = RoundedCornerShape(999.dp),
                        color = MaterialTheme.colorScheme.surface,
                        border = BorderStroke(0.5.dp, MaterialTheme.colorScheme.outlineVariant),
                    ) {
                        Text(
                            text = "${group.toolCount}",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                        )
                    }
                }
                RotatingChevron(
                    expanded = expanded,
                    contentDescription = if (expanded) "Collapse group" else "Expand group",
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            AnimatedVisibility(
                visible = expanded,
                enter = RedstartMotion.expandEnter(),
                exit = RedstartMotion.expandExit(),
            ) {
                CompositionLocalProvider(LocalTimelineIsTopLevel provides false) {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(start = 8.dp, end = 8.dp, bottom = 8.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        group.entries.forEach { entry ->
                            key(entry.item.id) {
                                when (val child = entry.item) {
                                    is TimelineItem.Tool -> ToolCallCard(
                                        item = child,
                                        sessionCwd = sessionCwd,
                                        hasSubsequentUserMessage = entry.index < lastUserIdx,
                                        isAgentGenerating = isAgentGenerating,
                                        onAnswerQuestion = onAnswerQuestion,
                                        loadMediaBytes = loadMediaBytes,
                                    )
                                    is TimelineItem.Chat -> if (child.body.isBlank() && child.thought.isNotBlank()) {
                                        GroupThoughtCard(
                                            thought = child.thought,
                                            showLabel = group.toolCount > 0,
                                        )
                                    } else {
                                        ChatMessageCard(
                                            item = child,
                                            isLive = false,
                                            isSpeakingThis = false,
                                            onToggleSpeak = null,
                                        )
                                    }
                                    is TimelineItem.Permission, is TimelineItem.Elicitation, is TimelineItem.SystemDivider, is TimelineItem.Subagent -> Unit
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun GroupThoughtCard(
    thought: String,
    showLabel: Boolean,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.25f),
        shape = RoundedCornerShape(8.dp),
        border = BorderStroke(0.5.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 10.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            if (showLabel) {
                Text(
                    text = "Thought",
                    style = MaterialTheme.typography.labelSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Text(
                text = thought,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}
