package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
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
import androidx.compose.material.icons.automirrored.filled.List
import androidx.compose.material.icons.filled.AccountTree
import androidx.compose.material.icons.filled.ArrowDownward
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.FolderOpen
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import uniffi.redstart_core.CoreLspDiagnosticsSnapshot
import uniffi.redstart_core.CoreLspFileDiagnostics

@Composable
internal fun GitChangesBranchHeader(
    gitStatus: GitStatusUi,
    addColor: Color,
    modColor: Color,
    onOpenAllChanges: (String) -> Unit,
    onOpenBranches: (() -> Unit)? = null,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val branchClickModifier = if (onOpenBranches != null) {
            Modifier.weight(1f).clickable(onClick = onOpenBranches)
        } else {
            Modifier.weight(1f)
        }
        Row(
            modifier = branchClickModifier,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = GitBranchIcon,
                contentDescription = if (onOpenBranches != null) "Switch or create branch" else null,
                tint = MaterialTheme.colorScheme.primary,
                modifier = Modifier.size(16.dp),
            )
            Text(
                text = gitStatus.branch ?: "HEAD",
                style = MaterialTheme.typography.labelLarge.copy(fontFamily = FontFamily.Monospace),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (gitStatus.ahead > 0) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(2.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Default.ArrowUpward, contentDescription = "Commits ahead", tint = addColor, modifier = Modifier.size(13.dp))
                Text("${gitStatus.ahead}", style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace), color = addColor)
            }
        }
        if (gitStatus.behind > 0) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(2.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Default.ArrowDownward, contentDescription = "Commits behind", tint = modColor, modifier = Modifier.size(13.dp))
                Text("${gitStatus.behind}", style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace), color = modColor)
            }
        }
        if (gitStatus.files.isNotEmpty()) {
            HeaderCompactButton(label = "All diff", onClick = { onOpenAllChanges("working") })
        }
        HeaderCompactButton(label = "Branch", onClick = { onOpenAllChanges("branch") })
    }
}

@Composable
private fun HeaderCompactButton(label: String, onClick: () -> Unit) {
    Surface(
        shape = RoundedCornerShape(7.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.clickable(onClick = onClick),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurface,
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
        )
    }
}

@Composable
internal fun GitChangesFilterToolbar(
    query: String,
    treeView: Boolean,
    onQueryChange: (String) -> Unit,
    onToggleTreeView: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Surface(
            shape = RoundedCornerShape(12.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
            modifier = Modifier.weight(1f),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Default.Search,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(16.dp),
                )
                TextField(
                    value = query,
                    onValueChange = onQueryChange,
                    singleLine = true,
                    placeholder = { Text("Filter changed files…", style = MaterialTheme.typography.bodySmall) },
                    textStyle = MaterialTheme.typography.bodySmall,
                    colors = TextFieldDefaults.colors(
                        focusedContainerColor = Color.Transparent,
                        unfocusedContainerColor = Color.Transparent,
                        disabledContainerColor = Color.Transparent,
                        focusedIndicatorColor = Color.Transparent,
                        unfocusedIndicatorColor = Color.Transparent,
                        disabledIndicatorColor = Color.Transparent,
                    ),
                    modifier = Modifier.weight(1f),
                )
                if (query.isNotEmpty()) {
                    IconButton(onClick = { onQueryChange("") }, modifier = Modifier.size(26.dp)) {
                        Icon(Icons.Default.Close, contentDescription = "Clear filter", modifier = Modifier.size(15.dp))
                    }
                }
            }
        }
        IconButton(onClick = onToggleTreeView, modifier = Modifier.size(36.dp)) {
            Icon(
                imageVector = if (treeView) Icons.AutoMirrored.Filled.List else Icons.Default.AccountTree,
                contentDescription = if (treeView) "Switch to flat list view" else "Switch to folder tree view",
                tint = if (treeView) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

@Suppress("LongParameterList")
@Composable
internal fun GitChangeSectionHeader(
    label: String,
    count: Int,
    isCollapsed: Boolean,
    onToggle: () -> Unit,
    actionLabel: String? = null,
    onActionClick: (() -> Unit)? = null,
) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f),
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onToggle),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 5.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = if (isCollapsed) {
                        Icons.AutoMirrored.Filled.KeyboardArrowRight
                    } else {
                        Icons.Default.KeyboardArrowDown
                    },
                    contentDescription = if (isCollapsed) "Expand $label" else "Collapse $label",
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(15.dp),
                )
                Text(
                    text = label.uppercase(),
                    style = MaterialTheme.typography.labelSmall.copy(fontWeight = FontWeight.SemiBold),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Row(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (!actionLabel.isNullOrBlank() && onActionClick != null) {
                    HeaderCompactButton(label = actionLabel, onClick = onActionClick)
                }
                Text(
                    text = count.toString(),
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Suppress("LongParameterList")
@Composable
internal fun GitChangesSummaryBar(
    fileCount: Int,
    totalAdded: Int,
    totalRemoved: Int,
    addColor: Color,
    delColor: Color,
    workspaceDiagnostics: CoreLspDiagnosticsSnapshot? = null,
    generatedCount: Int = 0,
    generatedNoun: String = "generated",
) {
    val fileSummaryText = when {
        generatedCount > 0 && fileCount == 0 -> "$generatedCount $generatedNoun"
        generatedCount > 0 -> "$fileCount file${if (fileCount == 1) "" else "s"} ($generatedCount $generatedNoun)"
        else -> "$fileCount file${if (fileCount == 1) "" else "s"}"
    }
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
                text = fileSummaryText,
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                LspWorkspaceSummaryBadges(diagnostics = workspaceDiagnostics)
                if (totalAdded > 0 || totalRemoved > 0) {
                    if (totalAdded > 0) {
                        Text("+$totalAdded", style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace), color = addColor)
                    }
                    if (totalRemoved > 0) {
                        Text("-$totalRemoved", style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace), color = delColor)
                    }
                    DiffStatBlocks(added = totalAdded, removed = totalRemoved)
                }
            }
        }
    }
}

