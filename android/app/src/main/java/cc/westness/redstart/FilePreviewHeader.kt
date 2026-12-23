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
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ChevronLeft
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.ContentCopy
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
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.LocalRedstartTokens
import kotlinx.coroutines.delay

@Composable
internal fun ActiveFilePreviewHost(
    preview: FilePreviewUi,
    gitStatus: GitStatusUi?,
    cwd: String = "",
    onBack: () -> Unit,
    onOpenFile: (String) -> Unit,
    onOpenDiff: (String) -> Unit,
    onOpenAllChanges: (String) -> Unit = {},
    onLoadDiffContext: DiffContextLoader? = null,
    onOpenHistory: (String) -> Unit,
    onOpenCommit: (String) -> Unit,
    onDownloadFile: (String) -> Unit,
    onAttachFile: (String) -> Unit,
    reviewActions: InlineDiffReviewActions? = null,
) {
    val hasGitChange = hasGitChangesForPath(gitStatus, preview.path)
    val isDeletedFile = isPathDeletedInGitStatus(gitStatus, preview.path)
    val isSingleFilePreview = preview.commitDetail == null && preview.allChanges == null
    val diffNav = if (preview.isDiff && isSingleFilePreview && gitStatus != null) {
        resolveDiffNav(preview.path, gitStatus.files)
    } else {
        null
    }
    FilePreviewPane(
        preview = preview,
        cwd = cwd,
        diffNav = diffNav,
        onBack = onBack,
        onOpenFullFile = if (preview.isDiff && isSingleFilePreview && !isDeletedFile) {
            { onOpenFile(preview.path) }
        } else {
            null
        },
        onOpenDiff = if (!preview.isDiff && isSingleFilePreview && hasGitChange) {
            { onOpenDiff(preview.path) }
        } else {
            null
        },
        onNavigateDiff = onOpenDiff,
        onOpenAllChanges = onOpenAllChanges,
        onLoadDiffContext = onLoadDiffContext,
        onOpenHistory = if (isSingleFilePreview) { { onOpenHistory(preview.path) } } else null,
        onOpenFileHistory = onOpenHistory,
        onOpenCommit = onOpenCommit,
        onDownload = if (isSingleFilePreview && !isDeletedFile) { { onDownloadFile(preview.path) } } else null,
        onAttach = { onAttachFile(preview.path) },
        reviewActions = reviewActions,
    )
}

@Composable
internal fun FilePreviewHeaderBar(
    title: String,
    showAsk: Boolean,
    copyablePath: String? = null,
    diffNav: DiffNavUi? = null,
    onNavigateDiff: ((String) -> Unit)? = null,
    markdownRendered: Boolean? = null,
    onToggleMarkdownMode: (() -> Unit)? = null,
    onBack: () -> Unit,
    onOpenFullFile: (() -> Unit)? = null,
    onOpenDiff: (() -> Unit)? = null,
    onDownload: (() -> Unit)?,
    onOpenHistory: (() -> Unit)?,
    onAttach: () -> Unit,
) {
    val hasSecondaryActions = diffNav != null || !copyablePath.isNullOrBlank() || listOfNotNull(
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
                copyablePath = copyablePath,
                diffNav = diffNav,
                onNavigateDiff = onNavigateDiff,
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
    copyablePath: String?,
    diffNav: DiffNavUi?,
    onNavigateDiff: ((String) -> Unit)?,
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
        if (diffNav != null && onNavigateDiff != null) {
            DiffNavStepperPill(diffNav = diffNav, onNavigate = onNavigateDiff)
        }
        if (!copyablePath.isNullOrBlank()) {
            CopyPathActionPill(copyablePath = copyablePath)
        }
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
            MarkdownModeActionPill(
                markdownRendered = markdownRendered,
                onToggleMarkdownMode = onToggleMarkdownMode,
            )
        }
    }
}

@Composable
private fun CopyPathActionPill(copyablePath: String) {
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    var copiedPath by remember(copyablePath) { mutableStateOf(false) }
    LaunchedEffect(copiedPath) {
        if (copiedPath) {
            delay(1100)
            copiedPath = false
        }
    }
    PreviewHeaderActionPill(
        icon = if (copiedPath) Icons.Default.Check else Icons.Default.ContentCopy,
        label = if (copiedPath) "Copied" else "Copy path",
        contentDescription = "Copy file path",
        tint = if (copiedPath) LocalRedstartTokens.current.okText else MaterialTheme.colorScheme.onSurfaceVariant,
        onClick = {
            clipboard.setText(AnnotatedString(copyablePath))
            copiedPath = true
        },
    )
}

@Composable
private fun MarkdownModeActionPill(
    markdownRendered: Boolean,
    onToggleMarkdownMode: () -> Unit,
) {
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

@Composable
private fun DiffNavStepperPill(
    diffNav: DiffNavUi,
    onNavigate: (String) -> Unit,
) {
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(2.dp),
            modifier = Modifier.padding(horizontal = 3.dp, vertical = 2.dp),
        ) {
            IconButton(
                onClick = { diffNav.prevPath?.let(onNavigate) },
                enabled = diffNav.prevPath != null,
                modifier = Modifier.size(24.dp),
            ) {
                Icon(
                    imageVector = Icons.Default.ChevronLeft,
                    contentDescription = "Previous changed file",
                    modifier = Modifier.size(16.dp),
                )
            }
            Text(
                text = "${diffNav.index + 1}/${diffNav.total}",
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            IconButton(
                onClick = { diffNav.nextPath?.let(onNavigate) },
                enabled = diffNav.nextPath != null,
                modifier = Modifier.size(24.dp),
            ) {
                Icon(
                    imageVector = Icons.Default.ChevronRight,
                    contentDescription = "Next changed file",
                    modifier = Modifier.size(16.dp),
                )
            }
        }
    }
}
