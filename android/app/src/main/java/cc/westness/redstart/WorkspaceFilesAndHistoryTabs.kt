package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.FolderOpen
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.UnfoldLess
import androidx.compose.material.icons.filled.UnfoldMore
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.LocalRedstartTokens

@Composable
internal fun WorkspaceFilesTab(
    cwd: String,
    files: List<String>,
    gitStatus: GitStatusUi?,
    query: String,
    onSearchChange: (String) -> Unit,
    onOpenFile: (String) -> Unit,
    onOpenDiff: (String) -> Unit,
    onDownloadFile: (String) -> Unit,
    onAttachFile: (String) -> Unit,
) {
    var expandedDirs by remember(cwd) { mutableStateOf(emptySet<String>()) }
    val tree = remember(files) { WorkspaceFileTree.build(files) }
    val allDirPaths = remember(tree) { WorkspaceFileTree.collectAllDirPaths(tree) }
    val gitStatusByPath = remember(gitStatus) { resolveGitStatusByPath(gitStatus) }
    val isSearching = query.isNotBlank()
    val anyExpanded = remember(allDirPaths, expandedDirs) { allDirPaths.any { it in expandedDirs } }
    val rows = remember(tree, expandedDirs, isSearching, gitStatusByPath) {
        WorkspaceFileTree.flatten(tree, expandedDirs, expandAll = isSearching, gitStatusByPath = gitStatusByPath)
    }

    Column(modifier = Modifier.fillMaxWidth()) {
        WorkspaceFilesFilterRow(
            query = query,
            showFoldToggle = allDirPaths.isNotEmpty() && !isSearching,
            anyExpanded = anyExpanded,
            onSearchChange = onSearchChange,
            onToggleExpandAll = { expandedDirs = if (anyExpanded) emptySet() else allDirPaths },
        )

        if (rows.isEmpty()) {
            Text(
                text = "No matching files.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
            )
            return
        }

        val guideColor = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f)
        val folderTint = LocalRedstartTokens.current.folderIcon
        LazyColumn(modifier = Modifier.fillMaxWidth()) {
            items(rows, key = { it.key }) { row ->
                when (row) {
                    is FlattenedTreeRow.DirectoryRow -> WorkspaceTreeDirRow(
                        row = row,
                        guideColor = guideColor,
                        folderTint = folderTint,
                        onToggle = {
                            expandedDirs = if (row.path in expandedDirs) {
                                expandedDirs - row.path
                            } else {
                                expandedDirs + row.path
                            }
                        },
                    )
                    is FlattenedTreeRow.FileRow -> WorkspaceTreeFileRow(
                        row = row,
                        onOpenFile = { onOpenFile(row.path) },
                        onOpenDiff = { onOpenDiff(row.path) },
                        onDownloadFile = { onDownloadFile(row.path) },
                        onAttachFile = { onAttachFile(row.path) },
                    )
                }
            }
        }
    }
}

@Composable
private fun WorkspaceFilesFilterRow(
    query: String,
    showFoldToggle: Boolean,
    anyExpanded: Boolean,
    onSearchChange: (String) -> Unit,
    onToggleExpandAll: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Surface(
            shape = RoundedCornerShape(14.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
            modifier = Modifier.weight(1f),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Default.Search,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(18.dp),
                )
                TextField(
                    value = query,
                    onValueChange = onSearchChange,
                    singleLine = true,
                    placeholder = { Text("Filter repo files…", style = MaterialTheme.typography.bodySmall) },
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
                    IconButton(onClick = { onSearchChange("") }, modifier = Modifier.size(28.dp)) {
                        Icon(Icons.Default.Close, contentDescription = "Clear", modifier = Modifier.size(16.dp))
                    }
                }
            }
        }
        if (showFoldToggle) {
            IconButton(onClick = onToggleExpandAll, modifier = Modifier.size(36.dp)) {
                Icon(
                    imageVector = if (anyExpanded) Icons.Default.UnfoldLess else Icons.Default.UnfoldMore,
                    contentDescription = if (anyExpanded) "Collapse all folders" else "Expand all folders",
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
    }
}

@Composable
private fun WorkspaceTreeDirRow(
    row: FlattenedTreeRow.DirectoryRow,
    guideColor: Color,
    folderTint: Color,
    onToggle: () -> Unit,
) {
    val indentDp = (row.depth * 14).dp
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onToggle)
            .padding(start = 12.dp + indentDp, end = 14.dp, top = 7.dp, bottom = 7.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (row.depth > 0) {
            Box(modifier = Modifier.width(1.dp).height(16.dp)) {
                Canvas(modifier = Modifier.fillMaxHeight().width(1.dp)) {
                    drawLine(
                        color = guideColor,
                        start = Offset(0f, 0f),
                        end = Offset(0f, size.height),
                        strokeWidth = 2f,
                    )
                }
            }
        }
        Icon(
            imageVector = if (row.isExpanded) {
                Icons.Default.KeyboardArrowDown
            } else {
                Icons.AutoMirrored.Filled.KeyboardArrowRight
            },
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
        if (row.hasGitChanges) {
            Surface(
                shape = CircleShape,
                color = MaterialTheme.colorScheme.primary,
                modifier = Modifier.size(6.dp),
            ) {}
        }
        Text(
            text = row.fileCount.toString(),
            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
            color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.75f),
        )
    }
}

