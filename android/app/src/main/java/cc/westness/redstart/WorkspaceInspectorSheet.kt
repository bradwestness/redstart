package cc.westness.redstart

import android.graphics.BitmapFactory
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.InsertDriveFile
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.AudioFile
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.FolderOpen
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.UnfoldLess
import androidx.compose.material.icons.filled.UnfoldMore
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.PrimaryTabRow
import androidx.compose.material3.Tab
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun WorkspaceInspectorBottomSheet(
    cwd: String,
    gitStatus: GitStatusUi?,
    gitHistory: GitHistoryUi?,
    gitHistoryPath: String?,
    files: List<String>,
    fileQuery: String,
    hostStats: HostStatsUi?,
    activePreview: FilePreviewUi?,
    loadingPreviewTitle: String? = null,
    previewError: FilePreviewErrorUi? = null,
    isLoading: Boolean,
    initialTab: Int = 0,
    onRefresh: () -> Unit,
    onSearchFiles: (String) -> Unit,
    onOpenDiff: (String) -> Unit,
    onOpenAllChanges: (String) -> Unit = {},
    onLoadDiffContext: DiffContextLoader? = null,
    onOpenFile: (String) -> Unit,
    onOpenHistory: (String?) -> Unit,
    onOpenCommit: (String) -> Unit,
    onClosePreview: () -> Unit,
    onAttachFile: (String) -> Unit,
    onDownloadFile: (String) -> Unit = {},
    onPollHostStats: ((isDark: Boolean, window: String) -> HostStatsUi?)? = null,
    reviewActions: InlineDiffReviewActions? = null,
    gitActionsHost: GitActionsHost? = null,
    onOpenHandoff: (() -> Unit)? = null,
    onOpenTeleport: (() -> Unit)? = null,
    onOpenMatrix: (() -> Unit)? = null,
    onDismiss: () -> Unit,
) {
    @Suppress("DEPRECATION")
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var selectedTab by remember(initialTab) { mutableIntStateOf(initialTab) }
    var hostRefreshTick by remember { mutableIntStateOf(0) }
    val changesTabState = rememberGitChangesTabState(cwd = cwd)
    val currentOnClosePreview by rememberUpdatedState(onClosePreview)
    var previousCwd by remember { mutableStateOf(cwd) }

    LaunchedEffect(cwd) {
        if (cwd != previousCwd) {
            previousCwd = cwd
            currentOnClosePreview()
        }
    }
    DisposableEffect(Unit) {
        onDispose { currentOnClosePreview() }
    }

    ModalBottomSheet(
        onDismissRequest = {
            onClosePreview()
            onDismiss()
        },
        sheetState = sheetState,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 420.dp, max = 660.dp)
                .padding(bottom = 24.dp),
        ) {
            if (activePreview != null) {
                ActiveFilePreviewHost(
                    cwd = cwd,
                    preview = activePreview,
                    gitStatus = gitStatus,
                    onBack = onClosePreview,
                    onOpenFile = onOpenFile,
                    onOpenDiff = onOpenDiff,
                    onOpenAllChanges = onOpenAllChanges,
                    onLoadDiffContext = onLoadDiffContext,
                    onOpenHistory = { path ->
                        selectedTab = 2
                        onOpenHistory(path)
                    },
                    onOpenCommit = onOpenCommit,
                    onDownloadFile = onDownloadFile,
                    onAttachFile = { path ->
                        onAttachFile(path)
                        onDismiss()
                    },
                    reviewActions = reviewActions,
                )
            } else if (loadingPreviewTitle != null) {
                FilePreviewLoadingPane(title = loadingPreviewTitle, onBack = onClosePreview)
            } else if (previewError != null) {
                FilePreviewErrorPane(error = previewError, onBack = onClosePreview)
            } else {
                // Header
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 20.dp, end = 12.dp, top = 2.dp, bottom = 6.dp),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "Workspace",
                            style = MaterialTheme.typography.titleMedium,
                        )
                        Text(
                            text = cwd,
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    WorkspaceInspectorHeaderActions(cwd, onOpenTeleport, onOpenMatrix, onOpenHandoff) {
                        hostRefreshTick += 1
                        onRefresh()
                    }
                }

                if (isLoading) {
                    LinearProgressIndicator(
                        modifier = Modifier.fillMaxWidth(),
                        color = MaterialTheme.colorScheme.primary,
                    )
                }

                // Tab bar: Changes / Files / History / Host (flush Material 3 underline tabs)
                val changeCount = gitStatus?.files?.size ?: 0
                val changesLabel = if (changeCount > 0) "Changes ($changeCount)" else "Changes"
                PrimaryTabRow(
                    selectedTabIndex = selectedTab,
                    containerColor = Color.Transparent,
                    contentColor = MaterialTheme.colorScheme.onSurface,
                ) {
                    Tab(
                        selected = selectedTab == 0,
                        onClick = { selectedTab = 0 },
                        text = { Text(changesLabel, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                    )
                    Tab(
                        selected = selectedTab == 1,
                        onClick = { selectedTab = 1 },
                        text = { Text("Files", maxLines = 1) },
                    )
                    Tab(
                        selected = selectedTab == 2,
                        onClick = {
                            selectedTab = 2
                            if (gitHistory == null) onOpenHistory(gitHistoryPath)
                        },
                        text = { Text("History", maxLines = 1) },
                    )
                    Tab(
                        selected = selectedTab == 3,
                        onClick = { selectedTab = 3 },
                        text = { Text("Host", maxLines = 1) },
                    )
                }

                when (selectedTab) {
                    0 -> GitChangesTab(
                        gitStatus = gitStatus,
                        onOpenDiff = onOpenDiff,
                        onOpenAllChanges = onOpenAllChanges,
                        tabState = changesTabState,
                        gitActionsHost = gitActionsHost,
                    )
                    1 -> WorkspaceFilesTab(
                        cwd = cwd,
                        files = files,
                        gitStatus = gitStatus,
                        query = fileQuery,
                        onSearchChange = onSearchFiles,
                        onOpenFile = onOpenFile,
                        onOpenDiff = onOpenDiff,
                        onDownloadFile = onDownloadFile,
                        onAttachFile = { path ->
                            onAttachFile(path)
                            onDismiss()
                        },
                    )
                    2 -> GitHistoryTab(
                        history = gitHistory,
                        pathFilter = gitHistoryPath,
                        onClearPath = { onOpenHistory(null) },
                        onOpenCommit = onOpenCommit,
                    )
                    else -> HostStatsTab(
                        hostStats = hostStats,
                        cwd = cwd,
                        refreshTick = hostRefreshTick,
                        onPollHostStats = onPollHostStats,
                    )
                }
            }
        }
    }
}

