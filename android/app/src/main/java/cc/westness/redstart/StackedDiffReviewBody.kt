package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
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

private fun normalizedFilterSet(filterPaths: List<String>?): Set<String>? =
    filterPaths
        ?.map { InlineDiffReviewLogic.normalizeDiffPath(it) }
        ?.filter { it.isNotEmpty() }
        ?.toSet()
        ?.takeIf { it.isNotEmpty() }

internal fun filterCommitFileStats(
    files: List<CommitFileStatUi>,
    filterPaths: List<String>?,
): List<CommitFileStatUi> {
    val allowed = normalizedFilterSet(filterPaths) ?: return files
    return files.filter { InlineDiffReviewLogic.normalizeDiffPath(it.path) in allowed }
}

internal fun filterDiffFileSections(
    sections: List<DiffFileSection>,
    filterPaths: List<String>?,
): List<DiffFileSection> {
    val allowed = normalizedFilterSet(filterPaths) ?: return sections
    return sections.filter { InlineDiffReviewLogic.normalizeDiffPath(it.path) in allowed }
}

/**
 * Stacked PR-style multi-file diff viewer shared by Android Commit Detail and Working-Tree /
 * Local Branch Compare reviews.
 */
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
    expandTargetFor: ((DiffFileSection, CommitFileStatUi?) -> DiffExpandTarget)? = null,
    onLoadDiffContext: DiffContextLoader? = null,
    onOpenFileHistory: ((String) -> Unit)? = null,
    reviewActions: InlineDiffReviewActions? = null,
    filterPaths: List<String>? = null,
    modifier: Modifier = Modifier,
) {
    val visibleFiles = remember(files, filterPaths) { filterCommitFileStats(files, filterPaths) }
    val fileSections = remember(diffContent, highlight, filterPaths) {
        filterDiffFileSections(splitUnifiedDiffByFile(diffContent, highlight), filterPaths)
    }
    val statsByPath = remember(visibleFiles) { visibleFiles.associateBy { it.path } }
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
                if (visibleFiles.isNotEmpty()) {
                    FileJumpPillsBar(
                        scopeKey = scopeKey,
                        files = visibleFiles,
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
            itemsIndexed(fileSections, key = { idx, s -> "diff:$idx:${s.path}" }) { idx, section ->
                val stat = statsByPath[section.path]
                val isViewed = section.path in viewedPaths
                val isCollapsed = section.path in collapsedPaths
                val isLastTruncated = truncated && idx == fileSections.lastIndex
                val expandTarget = expandTargetFor?.invoke(section, stat)?.let { target ->
                    if (isLastTruncated) target.copy(disableBottomExpand = true) else target
                }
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
                    expandTarget = expandTarget,
                    onLoadContext = onLoadDiffContext,
                    reviewActions = reviewActions,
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
    expandTarget: DiffExpandTarget? = null,
    onLoadContext: DiffContextLoader? = null,
    reviewActions: InlineDiffReviewActions? = null,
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
                    expandTarget = expandTarget,
                    onLoadContext = onLoadContext,
                    filePath = section.path,
                    reviewActions = reviewActions,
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
    expandTarget: DiffExpandTarget? = null,
    onLoadContext: DiffContextLoader? = null,
    reviewActions: InlineDiffReviewActions? = null,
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
