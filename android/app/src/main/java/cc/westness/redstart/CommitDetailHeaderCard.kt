package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Date

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun CommitDetailHeaderCard(
    commit: CommitDetailUi,
    viewedCount: Int = 0,
    totalFileCount: Int = 0,
    onCopyHash: () -> Unit,
    onOpenCommit: ((String) -> Unit)?,
) {
    val initials = remember(commit.author) {
        val parts = commit.author.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }
        when {
            parts.isEmpty() -> "?"
            parts.size == 1 -> parts[0].take(2).uppercase()
            else -> "${parts.first().first()}${parts.last().first()}".uppercase()
        }
    }
    val formattedDate = remember(commit.timestamp) {
        if (commit.timestamp > 0L) {
            DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT)
                .format(Date(commit.timestamp * 1000L))
        } else {
            ""
        }
    }
    val totalAdded = remember(commit.files) { commit.files.sumOf { it.added } }
    val totalRemoved = remember(commit.files) { commit.files.sumOf { it.removed } }
    val isDark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val addColor = gitChangeColor(GitChangeKind.ADDED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    val delColor = gitChangeColor(GitChangeKind.DELETED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)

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
            Text(
                text = commit.subject.ifBlank { commit.shortHash },
                style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
            )
            if (commit.body.isNotBlank()) {
                Surface(
                    shape = RoundedCornerShape(8.dp),
                    color = MaterialTheme.colorScheme.surface.copy(alpha = 0.7f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f)),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = commit.body,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.padding(10.dp),
                    )
                }
            }
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Surface(
                    shape = CircleShape,
                    color = MaterialTheme.colorScheme.primary.copy(alpha = 0.18f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.5f)),
                    modifier = Modifier.size(28.dp),
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Text(
                            text = initials,
                            style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.Bold),
                            color = MaterialTheme.colorScheme.primary,
                        )
                    }
                }
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = commit.author.ifBlank { "Unknown" },
                        style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                    )
                    if (formattedDate.isNotBlank() || commit.authorEmail.isNotBlank()) {
                        Text(
                            text = listOf(commit.authorEmail, formattedDate).filter { it.isNotBlank() }.joinToString(" · "),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                Surface(
                    shape = RoundedCornerShape(8.dp),
                    color = MaterialTheme.colorScheme.surface,
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                    modifier = Modifier.clickable(onClick = onCopyHash),
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text(
                            text = commit.shortHash,
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        )
                        Icon(
                            imageVector = Icons.Default.ContentCopy,
                            contentDescription = "Copy commit hash",
                            modifier = Modifier.size(13.dp),
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
            if (commit.parents.isNotEmpty() || commit.files.isNotEmpty()) {
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (commit.files.isNotEmpty()) {
                        Surface(
                            shape = RoundedCornerShape(6.dp),
                            color = MaterialTheme.colorScheme.surface,
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                                horizontalArrangement = Arrangement.spacedBy(5.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(
                                    text = "${commit.files.size} file${if (commit.files.size == 1) "" else "s"}",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                if (totalAdded > 0) {
                                    Text(
                                        text = "+$totalAdded",
                                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                        color = addColor,
                                    )
                                }
                                if (totalRemoved > 0) {
                                    Text(
                                        text = "-$totalRemoved",
                                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                        color = delColor,
                                    )
                                }
                                DiffStatBlocks(added = totalAdded, removed = totalRemoved)
                            }
                        }
                    }
                    if (totalFileCount > 0) {
                        Surface(
                            shape = RoundedCornerShape(6.dp),
                            color = MaterialTheme.colorScheme.surface,
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                        ) {
                            Text(
                                text = "$viewedCount/$totalFileCount viewed",
                                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                            )
                        }
                    }
                    commit.parents.forEach { parentHash ->
                        Surface(
                            shape = RoundedCornerShape(6.dp),
                            color = MaterialTheme.colorScheme.surface,
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                            modifier = Modifier.clickable(enabled = onOpenCommit != null) {
                                onOpenCommit?.invoke(parentHash)
                            },
                        ) {
                            Text(
                                text = "parent ${parentHash.take(7)}",
                                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                color = MaterialTheme.colorScheme.primary,
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun AllChangesHeaderCard(
    allChanges: GitAllChangesUi,
    viewedCount: Int,
    totalCount: Int,
    onSelectMode: (String) -> Unit,
) {
    val isDark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val addColor = gitChangeColor(GitChangeKind.ADDED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    val delColor = gitChangeColor(GitChangeKind.DELETED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    val visibleFiles = remember(allChanges) { allChanges.visibleFiles() }
    val totalAdded = remember(visibleFiles) { visibleFiles.sumOf { it.added } }
    val totalRemoved = remember(visibleFiles) { visibleFiles.sumOf { it.removed } }
    val isBranch = allChanges.mode == "branch"
    val isTurnFiltered = allChanges.isTurnFiltered

    Surface(
        shape = MaterialTheme.shapes.medium,
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                FilterChip(
                    selected = !isBranch,
                    onClick = { if (isBranch || isTurnFiltered) onSelectMode("working") },
                    label = { Text("Working tree") },
                )
                FilterChip(
                    selected = isBranch,
                    onClick = { if (!isBranch) onSelectMode("branch") },
                    label = { Text("Branch compare") },
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val rangeLabel = if (allChanges.baseRef != null && allChanges.headRef != null) {
                    "${allChanges.baseRef}...${allChanges.headRef}"
                } else if (isTurnFiltered) {
                    "Current turn · ${visibleFiles.size} file${if (visibleFiles.size == 1) "" else "s"}"
                } else {
                    "${visibleFiles.size} file${if (visibleFiles.size == 1) "" else "s"}"
                }
                Text(
                    text = rangeLabel,
                    style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (totalCount > 0) {
                    Text(
                        text = "$viewedCount/$totalCount viewed",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (visibleFiles.isNotEmpty()) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = "${visibleFiles.size} file${if (visibleFiles.size == 1) "" else "s"}",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    if (totalAdded > 0) {
                        Text(
                            text = "+$totalAdded",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = addColor,
                        )
                    }
                    if (totalRemoved > 0) {
                        Text(
                            text = "-$totalRemoved",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = delColor,
                        )
                    }
                    DiffStatBlocks(added = totalAdded, removed = totalRemoved)
                }
            }
        }
    }
}

internal const val MAX_INITIAL_FILE_JUMP_PILLS = 40

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun FileJumpPillsBar(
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
