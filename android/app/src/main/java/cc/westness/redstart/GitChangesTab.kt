package cc.westness.redstart

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.Stable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.LocalRedstartTokens
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.isActive
import uniffi.redstart_core.CoreLspDiagnosticsSnapshot

private const val CHANGES_TREE_VIEW_PREF_KEY = "changes_tree_view"

@Stable
internal class GitChangesTabState(
    private val treeViewState: MutableState<Boolean> = mutableStateOf(false),
    private val onTreeViewPersisted: (Boolean) -> Unit = {},
) {
    var filterQuery by mutableStateOf("")
    val treeView: Boolean
        get() = treeViewState.value
    var collapsedSections by mutableStateOf(setOf("generated"))
    var collapsedTreeDirs by mutableStateOf(emptySet<String>())

    fun toggleTreeView() {
        val next = !treeViewState.value
        treeViewState.value = next
        onTreeViewPersisted(next)
    }
}

@Composable
internal fun rememberGitChangesTabState(cwd: String): GitChangesTabState {
    val context = LocalContext.current
    val prefs = remember(context) {
        runCatching {
            context.applicationContext.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE)
        }.getOrNull()
    }
    val treeViewState = remember(prefs) {
        mutableStateOf(
            runCatching { prefs?.getBoolean(CHANGES_TREE_VIEW_PREF_KEY, false) ?: false }.getOrDefault(false),
        )
    }
    return remember(cwd, prefs) {
        GitChangesTabState(
            treeViewState = treeViewState,
            onTreeViewPersisted = { enabled ->
                runCatching { prefs?.edit()?.putBoolean(CHANGES_TREE_VIEW_PREF_KEY, enabled)?.apply() }
            },
        )
    }
}

private fun countChangeBuckets(files: List<GitFileChangeUi>): Pair<Int, Boolean> {
    var staged = 0
    var hasUnstaged = false
    for (f in files) {
        if (f.status == "??") {
            hasUnstaged = true
            continue
        }
        val hasIdx = !f.indexStatus.isNullOrBlank() || f.staged
        val hasWt = !f.worktreeStatus.isNullOrBlank() || !hasIdx
        if (hasIdx) staged += 1
        if (hasWt) hasUnstaged = true
    }
    return staged to hasUnstaged
}

