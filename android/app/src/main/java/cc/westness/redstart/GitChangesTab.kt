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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowDownward
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@Composable
internal fun GitChangesTab(
    gitStatus: GitStatusUi?,
    onOpenDiff: (String) -> Unit,
) {
    if (gitStatus == null) {
        Text(
            text = "Loading git status…",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(20.dp),
        )
        return
    }
    if (!gitStatus.isRepo) {
        Text(
            text = "This directory is not a git repository.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(20.dp),
        )
        return
    }

    val isDark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val addColor = gitChangeColor(GitChangeKind.ADDED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    val delColor = gitChangeColor(GitChangeKind.DELETED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    val modColor = gitChangeColor(GitChangeKind.MODIFIED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)

    Column(modifier = Modifier.fillMaxWidth()) {
        GitChangesBranchHeader(
            gitStatus = gitStatus,
            addColor = addColor,
            modColor = modColor,
        )
        if (gitStatus.files.isEmpty()) {
            Text(
                text = "Working tree clean.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
            )
            return
        }
        GitChangesSummaryBar(
            fileCount = gitStatus.files.size,
            totalAdded = gitStatus.files.sumOf { it.added },
            totalRemoved = gitStatus.files.sumOf { it.removed },
            addColor = addColor,
            delColor = delColor,
        )
        LazyColumn(modifier = Modifier.fillMaxWidth()) {
            itemsIndexed(
                items = gitStatus.files,
                key = { idx, file -> "${file.path}\u0000${file.status}\u0000${file.staged}\u0000$idx" },
            ) { _, file ->
                GitChangeFileRow(
                    file = file,
                    addColor = addColor,
                    delColor = delColor,
                    onClick = { onOpenDiff(file.path) },
                )
            }
        }
    }
}

@Composable
private fun GitChangesBranchHeader(
    gitStatus: GitStatusUi,
    addColor: Color,
    modColor: Color,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 20.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = GitBranchIcon,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.primary,
            modifier = Modifier.size(16.dp),
        )
        Text(
            text = gitStatus.branch ?: "HEAD",
            style = MaterialTheme.typography.labelLarge.copy(fontFamily = FontFamily.Monospace),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false),
        )
        if (gitStatus.ahead > 0) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(2.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Default.ArrowUpward,
                    contentDescription = "Commits ahead",
                    tint = addColor,
                    modifier = Modifier.size(13.dp),
                )
                Text(
                    text = "${gitStatus.ahead}",
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = addColor,
                )
            }
        }
        if (gitStatus.behind > 0) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(2.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Default.ArrowDownward,
                    contentDescription = "Commits behind",
                    tint = modColor,
                    modifier = Modifier.size(13.dp),
                )
                Text(
                    text = "${gitStatus.behind}",
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = modColor,
                )
            }
        }
    }
}

@Composable
private fun GitChangesSummaryBar(
    fileCount: Int,
    totalAdded: Int,
    totalRemoved: Int,
    addColor: Color,
    delColor: Color,
) {
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 2.dp),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 10.dp, vertical = 6.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "$fileCount file${if (fileCount == 1) "" else "s"}",
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (totalAdded > 0 || totalRemoved > 0) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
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

@Composable
private fun GitChangeFileRow(
    file: GitFileChangeUi,
    addColor: Color,
    delColor: Color,
    onClick: () -> Unit,
) {
    val isDeleted = classifyGitStatus(file.status) == GitChangeKind.DELETED
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .padding(horizontal = 18.dp, vertical = 9.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        GitFileStatusIcon(status = file.status, size = 16.dp)
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(1.dp),
        ) {
            LeadingTruncatedPathText(
                path = file.path,
                isDeleted = isDeleted,
                modifier = Modifier.fillMaxWidth(),
            )
            if (!file.oldPath.isNullOrBlank()) {
                Text(
                    text = "← ${file.oldPath}",
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.StartEllipsis,
                )
            }
        }
        GitFileStatTrailing(file = file, addColor = addColor, delColor = delColor)
    }
}

@Composable
private fun GitFileStatTrailing(
    file: GitFileChangeUi,
    addColor: Color,
    delColor: Color,
) {
    if (file.binary) {
        Surface(
            shape = RoundedCornerShape(4.dp),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            color = MaterialTheme.colorScheme.surface,
        ) {
            Text(
                text = "BIN",
                style = MaterialTheme.typography.labelSmall.copy(
                    fontFamily = FontFamily.Monospace,
                    fontWeight = FontWeight.Bold,
                ),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp),
            )
        }
        return
    }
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