@Composable
private fun WorkspaceTreeFileRow(
    row: FlattenedTreeRow.FileRow,
    onOpenFile: () -> Unit,
    onOpenDiff: () -> Unit,
    onDownloadFile: () -> Unit,
    onAttachFile: () -> Unit,
) {
    val isDeleted = classifyGitStatus(row.gitStatus) == GitChangeKind.DELETED
    val indentDp = (row.depth * 14).dp
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = if (isDeleted) onOpenDiff else onOpenFile)
            .padding(start = 34.dp + indentDp, end = 8.dp, top = 6.dp, bottom = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        GitFileStatusIcon(status = row.gitStatus, size = 15.dp)
        Text(
            text = row.name,
            style = MaterialTheme.typography.bodySmall.copy(
                fontFamily = FontFamily.Monospace,
                textDecoration = if (isDeleted) TextDecoration.LineThrough else TextDecoration.None,
            ),
            color = MaterialTheme.colorScheme.onSurface.copy(alpha = if (isDeleted) 0.72f else 1f),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (!isDeleted) {
            IconButton(onClick = onDownloadFile, modifier = Modifier.size(30.dp)) {
                Icon(
                    imageVector = Icons.Default.Download,
                    contentDescription = "Download file",
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
        IconButton(onClick = onAttachFile, modifier = Modifier.size(30.dp)) {
            Icon(
                imageVector = Icons.Default.AttachFile,
                contentDescription = "Attach to prompt",
                tint = MaterialTheme.colorScheme.primary,
                modifier = Modifier.size(16.dp),
            )
        }
    }
}

@Composable
internal fun GitHistoryTab(
    history: GitHistoryUi?,
    pathFilter: String?,
    includeCheckpoints: Boolean = false,
    onClearPath: () -> Unit,
    onToggleCheckpoints: (Boolean) -> Unit = {},
    onOpenCommit: (String) -> Unit,
) {
    Column(modifier = Modifier.fillMaxWidth()) {
        if (!pathFilter.isNullOrBlank()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 6.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Surface(
                    shape = RoundedCornerShape(6.dp),
                    color = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.65f),
                    modifier = Modifier.weight(1f, fill = false),
                ) {
                    Text(
                        text = "File: $pathFilter",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                    )
                }
                FilterChip(
                    selected = false,
                    onClick = onClearPath,
                    label = { Text("All repo") },
                )
            }
            HorizontalDivider()
        } else if (history?.isRepo == true) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.End,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                FilterChip(
                    selected = includeCheckpoints,
                    onClick = { onToggleCheckpoints(!includeCheckpoints) },
                    label = { Text("Checkpoints") },
                )
            }
        }

        if (history == null) {
            Text(
                text = "Loading git history…",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(20.dp),
            )
            return
        }
        if (!history.isRepo || history.commits.isEmpty()) {
            Text(
                text = if (!history.isRepo) "Not a git repository." else "No commits found.",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(20.dp),
            )
            return
        }

        LazyColumn(modifier = Modifier.fillMaxWidth()) {
            items(history.commits, key = { it.hash }) { commit ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(IntrinsicSize.Min)
                        .clickable { onOpenCommit(commit.hash) }
                        .padding(end = 14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    CommitGraphRailCanvas(
                        commit = commit,
                        maxLanes = history.maxLanes,
                        railPaletteHex = history.railPalette,
                    )
                    Column(
                        modifier = Modifier
                            .weight(1f)
                            .padding(vertical = 6.dp),
                        verticalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        Text(
                            text = commit.subject,
                            style = MaterialTheme.typography.bodySmall,
                            fontWeight = FontWeight.Medium,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Row(
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                text = commit.shortHash,
                                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                color = MaterialTheme.colorScheme.primary,
                            )
                            Text(
                                text = commit.author,
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            commit.refs.take(2).forEach { ref ->
                                Surface(
                                    shape = RoundedCornerShape(4.dp),
                                    color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.55f),
                                    border = BorderStroke(0.5.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.6f)),
                                ) {
                                    Text(
                                        text = ref,
                                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                        color = MaterialTheme.colorScheme.primary,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.padding(horizontal = 4.dp, vertical = 1.dp),
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
