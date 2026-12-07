package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.AddComment
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

@Composable
internal fun ActiveFilePreviewHost(
    preview: FilePreviewUi,
    gitStatus: GitStatusUi?,
    onBack: () -> Unit,
    onOpenFile: (String) -> Unit,
    onOpenDiff: (String) -> Unit,
    onOpenHistory: (String) -> Unit,
    onOpenCommit: (String) -> Unit,
    onDownloadFile: (String) -> Unit,
    onAttachFile: (String) -> Unit,
) {
    val hasGitChange = hasGitChangesForPath(gitStatus, preview.path)
    val isDeletedFile = isPathDeletedInGitStatus(gitStatus, preview.path)
    val isFilePreview = preview.commitDetail == null
    FilePreviewPane(
        preview = preview,
        onBack = onBack,
        onOpenFullFile = if (preview.isDiff && isFilePreview && !isDeletedFile) {
            { onOpenFile(preview.path) }
        } else {
            null
        },
        onOpenDiff = if (!preview.isDiff && hasGitChange) {
            { onOpenDiff(preview.path) }
        } else {
            null
        },
        onOpenHistory = if (isFilePreview) { { onOpenHistory(preview.path) } } else null,
        onOpenCommit = onOpenCommit,
        onDownload = if (isFilePreview && !isDeletedFile) { { onDownloadFile(preview.path) } } else null,
        onAttach = { onAttachFile(preview.path) },
    )
}

@Composable
internal fun FilePreviewHeaderBar(
    title: String,
    showAsk: Boolean,
    markdownRendered: Boolean? = null,
    onToggleMarkdownMode: (() -> Unit)? = null,
    onBack: () -> Unit,
    onOpenFullFile: (() -> Unit)? = null,
    onOpenDiff: (() -> Unit)? = null,
    onDownload: (() -> Unit)?,
    onOpenHistory: (() -> Unit)?,
    onAttach: () -> Unit,
) {
    val hasSecondaryActions = listOfNotNull(
        onOpenFullFile,
        onOpenDiff,
        onDownload,
        onOpenHistory,
        if (markdownRendered != null) onToggleMarkdownMode else null,
    ).isNotEmpty()

    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            IconButton(
                onClick = onBack,
                modifier = Modifier.size(36.dp),
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Filled.ArrowBack,
                    contentDescription = "Back",
                    modifier = Modifier.size(20.dp),
                )
            }
            LeadingTruncatedPathText(
                path = title,
                modifier = Modifier
                    .weight(1f)
                    .testTag("preview_header_title"),
            )
            if (showAsk) {
                FilledIconButton(
                    onClick = onAttach,
                    colors = IconButtonDefaults.filledIconButtonColors(
                        containerColor = MaterialTheme.colorScheme.primary,
                        contentColor = MaterialTheme.colorScheme.onPrimary,
                    ),
                    modifier = Modifier
                        .padding(end = 4.dp)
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
        if (hasSecondaryActions) {
            FilePreviewSecondaryActionsRow(
                markdownRendered = markdownRendered,
                onToggleMarkdownMode = onToggleMarkdownMode,
                onOpenFullFile = onOpenFullFile,
                onOpenDiff = onOpenDiff,
                onDownload = onDownload,
                onOpenHistory = onOpenHistory,
            )
        }
    }
}

@Composable
private fun FilePreviewSecondaryActionsRow(
    markdownRendered: Boolean?,
    onToggleMarkdownMode: (() -> Unit)?,
    onOpenFullFile: (() -> Unit)?,
    onOpenDiff: (() -> Unit)?,
    onDownload: (() -> Unit)?,
    onOpenHistory: (() -> Unit)?,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(start = 12.dp, end = 12.dp, bottom = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        onOpenFullFile?.let { action ->
            PreviewHeaderActionPill(
                icon = Icons.Default.Code,
                label = "Full file",
                contentDescription = "View full file",
                onClick = action,
            )
        }
        onOpenDiff?.let { action ->
            PreviewHeaderActionPill(
                icon = FileDiffIcon,
                label = "Diff",
                contentDescription = "View working-tree diff",
                onClick = action,
            )
        }
        onOpenHistory?.let { action ->
            PreviewHeaderActionPill(
                icon = Icons.Default.History,
                label = "History",
                contentDescription = "File git history",
                onClick = action,
            )
        }
        onDownload?.let { action ->
            PreviewHeaderActionPill(
                icon = Icons.Default.Download,
                label = "Download",
                contentDescription = "Download file from host",
                onClick = action,
            )
        }
        if (markdownRendered != null && onToggleMarkdownMode != null) {
            PreviewHeaderActionPill(
                icon = if (markdownRendered) Icons.Default.Code else Icons.Default.Visibility,
                label = if (markdownRendered) "Source" else "Preview",
                contentDescription = if (markdownRendered) "View source" else "View rendered Markdown",
                tint = if (markdownRendered) {
                    MaterialTheme.colorScheme.onSurfaceVariant
                } else {
                    MaterialTheme.colorScheme.primary
                },
                onClick = onToggleMarkdownMode,
            )
        }
    }
}

@Composable
private fun PreviewHeaderActionPill(
    icon: ImageVector,
    label: String,
    contentDescription: String,
    tint: Color = MaterialTheme.colorScheme.onSurfaceVariant,
    onClick: () -> Unit,
) {
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier
            .semantics(mergeDescendants = true) {
                this.contentDescription = contentDescription
            }
            .clickable(role = Role.Button, onClick = onClick),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 9.dp, vertical = 5.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = tint,
                modifier = Modifier.size(14.dp),
            )
            Text(
                text = label,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurface,
                maxLines = 1,
            )
        }
    }
}