@Suppress("LongMethod", "CyclomaticComplexMethod")
@Composable
internal fun GitChangesTab(
    gitStatus: GitStatusUi?,
    onOpenDiff: (String) -> Unit,
    onOpenAllChanges: (String) -> Unit = {},
    tabState: GitChangesTabState = rememberGitChangesTabState(cwd = ""),
    gitActionsHost: GitActionsHost? = null,
    workspaceDiagnostics: CoreLspDiagnosticsSnapshot? = null,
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

    val context = LocalContext.current
    val fallbackScope = rememberCoroutineScope()
    val currentHostState = rememberUpdatedState(gitActionsHost)
    val fallbackCoordinator = remember(gitActionsHost == null, gitActionsHost?.coordinator == null) {
        if (gitActionsHost != null && gitActionsHost.coordinator == null) {
            GitActionsCoordinator.forStandaloneHost(
                scope = fallbackScope,
                hostProvider = { requireNotNull(currentHostState.value) },
            )
        } else {
            null
        }
    }
    val coordinator = gitActionsHost?.coordinator ?: fallbackCoordinator
    val emptyActionsState = remember { MutableStateFlow(GitActionsUiState()) }
    val actionsUiState by (coordinator?.uiState ?: emptyActionsState).collectAsState()
    val cwdKey = gitActionsHost?.cwd.orEmpty()
    val hostKey = gitActionsHost?.wsUrl?.trim().orEmpty()
    val tokenKey = gitActionsHost?.token?.trim().orEmpty()
    val actionBusy = actionsUiState.isBusyFor(cwdKey)
    val banner = actionsUiState.bannerFor(cwdKey)
    val activeDialog = actionsUiState.dialogFor(cwdKey)
    val dialogError = actionsUiState.dialogErrorFor(cwdKey)
    var polledStatus by remember(hostKey, tokenKey, cwdKey, gitStatus) { mutableStateOf(gitStatus) }
    val displayStatus = polledStatus
    val currentDisplayStatus by rememberUpdatedState(displayStatus)
    val lifecycleOwner = LocalLifecycleOwner.current

    LaunchedEffect(lifecycleOwner, coordinator, hostKey, tokenKey, cwdKey) {
        val activeCoord = coordinator ?: return@LaunchedEffect
        if (cwdKey.isBlank()) return@LaunchedEffect
        lifecycleOwner.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (isActive) {
                delay(activeCoord.currentPollIntervalMs())
                val fresh = activeCoord.pollChangesOnce(cwdKey, currentDisplayStatus)
                if (fresh != null) polledStatus = fresh
            }
        }
    }

    fun runGitOp(
        closeDialogOnSuccess: Boolean = false,
        op: () -> Result<GitActionResultUi>,
    ) {
        val host = gitActionsHost ?: return
        coordinator?.runAction(cwd = host.cwd, closeDialogOnSuccess = closeDialogOnSuccess) { _, _ -> op() }
    }

    fun openMetaDialog(onLoaded: (GitRepoMetaUi) -> GitActionDialogState) {
        val host = gitActionsHost ?: return
        coordinator?.openMetaDialog(cwd = host.cwd, buildDialog = onLoaded)
    }

    val filterQuery = tabState.filterQuery
    val treeView = tabState.treeView
    val collapsedSections = tabState.collapsedSections
    val collapsedTreeDirs = tabState.collapsedTreeDirs
    val (stagedCount, hasUnstaged) = remember(displayStatus.files) { countChangeBuckets(displayStatus.files) }
    val diagByPath = remember(workspaceDiagnostics) { WorkspaceDiagnosticsApi.byRelativePath(workspaceDiagnostics) }

    val isDark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val addColor = gitChangeColor(GitChangeKind.ADDED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    val delColor = gitChangeColor(GitChangeKind.DELETED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    val modColor = gitChangeColor(GitChangeKind.MODIFIED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    val guideColor = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f)
    val folderTint = LocalRedstartTokens.current.folderIcon

    Column(modifier = Modifier.fillMaxWidth()) {
        GitChangesBranchHeader(
            gitStatus = displayStatus,
            addColor = addColor,
            modColor = modColor,
            onOpenAllChanges = onOpenAllChanges,
            onOpenBranches = gitActionsHost?.let {
                { openMetaDialog { meta -> GitActionDialogState.BranchesStashes(meta, initialTab = 0) } }
            },
        )
        if (gitActionsHost != null) {
            GitQuickActionsBar(
                stagedCount = stagedCount,
                isDirty = displayStatus.files.isNotEmpty(),
                ahead = displayStatus.ahead,
                behind = displayStatus.behind,
                busy = actionBusy,
                onCommit = {
                    coordinator?.openDialog(gitActionsHost.cwd, GitActionDialogState.Commit)
                },
                onStash = { openMetaDialog { meta -> GitActionDialogState.BranchesStashes(meta, initialTab = 1) } },
                onFetch = {
                    runGitOp {
                        gitActionsHost.api.sync(
                            gitActionsHost.wsUrl,
                            gitActionsHost.token,
                            gitActionsHost.cwd,
                            "fetch",
                            null,
                            false,
                            false,
                        )
                    }
                },
                onPull = {
                    runGitOp {
                        gitActionsHost.api.sync(
                            gitActionsHost.wsUrl,
                            gitActionsHost.token,
                            gitActionsHost.cwd,
                            "pull",
                            null,
                            false,
                            false,
                        )
                    }
                },
                onPush = { openMetaDialog { meta -> GitActionDialogState.Push(meta) } },
            )
            banner?.takeIf { it.cwd == gitActionsHost.cwd }?.let { activeBanner ->
                GitActionResultBanner(
                    banner = activeBanner,
                    onOpenUrl = { url ->
                        if (isSafeRemoteActionUrl(url)) {
                            runCatching {
                                context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
                            }
                        }
                    },
                    onDismiss = { coordinator?.dismissBanner(gitActionsHost.cwd) },
                )
            }
        }
        if (displayStatus.files.isEmpty()) {
            Text(
                text = "Working tree clean.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
            )
        } else {
            val primaryFiles = displayStatus.files.filterNot(::isSecondaryGitChange)
            val secondaryCount = displayStatus.files.size - primaryFiles.size
            val hasGen = displayStatus.files.any { it.generated }
            val hasVendor = displayStatus.files.any { it.vendored }
            val secondaryNoun = when {
                hasGen && hasVendor -> "generated/vendored"
                hasVendor -> "vendored"
                else -> "generated"
            }
            val summaryFiles = if (primaryFiles.isNotEmpty()) primaryFiles else displayStatus.files
            GitChangesSummaryBar(
                fileCount = primaryFiles.size,
                totalAdded = summaryFiles.sumOf { it.added },
                totalRemoved = summaryFiles.sumOf { it.removed },
                addColor = addColor,
                delColor = delColor,
                workspaceDiagnostics = workspaceDiagnostics,
                generatedCount = secondaryCount,
                generatedNoun = secondaryNoun,
            )
            GitChangesFilterToolbar(
                query = filterQuery,
                treeView = treeView,
                onQueryChange = { tabState.filterQuery = it },
                onToggleTreeView = { tabState.toggleTreeView() },
            )

            val filtered = remember(displayStatus.files, filterQuery) { filterGitChanges(displayStatus.files, filterQuery) }
            if (filtered.isEmpty()) {
                Text(
                    text = "No matching changed files.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
                )
            } else {
                val sections = remember(filtered) { groupGitChangeSections(filtered) }
                val hasGeneratedSection = remember(sections) { sections.any { it.key == "generated" } }
                val isFiltering = filterQuery.isNotBlank()
                LazyColumn(modifier = Modifier.fillMaxWidth()) {
                    sections.forEach { section ->
                        val isCollapsed = !isFiltering && section.key in collapsedSections
                        if (sections.size > 1 || gitActionsHost != null) {
                            item(key = "sec:${section.key}") {
                                val sectionAllStaged = isChangeSectionStaged(section)
                                val bulkLabel = gitActionsHost?.let {
                                    if (sectionAllStaged) "Unstage all" else "Stage all"
                                }
                                GitChangeSectionHeader(
                                    label = section.label,
                                    count = section.files.size,
                                    isCollapsed = isCollapsed,
                                    onToggle = {
                                        tabState.collapsedSections = if (isCollapsed) {
                                            collapsedSections - section.key
                                        } else {
                                            collapsedSections + section.key
                                        }
                                    },
                                    actionLabel = bulkLabel,
                                    onActionClick = gitActionsHost?.let { host ->
                                        {
                                            val scopedPaths = if (hasGeneratedSection) {
                                                section.files.map { it.path }.distinct()
                                            } else {
                                                emptyList()
                                            }
                                            val applyAll = scopedPaths.isEmpty()
                                            if (sectionAllStaged) {
                                                runGitOp { host.api.unstage(host.wsUrl, host.token, host.cwd, scopedPaths, applyAll) }
                                            } else {
                                                runGitOp { host.api.stage(host.wsUrl, host.token, host.cwd, scopedPaths, applyAll) }
                                            }
                                        }
                                    },
                                )
                            }
                        }
                        if (!isCollapsed) {
                            if (treeView) {
                                val treeRows = flattenChangedFilesTree(
                                    files = section.files,
                                    collapsedDirs = collapsedTreeDirs,
                                    expandAll = isFiltering,
                                    sectionKey = section.key,
                                )
                                items(treeRows, key = { it.key }) { row ->
                                    when (row) {
                                        is ChangedTreeRow.DirRow -> GitChangeTreeDirRow(
                                            row = row,
                                            guideColor = guideColor,
                                            folderTint = folderTint,
                                            onToggle = {
                                                tabState.collapsedTreeDirs = if (row.dirKey in collapsedTreeDirs) {
                                                    collapsedTreeDirs - row.dirKey
                                                } else {
                                                    collapsedTreeDirs + row.dirKey
                                                }
                                            },
                                        )
                                        is ChangedTreeRow.FileRow -> GitChangeTreeFileRow(
                                            row = row,
                                            addColor = addColor,
                                            delColor = delColor,
                                            fileDiagnostics = diagByPath[WorkspaceDiagnosticsApi.normalizePath(row.file.path)],
                                            onClick = { onOpenDiff(row.file.path) },
                                            trailingActions = gitActionsHost?.let { host ->
                                                {
                                                    GitFileQuickActionButtons(
                                                        isStaged = isChangeRowStaged(row.file, section.key),
                                                        busy = actionBusy,
                                                        onStage = {
                                                            runGitOp { host.api.stage(host.wsUrl, host.token, host.cwd, listOf(row.file.path), false) }
                                                        },
                                                        onUnstage = {
                                                            runGitOp { host.api.unstage(host.wsUrl, host.token, host.cwd, listOf(row.file.path), false) }
                                                        },
                                                        onDiscard = {
                                                            coordinator?.openDialog(
                                                                host.cwd,
                                                                GitActionDialogState.Discard(row.file.path),
                                                            )
                                                        },
                                                    )
                                                }
                                            },
                                        )
                                    }
                                }
                            } else {
                                items(
                                    items = section.files,
                                    key = { "${section.key}:${it.path}:${it.status}" },
                                ) { file ->
                                    GitChangeFileRow(
                                        file = file,
                                        displayStatus = statusForChangeSection(file, section.key),
                                        addColor = addColor,
                                        delColor = delColor,
                                        fileDiagnostics = diagByPath[WorkspaceDiagnosticsApi.normalizePath(file.path)],
                                        onClick = { onOpenDiff(file.path) },
                                        trailingActions = gitActionsHost?.let { host ->
                                            {
                                                GitFileQuickActionButtons(
                                                    isStaged = isChangeRowStaged(file, section.key),
                                                    busy = actionBusy,
                                                    onStage = {
                                                        runGitOp { host.api.stage(host.wsUrl, host.token, host.cwd, listOf(file.path), false) }
                                                    },
                                                    onUnstage = {
                                                        runGitOp { host.api.unstage(host.wsUrl, host.token, host.cwd, listOf(file.path), false) }
                                                    },
                                                    onDiscard = {
                                                        coordinator?.openDialog(
                                                            host.cwd,
                                                            GitActionDialogState.Discard(file.path),
                                                        )
                                                    },
                                                )
                                            }
                                        },
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if (gitActionsHost != null) {
        GitActionDialogHost(
            activeDialog = activeDialog,
            host = gitActionsHost,
            stagedCount = stagedCount,
            hasUnstaged = hasUnstaged,
            busy = actionBusy,
            error = dialogError,
            onRunOp = { closeOnSuccess, op -> runGitOp(closeOnSuccess, op) },
            onDismiss = { coordinator?.dismissDialog() },
        )
    }
}
