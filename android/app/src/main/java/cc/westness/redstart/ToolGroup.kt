package cc.westness.redstart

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
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.ExpandMore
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

internal fun summarizeToolGroup(entries: List<IndexedTimelineItem>): Pair<String, Int> {
    var reads = 0
    var edits = 0
    var cmds = 0
    var others = 0
    for (entry in entries) {
        val tool = entry.item as? TimelineItem.Tool ?: continue
        when (classifyTool(tool)) {
            ToolCategory.READ -> reads++
            ToolCategory.EDIT -> edits++
            ToolCategory.COMMAND -> cmds++
            ToolCategory.OTHER -> others++
        }
    }
    val parts = mutableListOf<String>()
    if (reads > 0) parts += if (reads == 1) "Read 1 file" else "Read $reads files"
    if (edits > 0) parts += if (edits == 1) "Edited 1 file" else "Edited $edits files"
    if (cmds > 0) parts += if (cmds == 1) "Ran 1 command" else "Ran $cmds commands"
    if (others > 0) parts += if (others == 1) "1 tool" else "$others tools"
    val total = reads + edits + cmds + others
    val summary = if (parts.isEmpty()) "${entries.size} steps" else parts.joinToString(" · ")
    return summary to total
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

private fun isCollapsibleTimelineItem(
    item: TimelineItem,
    index: Int,
    lastIndex: Int,
    isGenerating: Boolean,
    lastUserIdx: Int,
    expandedTopLevelIds: Set<String> = emptySet(),
): Boolean {
    if (item.id in expandedTopLevelIds) return false
    return when (item) {
        is TimelineItem.Permission -> false
        is TimelineItem.Chat -> {
            // Only collapse completed thought-only agent steps sitting in a tool run.
            item.sender == "Agent" &&
                item.body.isBlank() &&
                item.thought.isNotBlank() &&
                !(isGenerating && index == lastIndex)
        }
        is TimelineItem.Tool -> {
            val status = item.status.trim().lowercase()
            val isDone = status == "completed" || status == "cancelled" || status == "canceled"
            if (!isDone) {
                false
            } else {
                val detail = item.detail?.takeIf { it.isNotBlank() }
                val wellKnown = parseWellKnownToolDetail(item.title, detail)
                val unansweredQuestion = wellKnown is WellKnownToolView.QuestionPrompt &&
                    index >= lastUserIdx && status != "completed"
                !unansweredQuestion
            }
        }
    }
}

internal fun groupTimelineItems(
    items: List<TimelineItem>,
    isGenerating: Boolean,
    lastUserIdx: Int,
    expandedTopLevelIds: Set<String> = emptySet(),
): List<TimelineDisplayEntry> {
    if (items.isEmpty()) return emptyList()
    val out = ArrayList<TimelineDisplayEntry>(items.size)
    val run = mutableListOf<IndexedTimelineItem>()
    val lastIdx = items.lastIndex

    fun flushRun() {
        if (run.isEmpty()) return
        val toolCount = run.count { it.item is TimelineItem.Tool }
        if (toolCount >= 2) {
            val (summary, count) = summarizeToolGroup(run)
            // Anchor group key to its first item so appending new tools never collapses an open group.
            val key = "grp:${run.first().item.id}"
            out.add(TimelineDisplayEntry.ActivityGroup(key, run.toList(), summary, count))
        } else {
            run.forEach { out.add(TimelineDisplayEntry.Single(it)) }
        }
        run.clear()
    }

    items.forEachIndexed { idx, item ->
        if (isCollapsibleTimelineItem(item, idx, lastIdx, isGenerating, lastUserIdx, expandedTopLevelIds)) {
            run.add(IndexedTimelineItem(idx, item))
        } else {
            flushRun()
            out.add(TimelineDisplayEntry.Single(IndexedTimelineItem(idx, item)))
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
                Icon(
                    imageVector = Icons.Default.Check,
                    contentDescription = "Completed",
                    tint = Color(0xFF4ADE80),
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = group.summary,
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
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
                Icon(
                    imageVector = if (expanded) Icons.Default.ExpandLess else Icons.Default.ExpandMore,
                    contentDescription = if (expanded) "Collapse group" else "Expand group",
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(18.dp),
                )
            }
            if (expanded) {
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
                                    is TimelineItem.Chat -> ChatMessageCard(
                                        item = child,
                                        isLive = false,
                                        isSpeakingThis = false,
                                        onToggleSpeak = null,
                                    )
                                    is TimelineItem.Permission -> Unit
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