@Composable
private fun BinaryImagePreviewBody(
    preview: FilePreviewUi,
    onDownload: (() -> Unit)?,
) {
    val bmp by androidx.compose.runtime.produceState<android.graphics.Bitmap?>(
        initialValue = null,
        preview.path,
        preview.rawBytes,
    ) {
        value = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Default) {
            runCatching {
                val bytes = preview.rawBytes ?: return@runCatching null
                val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
                val sample = if (bounds.outWidth > 0 && bounds.outHeight > 0) {
                    ImageAttachmentEncoder.computeInSampleSize(bounds.outWidth, bounds.outHeight, 1600)
                } else {
                    1
                }
                val opts = BitmapFactory.Options().apply { inSampleSize = sample }
                BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)
            }.getOrNull()
        }
    }
    val decodedBmp = bmp
    if (decodedBmp != null) {
        Surface(
            shape = MaterialTheme.shapes.medium,
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Image(
                bitmap = decodedBmp.asImageBitmap(),
                contentDescription = preview.path,
                contentScale = ContentScale.Fit,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 420.dp)
                    .clip(MaterialTheme.shapes.medium)
                    .padding(8.dp),
            )
        }
        Text(
            text = "${decodedBmp.width}×${decodedBmp.height} · ${preview.mimeType} · ${formatFileSize(preview.sizeBytes)}",
            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    } else {
        BinaryFileCard(preview, onDownload = onDownload)
    }
}

private fun isMarkdownPreviewable(preview: FilePreviewUi, ext: String): Boolean =
    !preview.isDiff && !preview.isBinary && ext in setOf("md", "markdown", "mdx")