@Composable
internal fun GitChangeTreeDirRow(
    row: ChangedTreeRow.DirRow,
    guideColor: Color,
    folderTint: Color,
    onToggle: () -> Unit,
) {
    val indentDp = (row.depth * 14).dp
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onToggle)
            .padding(start = 12.dp + indentDp, end = 16.dp, top = 6.dp, bottom = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (row.depth > 0) {
            Box(modifier = Modifier.width(1.dp).height(16.dp)) {
                Canvas(modifier = Modifier.fillMaxHeight().width(1.dp)) {
                    drawLine(guideColor, Offset(0f, 0f), Offset(0f, size.height), strokeWidth = 2f)
                }
            }
        }
        Icon(
            imageVector = if (row.isExpanded) Icons.Default.KeyboardArrowDown else Icons.AutoMirrored.Filled.KeyboardArrowRight,
            contentDescription = if (row.isExpanded) "Collapse folder" else "Expand folder",
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(16.dp),
        )
        Icon(
            imageVector = if (row.isExpanded) Icons.Default.FolderOpen else Icons.Default.Folder,
            contentDescription = null,
            tint = folderTint,
            modifier = Modifier.size(16.dp),
        )
        Text(
            text = row.name,
            style = MaterialTheme.typography.bodySmall.copy(
                fontFamily = FontFamily.Monospace,
                fontWeight = FontWeight.Medium,
            ),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
    }
}

@Suppress("LongParameterList")
@Composable
internal fun GitChangeTreeFileRow(
    row: ChangedTreeRow.FileRow,
    addColor: Color,
    delColor: Color,
    onClick: () -> Unit,
    fileDiagnostics: CoreLspFileDiagnostics? = null,
    trailingActions: (@Composable () -> Unit)? = null,
) {
    val isDeleted = classifyGitStatus(row.displayStatus) == GitChangeKind.DELETED
    val indentDp = (row.depth * 14).dp
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .padding(start = 34.dp + indentDp, end = 16.dp, top = 7.dp, bottom = 7.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        GitFileStatusIcon(status = row.displayStatus, size = 15.dp)
        Text(
            text = row.leafName,
            style = MaterialTheme.typography.bodySmall.copy(
                fontFamily = FontFamily.Monospace,
                textDecoration = if (isDeleted) TextDecoration.LineThrough else TextDecoration.None,
            ),
            color = MaterialTheme.colorScheme.onSurface.copy(
                alpha = when {
                    isDeleted -> 0.72f
                    isSecondaryGitChange(row.file) -> 0.78f
                    else -> 1f
                },
            ),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        LspFileDiagnosticBadges(fileDiag = fileDiagnostics)
        GitFileStatTrailing(file = row.file, addColor = addColor, delColor = delColor)
        trailingActions?.invoke()
    }
}

@Suppress("LongParameterList")
@Composable
internal fun GitChangeFileRow(
    file: GitFileChangeUi,
    displayStatus: String,
    addColor: Color,
    delColor: Color,
    onClick: () -> Unit,
    fileDiagnostics: CoreLspFileDiagnostics? = null,
    trailingActions: (@Composable () -> Unit)? = null,
) {
    val isDeleted = classifyGitStatus(displayStatus) == GitChangeKind.DELETED
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .padding(horizontal = 18.dp, vertical = 9.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        GitFileStatusIcon(status = displayStatus, size = 16.dp)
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
                    text = "from ${file.oldPath}",
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.StartEllipsis,
                )
            }
        }
        LspFileDiagnosticBadges(fileDiag = fileDiagnostics)
        GitFileStatTrailing(file = file, addColor = addColor, delColor = delColor)
        trailingActions?.invoke()
    }
}

@Composable
internal fun GitFileStatTrailing(
    file: GitFileChangeUi,
    addColor: Color,
    delColor: Color,
) {
    if (file.generated) {
        GitSecondaryPill("GEN")
    }
    if (file.vendored) {
        GitSecondaryPill("VENDOR")
    }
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
        Text("+${file.added}", style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace), color = addColor)
    }
    if (file.removed > 0) {
        Text("-${file.removed}", style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace), color = delColor)
    }
}

@Composable
private fun GitSecondaryPill(label: String) {
    Surface(
        shape = RoundedCornerShape(4.dp),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall.copy(
                fontFamily = FontFamily.Monospace,
                fontWeight = FontWeight.SemiBold,
            ),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = 4.dp, vertical = 1.dp),
        )
    }
}
