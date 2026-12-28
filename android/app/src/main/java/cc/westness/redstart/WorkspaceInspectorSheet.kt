package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.DesktopWindows
import androidx.compose.material.icons.filled.Devices
import androidx.compose.material.icons.filled.Layers
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.SmartToy
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.PlainTooltip
import androidx.compose.material3.PrimaryScrollableTabRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.material3.TooltipAnchorPosition
import androidx.compose.material3.TooltipBox
import androidx.compose.material3.TooltipDefaults
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.rememberTooltipState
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
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import uniffi.redstart_core.CoreLspDiagnosticsSnapshot
import uniffi.redstart_core.CoreSessionPanel

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun WorkspaceInspectorBottomSheet(
    cwd: String,
    gitStatus: GitStatusUi?,
    gitHistory: GitHistoryUi?,
    gitHistoryPath: String?,
    gitHistoryIncludeCheckpoints: Boolean = false,
    files: List<String>,
    nestedFiles: Map<String, List<String>> = emptyMap(),
    filesMeta: WorkspaceFilesMetaUi = WorkspaceFilesMetaUi(),
    fileQuery: String,
    hostStats: HostStatsUi?,
    activePreview: FilePreviewUi?,
    loadingPreviewTitle: String? = null,
    previewError: FilePreviewErrorUi? = null,
    isLoading: Boolean,
    initialTab: Int = 0,
    onRefresh: () -> Unit,
    onSearchFiles: (String) -> Unit,
    onToggleIncludeExcluded: () -> Unit = {},
    onOpenDiff: (String) -> Unit,
    onOpenAllChanges: (String) -> Unit = {},
    onLoadDiffContext: DiffContextLoader? = null,
    onOpenFile: (String) -> Unit,
    onOpenHistory: (String?) -> Unit,
    onToggleHistoryCheckpoints: (Boolean) -> Unit = {},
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
    onOpenPrivateShell: (() -> Unit)? = null,
    onOpenVirtualBrowser: (() -> Unit)? = null,
    workspaceDiagnostics: CoreLspDiagnosticsSnapshot? = null,
    panels: List<CoreSessionPanel> = emptyList(),
    focusPanelId: String? = null,
    onConsumeFocusPanel: () -> Unit = {},
    onRefreshPanels: () -> Unit = onRefresh,
    onTogglePanelChecklist: (panelId: String, checklistId: String, itemId: String, checked: Boolean) -> Unit = { _, _, _, _ -> },
    onInvokePanelAction: (panelId: String, actionId: String, value: String?) -> Unit = { _, _, _ -> },
    onDismissPanel: (panelId: String) -> Unit = {},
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
                    WorkspaceInspectorRefreshButton {
                        hostRefreshTick += 1
                        onRefresh()
                    }
                }
                WorkspaceInspectorActionBar(
                    cwd = cwd,
                    onOpenHandoff = onOpenHandoff,
                    onOpenTeleport = onOpenTeleport,
                    onOpenMatrix = onOpenMatrix,
                    onOpenPrivateShell = onOpenPrivateShell,
                    onOpenVirtualBrowser = onOpenVirtualBrowser,
                )

                if (isLoading) {
                    LinearProgressIndicator(
                        modifier = Modifier.fillMaxWidth(),
                        color = MaterialTheme.colorScheme.primary,
                    )
                }

                val changeCount = gitStatus?.files?.size ?: 0
                val changesLabel = if (changeCount > 0) "Changes ($changeCount)" else "Changes"
                val panelsLabel = if (panels.isNotEmpty()) "Panels (${panels.size})" else "Panels"
                PrimaryScrollableTabRow(
                    selectedTabIndex = selectedTab.coerceIn(0, 4),
                    edgePadding = 12.dp,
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
                    Tab(
                        selected = selectedTab == 4,
                        onClick = {
                            selectedTab = 4
                            onRefreshPanels()
                        },
                        text = { Text(panelsLabel, maxLines = 1) },
                    )
                }

                when (selectedTab) {
                    0 -> GitChangesTab(
                        gitStatus = gitStatus,
                        workspaceDiagnostics = workspaceDiagnostics,
                        onOpenDiff = onOpenDiff,
                        onOpenAllChanges = onOpenAllChanges,
                        tabState = changesTabState,
                        gitActionsHost = gitActionsHost,
                    )
                    1 -> WorkspaceFilesTab(
                        cwd = cwd,
                        files = files,
                        nestedFiles = nestedFiles,
                        filesMeta = filesMeta,
                        gitStatus = gitStatus,
                        query = fileQuery,
                        onSearchChange = onSearchFiles,
                        onToggleIncludeExcluded = onToggleIncludeExcluded,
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
                        includeCheckpoints = gitHistoryIncludeCheckpoints,
                        onClearPath = { onOpenHistory(null) },
                        onToggleCheckpoints = onToggleHistoryCheckpoints,
                        onOpenCommit = onOpenCommit,
                    )
                    3 -> HostStatsTab(
                        hostStats = hostStats,
                        cwd = cwd,
                        refreshTick = hostRefreshTick,
                        onPollHostStats = onPollHostStats,
                    )
                    else -> DynamicPanelsTab(
                        panels = panels,
                        focusPanelId = focusPanelId,
                        onConsumeFocusPanel = onConsumeFocusPanel,
                        onRefresh = onRefreshPanels,
                        onToggleChecklist = onTogglePanelChecklist,
                        onInvokeAction = onInvokePanelAction,
                        onDismissPanel = onDismissPanel,
                        onOpenFile = onOpenFile,
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun WorkspaceInspectorRefreshButton(onRefresh: () -> Unit) {
    TooltipBox(
        positionProvider = TooltipDefaults.rememberTooltipPositionProvider(TooltipAnchorPosition.Above),
        tooltip = { PlainTooltip { Text("Refresh workspace") } },
        state = rememberTooltipState(),
    ) {
        IconButton(onClick = onRefresh) {
            Icon(Icons.Default.Refresh, contentDescription = "Refresh workspace")
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun WorkspaceInspectorActionBar(
    cwd: String,
    onOpenHandoff: (() -> Unit)?,
    onOpenTeleport: (() -> Unit)?,
    onOpenMatrix: (() -> Unit)?,
    onOpenPrivateShell: (() -> Unit)? = null,
    onOpenVirtualBrowser: (() -> Unit)? = null,
) {
    val hasAny = onOpenHandoff != null || onOpenTeleport != null ||
        onOpenMatrix != null || onOpenPrivateShell != null || onOpenVirtualBrowser != null
    if (cwd.isBlank() || !hasAny) {
        return
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(start = 20.dp, end = 12.dp, bottom = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (onOpenHandoff != null) {
            WorkspaceActionChip(
                icon = Icons.Default.SmartToy,
                label = "Switch agent",
                tooltip = "Continue this session with another agent in this workspace",
                onClick = onOpenHandoff,
            )
        }
        if (onOpenTeleport != null) {
            WorkspaceActionChip(
                icon = Icons.Default.Devices,
                label = "Move to host",
                tooltip = "Copy worktree and continue on another host",
                onClick = onOpenTeleport,
            )
        }
        if (onOpenMatrix != null) {
            WorkspaceActionChip(
                icon = Icons.Default.Layers,
                label = "Cross-OS verify",
                tooltip = "Run build and test checks across hosts",
                onClick = onOpenMatrix,
            )
        }
        if (onOpenPrivateShell != null) {
            WorkspaceActionChip(
                icon = Icons.Default.Terminal,
                label = "Private Shell",
                tooltip = "Open end-to-end encrypted, agent-blind interactive shell",
                onClick = onOpenPrivateShell,
            )
        }
        if (onOpenVirtualBrowser != null) {
            WorkspaceActionChip(
                icon = Icons.Default.DesktopWindows,
                label = "Virtual Browser",
                tooltip = "Open isolated sandboxed Virtual Browser viewport",
                onClick = onOpenVirtualBrowser,
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun WorkspaceActionChip(
    icon: ImageVector,
    label: String,
    tooltip: String,
    onClick: () -> Unit,
) {
    TooltipBox(
        positionProvider = TooltipDefaults.rememberTooltipPositionProvider(TooltipAnchorPosition.Above),
        tooltip = { PlainTooltip { Text(tooltip) } },
        state = rememberTooltipState(),
    ) {
        Surface(
            shape = RoundedCornerShape(8.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.42f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.clickable(onClick = onClick),
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 9.dp, vertical = 5.dp),
                horizontalArrangement = Arrangement.spacedBy(5.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = icon,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurface,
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
}
