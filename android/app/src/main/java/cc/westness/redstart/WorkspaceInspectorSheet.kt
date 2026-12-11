package cc.westness.redstart

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.PrimaryTabRow
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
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
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 20.dp, end = 12.dp, top = 2.dp, bottom = 6.dp),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(text = "Workspace", style = MaterialTheme.typography.titleMedium)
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