private fun isPatchPreview(preview: FilePreviewUi, ext: String): Boolean =
    preview.isDiff || ext == "diff" || ext == "patch"

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun FilePreviewPane(
    preview: FilePreviewUi,
    cwd: String = "",
    diffNav: DiffNavUi? = null,
    onBack: () -> Unit,
    onOpenFullFile: (() -> Unit)? = null,
    onOpenDiff: (() -> Unit)? = null,
    onNavigateDiff: ((String) -> Unit)? = null,
    onOpenAllChanges: ((String) -> Unit)? = null,
    onLoadDiffContext: DiffContextLoader? = null,
    onOpenHistory: (() -> Unit)? = null,
    onOpenFileHistory: ((String) -> Unit)? = null,
    onOpenCommit: ((String) -> Unit)? = null,
    onDownload: (() -> Unit)? = null,
    onAttach: () -> Unit,
    reviewActions: InlineDiffReviewActions? = null,
) {
    val ext = preview.path.substringAfterLast('.', "").lowercase()
    val isMarkdown = isMarkdownPreviewable(preview, ext)
    var renderMarkdown by remember(preview.path) { mutableStateOf(true) }
    val commit = preview.commitDetail
    val allChanges = preview.allChanges
    val isSingleFile = commit == null && allChanges == null
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current

    Column(modifier = Modifier.fillMaxWidth()) {
        FilePreviewHeaderBar(
            title = commit?.shortHash ?: preview.path,
            showAsk = isSingleFile,
            copyablePath = if (isSingleFile) preview.path else null,
            diffNav = diffNav,
            onNavigateDiff = onNavigateDiff,
            markdownRendered = if (isMarkdown) renderMarkdown else null,
            onToggleMarkdownMode = if (isMarkdown) { { renderMarkdown = !renderMarkdown } } else null,
            onBack = onBack,
            onOpenFullFile = onOpenFullFile,
            onOpenDiff = onOpenDiff,
            onDownload = onDownload,
            onOpenHistory = onOpenHistory,
            onAttach = onAttach,
        )
        HorizontalDivider()
        when {
            commit != null -> {
                StackedDiffReviewBody(
                    scopeKey = "commit:$cwd:${commit.hash}",
                    files = commit.files,
                    diffContent = preview.content,
                    highlight = preview.highlight,
                    truncated = preview.truncated,
                    truncatedLabel = "Diff output was truncated at 128 KB.",
                    emptyLabel = "No diff hunks in this commit.",
                    headerContent = { viewedCount, totalCount ->
                        CommitDetailHeaderCard(
                            commit = commit,
                            viewedCount = viewedCount,
                            totalFileCount = totalCount,
                            onCopyHash = { clipboard.setText(AnnotatedString(commit.hash)) },
                            onOpenCommit = onOpenCommit,
                        )
                    },
                    expandTargetFor = { sec, st -> resolveCommitExpandTarget(sec, st, commit) },
                    onLoadDiffContext = onLoadDiffContext,
                    onOpenFileHistory = onOpenFileHistory,
                    reviewActions = reviewActions,
                    modifier = Modifier.weight(1f).padding(top = 10.dp),
                )
            }
            allChanges != null -> {
                StackedDiffReviewBody(
                    scopeKey = "review:$cwd:${allChanges.mode}:${allChanges.baseRef.orEmpty()}:${allChanges.headRef.orEmpty()}",
                    files = allChanges.files,
                    diffContent = preview.content,
                    highlight = preview.highlight,
                    truncated = preview.truncated,
                    truncatedLabel = "Diff output was truncated at 256 KB.",
                    emptyLabel = if (allChanges.mode == "branch") {
                        "No branch differences against base."
                    } else {
                        "Working tree clean."
                    },
                    headerContent = { viewedCount, totalCount ->
                        AllChangesHeaderCard(
                            allChanges = allChanges,
                            viewedCount = viewedCount,
                            totalCount = totalCount,
                            onSelectMode = { mode -> onOpenAllChanges?.invoke(mode) },
                        )
                    },
                    expandTargetFor = { sec, st -> resolveAllChangesExpandTarget(sec, st, allChanges) },
                    onLoadDiffContext = onLoadDiffContext,
                    onOpenFileHistory = onOpenFileHistory,
                    reviewActions = reviewActions,
                    filterPaths = allChanges.filterPaths.takeIf { allChanges.isTurnFiltered },
                    modifier = Modifier.weight(1f).padding(top = 10.dp),
                )
            }
            else -> {
                SingleFilePreviewBody(
                    preview = preview,
                    ext = ext,
                    isMarkdown = isMarkdown,
                    renderMarkdown = renderMarkdown,
                    onLoadDiffContext = onLoadDiffContext,
                    onDownload = onDownload,
                    reviewActions = reviewActions,
                    modifier = Modifier.weight(1f),
                )
            }
        }
        InlineReviewSummaryBarHost(reviewActions, onNavigateDiff)
    }
}

