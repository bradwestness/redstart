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
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.CallSplit
import androidx.compose.material.icons.automirrored.filled.InsertDriveFile
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.AddComment
import androidx.compose.material.icons.filled.ArrowDownward
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.AudioFile
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.FolderOpen
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.UnfoldLess
import androidx.compose.material.icons.filled.UnfoldMore
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Date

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
    isLoading: Boolean,
    initialTab: Int = 0,
    onRefresh: () -> Unit,
    onSearchFiles: (String) -> Unit,
    onOpenDiff: (String) -> Unit,
    onOpenFile: (String) -> Unit,
    onOpenHistory: (String?) -> Unit,
    onOpenCommit: (String) -> Unit,
    onClosePreview: () -> Unit,
    onAttachFile: (String) -> Unit,
    onDownloadFile: (String) -> Unit = {},
    onPollHostStats: ((isDark: Boolean, window: String) -> HostStatsUi?)? = null,
    onDismiss: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var selectedTab by remember(initialTab) { mutableIntStateOf(initialTab) }
    var hostRefreshTick by remember { mutableIntStateOf(0) }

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
                FilePreviewPane(
                    preview = activePreview,
                    onBack = onClosePreview,
                    onOpenHistory = if (!activePreview.isDiff) {
                        {
                            selectedTab = 2
                            onOpenHistory(activePreview.path)
                        }
                    } else {
                        null
                    },
                    onOpenCommit = onOpenCommit,
                    onDownload = if (activePreview.commitDetail == null) {
                        { onDownloadFile(activePreview.path) }
                    } else {
                        null
                    },
                    onAttach = {
                        onAttachFile(activePreview.path)
                        onDismiss()
                    },
                )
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
                    IconButton(
                        onClick = {
                            hostRefreshTick += 1
                            onRefresh()
                        },
                    ) {
                        Icon(Icons.Default.Refresh, contentDescription = "Refresh workspace")
                    }
                }

                if (isLoading) {
                    LinearProgressIndicator(
                        modifier = Modifier.fillMaxWidth(),
                        color = MaterialTheme.colorScheme.primary,
                    )
                }

                // Tab bar: Changes / Files / History / Host
                val changeCount = gitStatus?.files?.size ?: 0
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = 16.dp, vertical = 6.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    FilterChip(
                        selected = selectedTab == 0,
                        onClick = { selectedTab = 0 },
                        label = {
                            Text(if (changeCount > 0) "Changes ($changeCount)" else "Changes")
                        },
                    )
                    FilterChip(
                        selected = selectedTab == 1,
                        onClick = { selectedTab = 1 },
                        label = { Text("Files") },
                    )
                    FilterChip(
                        selected = selectedTab == 2,
                        onClick = {
                            selectedTab = 2
                            if (gitHistory == null) onOpenHistory(gitHistoryPath)
                        },
                        label = { Text("History") },
                    )
                    FilterChip(
                        selected = selectedTab == 3,
                        onClick = { selectedTab = 3 },
                        label = { Text("Host") },
                    )
                }
                HorizontalDivider()

                when (selectedTab) {
                    0 -> GitChangesTab(
                        gitStatus = gitStatus,
                        onOpenDiff = onOpenDiff,
                    )
                    1 -> WorkspaceFilesTab(
                        cwd = cwd,
                        files = files,
                        gitStatus = gitStatus,
                        query = fileQuery,
                        onSearchChange = onSearchFiles,
                        onOpenFile = onOpenFile,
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
private fun FilePreviewHeaderBar(
    title: String,
    showAsk: Boolean,
    markdownRendered: Boolean? = null,
    onToggleMarkdownMode: (() -> Unit)? = null,
    onBack: () -> Unit,
    onDownload: (() -> Unit)?,
    onOpenHistory: (() -> Unit)?,
    onAttach: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 8.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        IconButton(onClick = onBack) {
            Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back")
        }
        Text(
            text = title,
            style = MaterialTheme.typography.titleSmall.copy(fontFamily = FontFamily.Monospace),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (onDownload != null) {
            IconButton(onClick = onDownload) {
                Icon(Icons.Default.Download, contentDescription = "Download file from host")
            }
        }
        if (onOpenHistory != null) {
            IconButton(onClick = onOpenHistory) {
                Icon(Icons.Default.History, contentDescription = "File git history")
            }
        }
        if (markdownRendered != null && onToggleMarkdownMode != null) {
            IconButton(onClick = onToggleMarkdownMode) {
                Icon(
                    imageVector = if (markdownRendered) Icons.Default.Code else Icons.Default.Visibility,
                    contentDescription = if (markdownRendered) "View source" else "View rendered Markdown",
                    tint = if (markdownRendered) {
                        MaterialTheme.colorScheme.onSurfaceVariant
                    } else {
                        MaterialTheme.colorScheme.primary
                    },
                )
            }
        }
        if (showAsk) {
            FilledIconButton(
                onClick = onAttach,
                colors = IconButtonDefaults.filledIconButtonColors(
                    containerColor = MaterialTheme.colorScheme.primary,
                    contentColor = MaterialTheme.colorScheme.onPrimary,
                ),
                modifier = Modifier
                    .padding(end = 6.dp)
                    .size(36.dp),
            ) {
                Icon(
                    imageVector = Icons.Default.AddComment,
                    contentDescription = "Ask agent about this file",
                    modifier = Modifier.size(18.dp),
                )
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

@Composable
private fun CommitPreviewBody(
    commit: CommitDetailUi,
    content: String,
    onCopyHash: () -> Unit,
    onOpenCommit: ((String) -> Unit)?,
) {
    CommitDetailHeaderCard(
        commit = commit,
        onCopyHash = onCopyHash,
        onOpenCommit = onOpenCommit,
    )
    val fileSections = remember(content) { splitUnifiedDiffByFile(content) }
    if (fileSections.isEmpty()) {
        Text(
            text = "No diff hunks in this commit.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        return
    }
    val statsMap = remember(commit.files) { commit.files.associateBy { it.path } }
    fileSections.forEach { section ->
        val st = statsMap[section.path]
        val label = buildString {
            append(section.path)
            if (st != null && !st.binary) {
                append("  +${st.added} -${st.removed}")
            } else if (st?.binary == true) {
                append("  binary")
            }
        }
        CodeBlockCard(
            language = label,
            code = section.patch.ifBlank { "(no text changes)" },
            syntaxHint = section.path,
        )
    }
}

private fun isMarkdownPreviewable(preview: FilePreviewUi, ext: String): Boolean =
    !preview.isDiff && !preview.isBinary && ext in setOf("md", "markdown", "mdx")

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun FilePreviewPane(
    preview: FilePreviewUi,
    onBack: () -> Unit,
    onOpenHistory: (() -> Unit)? = null,
    onOpenCommit: ((String) -> Unit)? = null,
    onDownload: (() -> Unit)? = null,
    onAttach: () -> Unit,
) {
    val ext = preview.path.substringAfterLast('.', "").lowercase()
    val isMarkdown = isMarkdownPreviewable(preview, ext)
    var renderMarkdown by remember(preview.path) { mutableStateOf(true) }
    val commit = preview.commitDetail
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current

    Column(modifier = Modifier.fillMaxWidth()) {
        FilePreviewHeaderBar(
            title = commit?.shortHash ?: preview.path,
            showAsk = commit == null,
            markdownRendered = if (isMarkdown) renderMarkdown else null,
            onToggleMarkdownMode = if (isMarkdown) { { renderMarkdown = !renderMarkdown } } else null,
            onBack = onBack,
            onDownload = onDownload,
            onOpenHistory = onOpenHistory,
            onAttach = onAttach,
        )
        HorizontalDivider()
        Column(
            modifier = Modifier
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
                commit != null -> {
                    CommitPreviewBody(
                        commit = commit,
                        content = preview.content,
                        onCopyHash = { clipboard.setText(AnnotatedString(commit.hash)) },
                        onOpenCommit = onOpenCommit,
                    )
                }
                else -> {
                    CodeBlockCard(
                        language = if (preview.isDiff) "diff" else ext,
                        code = preview.content.ifBlank { "(empty)" },
                        syntaxHint = preview.path,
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

private data class DiffFileSection(
    val path: String,
    val patch: String,
)

private fun splitUnifiedDiffByFile(rawDiff: String): List<DiffFileSection> {
    val trimmed = rawDiff.trim()
    if (trimmed.isEmpty()) return emptyList()
    val sections = mutableListOf<DiffFileSection>()
    var currentPath: String? = null
    val currentLines = mutableListOf<String>()
    fun flush() {
        val p = currentPath ?: return
        sections.add(DiffFileSection(path = p, patch = currentLines.joinToString("\n")))
        currentLines.clear()
    }
    for (line in trimmed.lines()) {
        if (line.startsWith("diff --git ")) {
            flush()
            val match = Regex("^diff --git a/(.+?) b/(.+)$").find(line)
            currentPath = match?.groupValues?.getOrNull(2) ?: line.removePrefix("diff --git ").trim()
            continue
        }
        if (currentPath == null) currentPath = "diff"
        if (line.startsWith("index ") || line.startsWith("--- ") || line.startsWith("+++ ")) {
            continue
        }
        currentLines.add(line)
    }
    flush()
    return sections
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun CommitDetailHeaderCard(
    commit: CommitDetailUi,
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
                            ) {
                                Text(
                                    text = "${commit.files.size} file${if (commit.files.size == 1) "" else "s"}",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                Text(
                                    text = "+$totalAdded",
                                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                    color = Color(0xFF4ADE80),
                                )
                                Text(
                                    text = "-$totalRemoved",
                                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                    color = Color(0xFFF87171),
                                )
                            }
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
private fun GitChangesTab(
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

    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = Icons.AutoMirrored.Filled.CallSplit,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.primary,
                modifier = Modifier.size(16.dp),
            )
            Text(
                text = gitStatus.branch ?: "HEAD",
                style = MaterialTheme.typography.labelLarge.copy(fontFamily = FontFamily.Monospace),
            )
            if (gitStatus.ahead > 0) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        imageVector = Icons.Default.ArrowUpward,
                        contentDescription = "Commits ahead",
                        tint = Color(0xFF4ADE80),
                        modifier = Modifier.size(13.dp),
                    )
                    Text(
                        text = "${gitStatus.ahead}",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = Color(0xFF4ADE80),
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
                        tint = Color(0xFFF59E0B),
                        modifier = Modifier.size(13.dp),
                    )
                    Text(
                        text = "${gitStatus.behind}",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = Color(0xFFF59E0B),
                    )
                }
            }
        }
        if (gitStatus.files.isEmpty()) {
            Text(
                text = "Working tree clean.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
            )
            return
        }
        LazyColumn(modifier = Modifier.fillMaxWidth()) {
            items(gitStatus.files, key = { it.path }) { file ->
                val statusColor = when (file.status) {
                    "A", "??" -> Color(0xFF4ADE80)
                    "D" -> Color(0xFFF87171)
                    else -> Color(0xFFF59E0B)
                }
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { onOpenDiff(file.path) }
                        .padding(horizontal = 20.dp, vertical = 10.dp),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = file.status,
                        style = MaterialTheme.typography.labelSmall.copy(
                            fontFamily = FontFamily.Monospace,
                            fontWeight = FontWeight.Bold,
                        ),
                        color = statusColor,
                    )
                    Text(
                        text = file.path,
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    if (file.added > 0) {
                        Text(
                            text = "+${file.added}",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = Color(0xFF4ADE80),
                        )
                    }
                    if (file.removed > 0) {
                        Text(
                            text = "-${file.removed}",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = Color(0xFFF87171),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun WorkspaceFilesTab(
    cwd: String,
    files: List<String>,
    gitStatus: GitStatusUi?,
    query: String,
    onSearchChange: (String) -> Unit,
    onOpenFile: (String) -> Unit,
    onDownloadFile: (String) -> Unit,
    onAttachFile: (String) -> Unit,
) {
    var expandedDirs by remember(cwd) { mutableStateOf(emptySet<String>()) }
    val tree = remember(files) { WorkspaceFileTree.build(files) }
    val allDirPaths = remember(tree) { WorkspaceFileTree.collectAllDirPaths(tree) }
    val gitStatusByPath = remember(gitStatus) {
        gitStatus?.files?.associate { it.path.replace('\\', '/') to it.status.trim() }.orEmpty()
    }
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
    onDownloadFile: () -> Unit,
    onAttachFile: () -> Unit,
) {
    val indentDp = (row.depth * 14).dp
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onOpenFile)
            .padding(start = 34.dp + indentDp, end = 8.dp, top = 6.dp, bottom = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = Icons.Default.Description,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(15.dp),
        )
        Text(
            text = row.name,
            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (!row.gitStatus.isNullOrBlank()) {
            val badgeColor = when {
                row.gitStatus.contains('D') -> Color(0xFFF87171)
                row.gitStatus.contains('A') || row.gitStatus.contains('?') -> Color(0xFF4ADE80)
                else -> Color(0xFFFBBF24)
            }
            Text(
                text = row.gitStatus,
                style = MaterialTheme.typography.labelSmall.copy(
                    fontFamily = FontFamily.Monospace,
                    fontWeight = FontWeight.Bold,
                ),
                color = badgeColor,
            )
        }
        IconButton(onClick = onDownloadFile, modifier = Modifier.size(30.dp)) {
            Icon(
                imageVector = Icons.Default.Download,
                contentDescription = "Download file",
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(16.dp),
            )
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

private val RAIL_PALETTE = listOf(
    Color(0xFFF05A28),
    Color(0xFF38BDF8),
    Color(0xFF4ADE80),
    Color(0xFFC084FC),
    Color(0xFFFBBF24),
    Color(0xFFF472B6),
    Color(0xFF2DD4BF),
    Color(0xFFA3E635),
)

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

@Composable
private fun CommitGraphRailCanvas(
    commit: GitGraphCommitUi,
    maxLanes: Int,
) {
    val laneWidthDp = 14.dp
    val clampedLanes = maxLanes.coerceIn(1, 10)
    val canvasWidth = laneWidthDp * clampedLanes + 12.dp
    val surfaceColor = MaterialTheme.colorScheme.surface

    Canvas(
        modifier = Modifier
            .width(canvasWidth)
            .fillMaxHeight()
            .heightIn(min = 48.dp),
    ) {
        val lanePx = laneWidthDp.toPx()
        val cy = size.height / 2f
        val strokePx = 2.dp.toPx()
        fun xOf(col: Int): Float = 10.dp.toPx() + col * lanePx
        fun colorOf(idx: Int): Color = RAIL_PALETTE[idx.mod(RAIL_PALETTE.size)]

        // 1. Pass-through vertical rails
        commit.passThrough.forEach { col ->
            val x = xOf(col)
            drawLine(
                color = colorOf(col).copy(alpha = 0.78f),
                start = Offset(x, 0f),
                end = Offset(x, size.height),
                strokeWidth = strokePx,
                cap = StrokeCap.Round,
            )
        }

        // 2. Incoming edges (top -> node)
        commit.inEdges.forEach { e ->
            val x1 = xOf(e.fromCol)
            val x2 = xOf(e.toCol)
            val c = colorOf(e.colorIdx)
            if (e.fromCol == e.toCol) {
                drawLine(c, Offset(x1, 0f), Offset(x2, cy), strokeWidth = strokePx)
            } else {
                val p = Path().apply {
                    moveTo(x1, 0f)
                    cubicTo(x1, cy * 0.65f, x2, cy * 0.35f, x2, cy)
                }
                drawPath(p, color = c, style = Stroke(width = strokePx, cap = StrokeCap.Round))
            }
        }

        // 3. Outgoing edges (node -> bottom)
        commit.outEdges.forEach { e ->
            val x1 = xOf(e.fromCol)
            val x2 = xOf(e.toCol)
            val c = colorOf(e.colorIdx)
            if (e.fromCol == e.toCol) {
                drawLine(c, Offset(x1, cy), Offset(x2, size.height), strokeWidth = strokePx)
            } else {
                val p = Path().apply {
                    moveTo(x1, cy)
                    cubicTo(
                        x1,
                        cy + (size.height - cy) * 0.65f,
                        x2,
                        cy + (size.height - cy) * 0.35f,
                        x2,
                        size.height,
                    )
                }
                drawPath(p, color = c, style = Stroke(width = strokePx, cap = StrokeCap.Round))
            }
        }

        // 4. Commit node dot (hollow ring for merge commits, solid dot for regular commits)
        val cx = xOf(commit.col)
        val nodeColor = colorOf(commit.colorIdx)
        val isMerge = commit.parents.size > 1
        if (isMerge) {
            drawCircle(color = surfaceColor, radius = 4.5.dp.toPx(), center = Offset(cx, cy))
            drawCircle(
                color = nodeColor,
                radius = 4.5.dp.toPx(),
                center = Offset(cx, cy),
                style = Stroke(width = 2.2.dp.toPx()),
            )
        } else {
            drawCircle(color = nodeColor, radius = 4.dp.toPx(), center = Offset(cx, cy))
        }
    }
}
