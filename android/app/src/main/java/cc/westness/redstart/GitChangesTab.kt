package cc.westness.redstart

import android.content.Context
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp

private const val CHANGES_TREE_VIEW_PREF_KEY = "changes_tree_view"

@Stable
internal class GitChangesTabState(
    private val treeViewState: MutableState<Boolean> = mutableStateOf(false),
    private val onTreeViewPersisted: (Boolean) -> Unit = {},
) {
    var filterQuery by mutableStateOf("")
    val treeView: Boolean
        get() = treeViewState.value
    var collapsedSections by mutableStateOf(emptySet<String>())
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

@Composable
internal fun GitChangesTab(
    gitStatus: GitStatusUi?,
    onOpenDiff: (String) -> Unit,
    onOpenAllChanges: (String) -> Unit = {},
    tabState: GitChangesTabState = rememberGitChangesTabState(cwd = ""),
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

    val filterQuery = tabState.filterQuery
    val treeView = tabState.treeView
    val collapsedSections = tabState.collapsedSections
    val collapsedTreeDirs = tabState.collapsedTreeDirs

    val isDark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val addColor = gitChangeColor(GitChangeKind.ADDED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    val delColor = gitChangeColor(GitChangeKind.DELETED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    val modColor = gitChangeColor(GitChangeKind.MODIFIED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    val guideColor = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f)
    val folderTint = Color(0xFFE2A74E)

    Column(modifier = Modifier.fillMaxWidth()) {
        GitChangesBranchHeader(
            gitStatus = gitStatus,
            addColor = addColor,
            modColor = modColor,
            onOpenAllChanges = onOpenAllChanges,
        )
        if (gitStatus.files.isEmpty()) {
            Text(
                text = "Working tree clean.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
            )
            return
        }
        GitChangesSummaryBar(
            fileCount = gitStatus.files.size,
            totalAdded = gitStatus.files.sumOf { it.added },
            totalRemoved = gitStatus.files.sumOf { it.removed },
            addColor = addColor,
            delColor = delColor,
        )
        GitChangesFilterToolbar(
            query = filterQuery,
            treeView = treeView,
            onQueryChange = { tabState.filterQuery = it },
            onToggleTreeView = { tabState.toggleTreeView() },
        )

        val filtered = remember(gitStatus.files, filterQuery) { filterGitChanges(gitStatus.files, filterQuery) }
        if (filtered.isEmpty()) {
            Text(
                text = "No matching changed files.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
            )
            return
        }

        val sections = remember(filtered) { groupGitChangeSections(filtered) }
        val isFiltering = filterQuery.isNotBlank()
        LazyColumn(modifier = Modifier.fillMaxWidth()) {
            sections.forEach { section ->
                val isCollapsed = !isFiltering && section.key in collapsedSections
                if (sections.size > 1) {
                    item(key = "sec:${section.key}") {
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
                                    onClick = { onOpenDiff(row.file.path) },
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
                                onClick = { onOpenDiff(file.path) },
                            )
                        }
                    }
                }
            }
        }
    }
}