@Composable
private fun SingleFilePreviewBody(
    preview: FilePreviewUi,
    ext: String,
    isMarkdown: Boolean,
    renderMarkdown: Boolean,
    onLoadDiffContext: DiffContextLoader?,
    onDownload: (() -> Unit)?,
    reviewActions: InlineDiffReviewActions? = null,
    modifier: Modifier = Modifier,
) {
    Column(
        modifier = modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        when {
            preview.isBinary && preview.rawBytes != null && preview.mimeType.startsWith("image/") -> {
                BinaryImagePreviewBody(preview, onDownload = onDownload)
            }
            preview.isBinary -> BinaryFileCard(preview, onDownload = onDownload)
            isMarkdown && renderMarkdown -> {
                Surface(
                    shape = MaterialTheme.shapes.medium,
                    color = MaterialTheme.colorScheme.surface,
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    MarkdownText(
                        markdown = preview.content.ifBlank { "(empty)" },
                        modifier = Modifier.padding(14.dp),
                    )
                }
            }
            preview.isDiff -> SingleDiffPreviewCard(preview = preview, onLoadDiffContext = onLoadDiffContext, reviewActions = reviewActions)
            isPatchPreview(preview, ext) -> {
                CodeBlockCard(
                    language = ext,
                    code = preview.content.ifBlank { "(empty)" },
                    syntaxHint = preview.path,
                    precomputedHighlight = preview.highlight,
                    isDiff = true,
                )
            }
            else -> {
                FoldableCodeCard(
                    language = ext,
                    code = preview.content.ifBlank { "(empty)" },
                    highlight = preview.highlight,
                )
            }
        }
        if (preview.truncated) {
            Text(
                text = "Preview truncated at 128 KB.",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun BinaryFileCard(
    preview: FilePreviewUi,
    onDownload: (() -> Unit)? = null,
) {
    val icon = when {
        preview.mimeType.startsWith("image/") -> Icons.Default.Image
        preview.mimeType.startsWith("audio/") -> Icons.Default.AudioFile
        else -> Icons.AutoMirrored.Filled.InsertDriveFile
    }
    Surface(
        shape = MaterialTheme.shapes.medium,
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = icon,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(32.dp),
                )
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        text = preview.path.substringAfterLast('/'),
                        style = MaterialTheme.typography.titleSmall,
                    )
                    Text(
                        text = "${preview.mimeType} · ${formatFileSize(preview.sizeBytes)}",
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Text(
                        text = "Binary file preview is not shown as text. Download it locally or tap Ask to reference it.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (onDownload != null) {
                Button(onClick = onDownload) {
                    Icon(
                        imageVector = Icons.Default.Download,
                        contentDescription = null,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = "Download to device",
                        modifier = Modifier.padding(start = 6.dp),
                    )
                }
            }
        }
    }
}

private fun formatFileSize(bytes: Long): String = when {
    bytes >= 1024 * 1024 -> String.format("%.1f MB", bytes / (1024.0 * 1024.0))
    bytes >= 1024 -> String.format("%.1f KB", bytes / 1024.0)
    else -> "$bytes B"
}

@Composable
private fun WorkspaceFilesTab(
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
    val anyExpanded = remember(allDirPaths, expandedDirs) {
        allDirPaths.any { it in expandedDirs }
    }
    val rows = remember(tree, expandedDirs, isSearching, gitStatusByPath) {
        WorkspaceFileTree.flatten(
            root = tree,
            expandedDirs = expandedDirs,
            expandAll = isSearching,
            gitStatusByPath = gitStatusByPath,
        )
    }

    Column(modifier = Modifier.fillMaxWidth()) {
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
                        placeholder = {
                            Text(
                                "Filter repo files…",
                                style = MaterialTheme.typography.bodySmall,
                            )
                        },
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
                        IconButton(
                            onClick = { onSearchChange("") },
                            modifier = Modifier.size(28.dp),
                        ) {
                            Icon(Icons.Default.Close, contentDescription = "Clear", modifier = Modifier.size(16.dp))
                        }
                    }
                }
            }
            if (allDirPaths.isNotEmpty() && !isSearching) {
                IconButton(
                    onClick = {
                        expandedDirs = if (anyExpanded) emptySet() else allDirPaths
                    },
                    modifier = Modifier.size(36.dp),
                ) {
                    Icon(
                        imageVector = if (anyExpanded) Icons.Default.UnfoldLess else Icons.Default.UnfoldMore,
                        contentDescription = if (anyExpanded) "Collapse all folders" else "Expand all folders",
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(20.dp),
                    )
                }
            }
        }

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
        val folderTint = Color(0xFFE2A74E)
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
                textDecoration = if (isDeleted) {
                    androidx.compose.ui.text.style.TextDecoration.LineThrough
                } else {
                    androidx.compose.ui.text.style.TextDecoration.None
                },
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
private fun GitHistoryTab(
    history: GitHistoryUi?,
    pathFilter: String?,
    onClearPath: () -> Unit,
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
