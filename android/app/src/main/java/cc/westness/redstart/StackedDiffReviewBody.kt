package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.CheckBox
import androidx.compose.material.icons.filled.CheckBoxOutlineBlank
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

internal const val MAX_INITIAL_FILE_JUMP_PILLS = 40

/**
 * Stacked PR-style multi-file diff viewer shared by Android Commit Detail and Working-Tree /
 * Local Branch Compare reviews:
 * - Clickable file-jump pills with semantic icons and diffstats
 * - Collapsible per-file cards with Copy path, File History, and Viewed checkbox
 * - Dual old|new line-number gutter via [StructuredDiffTable]
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun StackedDiffReviewBody(
    scopeKey: String,
    files: List<CommitFileStatUi>,
    diffContent: String,
    highlight: SemanticHighlightUi?,
    truncated: Boolean,
    truncatedLabel: String,
    emptyLabel: String,
    headerContent: @Composable (viewedCount: Int, totalCount: Int) -> Unit,
    onOpenFileHistory: ((String) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val fileSections = remember(diffContent, highlight) { splitUnifiedDiffByFile(diffContent, highlight) }
    val statsByPath = remember(files) { files.associateBy { it.path } }
    var collapsedPaths by remember(scopeKey) { mutableStateOf(emptySet<String>()) }
    var viewedPaths by remember(scopeKey) { mutableStateOf(emptySet<String>()) }
    val listState = rememberLazyListState()
    val scope = rememberCoroutineScope()
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val isDark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val addColor = gitChangeColor(GitChangeKind.ADDED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    val delColor = gitChangeColor(GitChangeKind.DELETED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    val sectionIndexByPath = remember(fileSections) {
        buildMap {
            fileSections.forEachIndexed { idx, s -> putIfAbsent(s.path, idx) }
        }
    }
    val viewedCount = fileSections.count { it.path in viewedPaths }

    LazyColumn(
        state = listState,
        modifier = modifier.fillMaxWidth().padding(horizontal = 12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        item(key = "header") {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                headerContent(viewedCount, fileSections.size)
                if (files.isNotEmpty()) {
                    FileJumpPillsBar(
                        scopeKey = scopeKey,
                        files = files,
                        availablePaths = sectionIndexByPath.keys,
                        viewedPaths = viewedPaths,
                        addColor = addColor,
                        delColor = delColor,
                        onSelectFile = { path ->
                            val idx = sectionIndexByPath[path] ?: return@FileJumpPillsBar
                            collapsedPaths = collapsedPaths - path
                            scope.launch { listState.animateScrollToItem(idx + 1) }
                        },
                    )
                }
            }
        }

        if (fileSections.isEmpty()) {
            item(key = "empty") {
                Text(
                    text = emptyLabel,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(vertical = 8.dp),
                )
            }
        } else {
            itemsIndexed(fileSections, key = { idx, s -> "diff:$idx:${s.path}" }) { _, section ->
                val stat = statsByPath[section.path]
                val isViewed = section.path in viewedPaths
                val isCollapsed = section.path in collapsedPaths
                CollapsibleDiffFileCard(
                    section = section,
                    stat = stat,
                    isCollapsed = isCollapsed,
                    isViewed = isViewed,
                    addColor = addColor,
                    delColor = delColor,
                    onToggleCollapse = {
                        collapsedPaths = if (isCollapsed) collapsedPaths - section.path else collapsedPaths + section.path
                    },
                    onToggleViewed = {
                        if (isViewed) {
                            viewedPaths = viewedPaths - section.path
                            collapsedPaths = collapsedPaths - section.path
                        } else {
                            viewedPaths = viewedPaths + section.path
                            collapsedPaths = collapsedPaths + section.path
                        }
                    },
                    onCopyPath = { clipboard.setText(AnnotatedString(section.path)) },
                    onOpenHistory = onOpenFileHistory?.let { cb -> { cb(section.path) } },
                )
            }
        }

        if (truncated) {
            item(key = "trunc") {
                Text(
                    text = truncatedLabel,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(bottom = 8.dp),
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun FileJumpPillsBar(
    scopeKey: String,
    files: List<CommitFileStatUi>,
    availablePaths: Set<String>,
    viewedPaths: Set<String>,
    addColor: Color,
    delColor: Color,
    onSelectFile: (String) -> Unit,
) {
    var visibleLimit by remember(scopeKey) { mutableIntStateOf(MAX_INITIAL_FILE_JUMP_PILLS) }
    val visibleFiles = if (files.size <= visibleLimit) files else files.take(visibleLimit)
    val remaining = (files.size - visibleFiles.size).coerceAtLeast(0)

    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        visibleFiles.forEach { file ->
            FileJumpPill(
                file = file,
                isAvailable = file.path in availablePaths,
                isViewed = file.path in viewedPaths,
                addColor = addColor,
                delColor = delColor,
                onSelectFile = onSelectFile,
            )
        }
        if (remaining > 0) {
            val step = remaining.coerceAtMost(MAX_INITIAL_FILE_JUMP_PILLS)
            val label = when {
                remaining == 1 -> "Show 1 more file…"
                remaining <= MAX_INITIAL_FILE_JUMP_PILLS -> "Show $remaining more files…"
                else -> "Show $step more ($remaining remaining)…"
            }
            FileJumpTogglePill(label = label, onClick = { visibleLimit += step })
        }
        if (visibleLimit > MAX_INITIAL_FILE_JUMP_PILLS && files.size > MAX_INITIAL_FILE_JUMP_PILLS) {
            FileJumpTogglePill(label = "Show fewer", onClick = { visibleLimit = MAX_INITIAL_FILE_JUMP_PILLS })
        }
    }
}

@Composable
private fun FileJumpPill(
    file: CommitFileStatUi,
    isAvailable: Boolean,
    isViewed: Boolean,
    addColor: Color,
    delColor: Color,
    onSelectFile: (String) -> Unit,
) {
    val st = file.status ?: if (file.added > 0 && file.removed == 0) "A" else "M"
    val leaf = splitLeadingPath(file.path).second
    val pillAlpha = when {
        !isAvailable -> 0.45f
        isViewed -> 0.65f
        else -> 1f
    }
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier
            .alpha(pillAlpha)
            .clickable(enabled = isAvailable) { onSelectFile(file.path) },
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 7.dp, vertical = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(5.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            GitFileStatusIcon(status = st, size = 13.dp)
            Text(
                text = leaf,
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (file.binary) {
                Text(
                    text = "BIN",
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else {
                if (file.added > 0) {
                    Text(
                        text = "+${file.added}",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = addColor,
                    )
                }
                if (file.removed > 0) {
                    Text(
                        text = "-${file.removed}",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = delColor,
                    )
                }
            }
        }
    }
}

@Composable
private fun FileJumpTogglePill(
    label: String,
    onClick: () -> Unit,
) {
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = MaterialTheme.colorScheme.surfaceVariant,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.clickable(onClick = onClick),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Medium),
            color = MaterialTheme.colorScheme.primary,
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
        )
    }
}

@Composable
private fun CollapsibleDiffFileCard(
    section: DiffFileSection,
    stat: CommitFileStatUi?,
    isCollapsed: Boolean,
    isViewed: Boolean,
    addColor: Color,
    delColor: Color,
    onToggleCollapse: () -> Unit,
    onToggleViewed: () -> Unit,
    onCopyPath: () -> Unit,
    onOpenHistory: (() -> Unit)?,
) {
    val statusCode = stat?.status ?: section.inferredStatus ?: "M"
    val oldPath = (stat?.oldPath ?: section.oldPath)?.takeIf { it != section.path }

    Surface(
        shape = RoundedCornerShape(10.dp),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        color = MaterialTheme.colorScheme.surface,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            DiffFileCardHeader(
                path = section.path,
                oldPath = oldPath,
                statusCode = statusCode,
                stat = stat,
                isCollapsed = isCollapsed,
                isViewed = isViewed,
                addColor = addColor,
                delColor = delColor,
                onToggleCollapse = onToggleCollapse,
                onToggleViewed = onToggleViewed,
                onCopyPath = onCopyPath,
                onOpenHistory = onOpenHistory,
            )
            if (!isCollapsed) {
                HorizontalDivider()
                StructuredDiffTable(
                    patch = section.patch,
                    highlight = section.highlight,
                )
            }
        }
    }
}

@Composable
private fun DiffFileCardHeader(
    path: String,
    oldPath: String?,
    statusCode: String,
    stat: CommitFileStatUi?,
    isCollapsed: Boolean,
    isViewed: Boolean,
    addColor: Color,
    delColor: Color,
    onToggleCollapse: () -> Unit,
    onToggleViewed: () -> Unit,
    onCopyPath: () -> Unit,
    onOpenHistory: (() -> Unit)?,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onToggleCollapse)
            .padding(horizontal = 8.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = if (isCollapsed) {
                Icons.AutoMirrored.Filled.KeyboardArrowRight
            } else {
                Icons.Default.KeyboardArrowDown
            },
            contentDescription = if (isCollapsed) "Expand file diff" else "Collapse file diff",
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(16.dp),
        )
        GitFileStatusIcon(status = statusCode, size = 15.dp)
        Column(modifier = Modifier.weight(1f)) {
            LeadingTruncatedPathText(
                path = path,
                isDeleted = classifyGitStatus(statusCode) == GitChangeKind.DELETED,
                modifier = Modifier.fillMaxWidth(),
            )
            if (!oldPath.isNullOrBlank()) {
                Text(
                    text = "from $oldPath",
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.StartEllipsis,
                )
            }
        }
        DiffFileCardStats(stat = stat, addColor = addColor, delColor = delColor)
        DiffFileCardActions(
            path = path,
            isViewed = isViewed,
            addColor = addColor,
            onCopyPath = onCopyPath,
            onOpenHistory = onOpenHistory,
            onToggleViewed = onToggleViewed,
        )
    }
}

@Composable
private fun DiffFileCardStats(
    stat: CommitFileStatUi?,
    addColor: Color,
    delColor: Color,
) {
    if (stat == null) return
    if (stat.binary) {
        Text(
            text = "BIN",
            style = MaterialTheme.typography.labelSmall.copy(
                fontFamily = FontFamily.Monospace,
                fontWeight = FontWeight.Bold,
            ),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        return
    }
    if (stat.added > 0) {
        Text(
            text = "+${stat.added}",
            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
            color = addColor,
        )
    }
    if (stat.removed > 0) {
        Text(
            text = "-${stat.removed}",
            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
            color = delColor,
        )
    }
}

@Composable
private fun DiffFileCardActions(
    path: String,
    isViewed: Boolean,
    addColor: Color,
    onCopyPath: () -> Unit,
    onOpenHistory: (() -> Unit)?,
    onToggleViewed: () -> Unit,
) {
    var justCopied by remember(path) { mutableStateOf(false) }
    LaunchedEffect(justCopied) {
        if (justCopied) {
            delay(1100)
            justCopied = false
        }
    }
    IconButton(
        onClick = {
            onCopyPath()
            justCopied = true
        },
        modifier = Modifier.size(28.dp),
    ) {
        Icon(
            imageVector = if (justCopied) Icons.Default.Check else Icons.Default.ContentCopy,
            contentDescription = "Copy path",
            tint = if (justCopied) addColor else MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(14.dp),
        )
    }
    if (onOpenHistory != null) {
        IconButton(onClick = onOpenHistory, modifier = Modifier.size(28.dp)) {
            Icon(
                imageVector = Icons.Default.History,
                contentDescription = "File git history",
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(14.dp),
            )
        }
    }
    IconButton(onClick = onToggleViewed, modifier = Modifier.size(28.dp)) {
        Icon(
            imageVector = if (isViewed) Icons.Default.CheckBox else Icons.Default.CheckBoxOutlineBlank,
            contentDescription = if (isViewed) "Mark unviewed" else "Mark viewed",
            tint = if (isViewed) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(16.dp),
        )
    }
}
