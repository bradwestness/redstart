package cc.westness.redstart

import android.graphics.BitmapFactory
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.InsertDriveFile
import androidx.compose.material.icons.filled.AudioFile
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Image
import androidx.compose.material3.Button
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
private fun BinaryImagePreviewBody(
    preview: FilePreviewUi,
    onDownload: (() -> Unit)?,
) {
    val bmp by produceState<android.graphics.Bitmap?>(
        initialValue = null,
        preview.path,
        preview.rawBytes,
    ) {
        value = withContext(Dispatchers.Default) {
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
        FilePreviewContentHost(
            preview = preview,
            cwd = cwd,
            ext = ext,
            isMarkdown = isMarkdown,
            renderMarkdown = renderMarkdown,
            onOpenAllChanges = onOpenAllChanges,
            onLoadDiffContext = onLoadDiffContext,
            onOpenFileHistory = onOpenFileHistory,
            onOpenCommit = onOpenCommit,
            onDownload = onDownload,
            reviewActions = reviewActions,
            modifier = Modifier.weight(1f),
        )
        InlineReviewSummaryBarHost(reviewActions, onNavigateDiff)
    }
}

@Composable
private fun FilePreviewContentHost(
    preview: FilePreviewUi,
    cwd: String,
    ext: String,
    isMarkdown: Boolean,
    renderMarkdown: Boolean,
    onOpenAllChanges: ((String) -> Unit)?,
    onLoadDiffContext: DiffContextLoader?,
    onOpenFileHistory: ((String) -> Unit)?,
    onOpenCommit: ((String) -> Unit)?,
    onDownload: (() -> Unit)?,
    reviewActions: InlineDiffReviewActions?,
    modifier: Modifier = Modifier,
) {
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val commit = preview.commitDetail
    val allChanges = preview.allChanges
    when {
        commit != null -> StackedDiffReviewBody(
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
            modifier = modifier.padding(top = 10.dp),
        )
        allChanges != null -> StackedDiffReviewBody(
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
                    totalFileCount = totalCount,
                    onSelectMode = { mode -> onOpenAllChanges?.invoke(mode) },
                )
            },
            expandTargetFor = { sec, st -> resolveAllChangesExpandTarget(sec, st, allChanges) },
            onLoadDiffContext = onLoadDiffContext,
            onOpenFileHistory = onOpenFileHistory,
            reviewActions = reviewActions,
            filterPaths = allChanges.filterPaths.takeIf { allChanges.isTurnFiltered },
            modifier = modifier.padding(top = 10.dp),
        )
        else -> SingleFilePreviewBody(
            preview = preview,
            ext = ext,
            isMarkdown = isMarkdown,
            renderMarkdown = renderMarkdown,
            onLoadDiffContext = onLoadDiffContext,
            onDownload = onDownload,
            reviewActions = reviewActions,
            modifier = modifier,
        )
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
