package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AccountTree
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NewSessionRepoBottomSheet(
    currentCwd: String,
    knownCwds: List<String>,
    onStartInCwd: (String) -> Unit,
    onDismiss: () -> Unit,
    onBrowseDirs: suspend (String) -> DirectoryListUi? = { null },
    initialWorktreeMode: Boolean = false,
    onProbeWorktrees: (suspend (String) -> WorktreeListResultUi?)? = null,
    onCreateWorktree: (suspend (repoCwd: String, branch: String?, baseRef: String?) -> Result<WorktreeInfoUi>)? = null,
) {
    var customCwd by remember(currentCwd) { mutableStateOf(currentCwd) }
    var dirListing by remember { mutableStateOf<DirectoryListUi?>(null) }
    var isBrowsing by remember { mutableStateOf(false) }
    var worktreeMode by remember(initialWorktreeMode) { mutableStateOf(initialWorktreeMode && onCreateWorktree != null) }
    var branchInput by remember { mutableStateOf("") }
    var baseRefInput by remember { mutableStateOf("") }
    var lastAutoBaseRef by remember { mutableStateOf("") }
    var repoInfo by remember { mutableStateOf<WorktreeListResultUi?>(null) }
    var worktreeError by remember { mutableStateOf<String?>(null) }
    var isCreatingWorktree by remember { mutableStateOf(false) }
    val sheetScope = rememberCoroutineScope()
    val sheetState = rememberModalBottomSheetState(confirmValueChange = { !isCreatingWorktree })

    LaunchedEffect(customCwd) {
        delay(140)
        isBrowsing = true
        dirListing = onBrowseDirs(customCwd)
        isBrowsing = false
    }
    LaunchedEffect(customCwd, worktreeMode) {
        if (!worktreeMode || onProbeWorktrees == null) return@LaunchedEffect
        delay(160)
        val info = onProbeWorktrees(customCwd)
        repoInfo = info
        val (nextBase, nextAuto) = resolveAutoBaseRefUpdate(info, baseRefInput, lastAutoBaseRef)
        baseRefInput = nextBase
        lastAutoBaseRef = nextAuto
    }

    ModalBottomSheet(
        onDismissRequest = { if (!isCreatingWorktree) onDismiss() },
        sheetState = sheetState,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(bottom = 24.dp),
        ) {
            Text(
                text = if (worktreeMode) "New Git Worktree Session" else "New Session Directory",
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
            )
            if (onCreateWorktree != null) {
                NewSessionModeToggleRow(
                    worktreeMode = worktreeMode,
                    enabled = !isCreatingWorktree,
                    onSelectMode = { next ->
                        worktreeMode = next
                        worktreeError = null
                    },
                )
            }
            NewSessionPathInputRow(
                customCwd = customCwd,
                onCwdChange = { customCwd = it },
                worktreeMode = worktreeMode,
                isSubmitting = isCreatingWorktree,
                onSubmit = {
                    submitNewSessionOrWorktree(
                        worktreeMode = worktreeMode,
                        onCreateWorktree = onCreateWorktree,
                        customCwd = customCwd,
                        branchInput = branchInput,
                        baseRefInput = baseRefInput,
                        sheetScope = sheetScope,
                        onStartInCwd = onStartInCwd,
                        onDismiss = onDismiss,
                        onSetBusy = { isCreatingWorktree = it },
                        onSetError = { worktreeError = it },
                    )
                },
            )

            if (worktreeMode) {
                NewWorktreeFormPanel(
                    branchInput = branchInput,
                    onBranchChange = { branchInput = it },
                    baseRefInput = baseRefInput,
                    onBaseRefChange = { baseRefInput = it },
                    repoInfo = repoInfo,
                    errorMessage = worktreeError,
                    isSubmitting = isCreatingWorktree,
                )
            }

            DirectoryBrowserCard(
                customCwd = customCwd,
                dirListing = dirListing,
                isBrowsing = isBrowsing,
                onSelectCwd = { if (!isCreatingWorktree) customCwd = it },
            )

            if (knownCwds.isNotEmpty()) {
                RecentDirectoriesSection(
                    selectedCwd = if (worktreeMode) customCwd else currentCwd,
                    knownCwds = knownCwds,
                    enabled = !isCreatingWorktree,
                    onSelectCwd = { path ->
                        if (worktreeMode) {
                            customCwd = path
                            worktreeError = null
                        } else {
                            onStartInCwd(path)
                            onDismiss()
                        }
                    },
                )
            }
        }
    }
}

internal fun resolveAutoBaseRefUpdate(
    info: WorktreeListResultUi?,
    currentBase: String,
    lastAutoBase: String,
): Pair<String, String> = when {
    info?.isRepo == true -> {
        val nextDefault = info.defaultBaseRef.orEmpty().trim()
        if (currentBase.isBlank() || currentBase.trim() == lastAutoBase) {
            nextDefault to nextDefault
        } else {
            currentBase to lastAutoBase
        }
    }
    info != null && currentBase.trim() == lastAutoBase -> "" to ""
    else -> currentBase to lastAutoBase
}

@Suppress("LongParameterList")
private fun submitNewSessionOrWorktree(
    worktreeMode: Boolean,
    onCreateWorktree: (suspend (repoCwd: String, branch: String?, baseRef: String?) -> Result<WorktreeInfoUi>)?,
    customCwd: String,
    branchInput: String,
    baseRefInput: String,
    sheetScope: kotlinx.coroutines.CoroutineScope,
    onStartInCwd: (String) -> Unit,
    onDismiss: () -> Unit,
    onSetBusy: (Boolean) -> Unit,
    onSetError: (String?) -> Unit,
) {
    if (worktreeMode && onCreateWorktree != null) {
        onSetBusy(true)
        onSetError(null)
        sheetScope.launch {
            val res = onCreateWorktree(customCwd.trim(), branchInput.trim(), baseRefInput.trim())
            onSetBusy(false)
            res.onSuccess { onDismiss() }
                .onFailure { onSetError(it.message ?: "Failed to create worktree") }
        }
    } else {
        onStartInCwd(customCwd.trim())
        onDismiss()
    }
}

@Composable
private fun NewSessionModeToggleRow(
    worktreeMode: Boolean,
    enabled: Boolean,
    onSelectMode: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        FilterChip(
            selected = !worktreeMode,
            enabled = enabled,
            onClick = { onSelectMode(false) },
            label = { Text("Directory") },
        )
        FilterChip(
            selected = worktreeMode,
            enabled = enabled,
            onClick = { onSelectMode(true) },
            leadingIcon = { Icon(Icons.Default.AccountTree, contentDescription = null, modifier = Modifier.size(16.dp)) },
            label = { Text("Git Worktree") },
        )
    }
}

@Composable
private fun NewSessionPathInputRow(
    customCwd: String,
    onCwdChange: (String) -> Unit,
    worktreeMode: Boolean,
    isSubmitting: Boolean,
    onSubmit: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 20.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        OutlinedTextField(
            value = customCwd,
            onValueChange = onCwdChange,
            label = { Text(if (worktreeMode) "Repository directory" else "Working directory") },
            singleLine = true,
            enabled = !isSubmitting,
            modifier = Modifier.weight(1f),
        )
        Button(
            enabled = customCwd.isNotBlank() && !isSubmitting,
            onClick = onSubmit,
        ) {
            Text(
                when {
                    isSubmitting -> "Creating…"
                    worktreeMode -> "Create"
                    else -> "Start"
                },
            )
        }
    }
}

@Composable
private fun DirectoryBrowserCard(
    customCwd: String,
    dirListing: DirectoryListUi?,
    isBrowsing: Boolean,
    onSelectCwd: (String) -> Unit,
) {
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 20.dp, vertical = 6.dp),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            DirectoryBrowserHeader(
                currentPath = dirListing?.currentDir ?: customCwd.ifBlank { "/" },
                parentDir = dirListing?.parentDir,
                onSelectCwd = onSelectCwd,
            )
            HorizontalDivider()
            val entries = dirListing?.entries.orEmpty()
            when {
                isBrowsing && entries.isEmpty() -> {
                    Text(
                        text = "Loading folders…",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(12.dp),
                    )
                }
                entries.isEmpty() -> {
                    Text(
                        text = if (!dirListing?.filter.isNullOrBlank()) {
                            "No folders matching \"${dirListing?.filter}\""
                        } else {
                            "No subdirectories"
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(12.dp),
                    )
                }
                else -> {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(max = 220.dp)
                            .verticalScroll(rememberScrollState()),
                    ) {
                        entries.forEach { entry ->
                            DirectoryEntryRow(entry = entry, onClick = { onSelectCwd(entry.path) })
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun DirectoryBrowserHeader(
    currentPath: String,
    parentDir: String?,
    onSelectCwd: (String) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = currentPath,
            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            TextButton(
                enabled = parentDir != null,
                onClick = { if (parentDir != null) onSelectCwd(parentDir) },
            ) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        imageVector = Icons.Default.ArrowUpward,
                        contentDescription = null,
                        modifier = Modifier.size(14.dp),
                    )
                    Text("Up")
                }
            }
            TextButton(onClick = { onSelectCwd("~") }) {
                Text("~")
            }
        }
    }
}

@Composable
private fun DirectoryEntryRow(
    entry: DirectoryEntryUi,
    onClick: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = Icons.Default.Folder,
            contentDescription = null,
            tint = if (entry.isGitRepo) {
                MaterialTheme.colorScheme.primary
            } else {
                MaterialTheme.colorScheme.onSurfaceVariant
            },
            modifier = Modifier.size(18.dp),
        )
        Text(
            text = entry.name,
            style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (entry.isGitRepo) {
            Surface(
                shape = RoundedCornerShape(6.dp),
                color = MaterialTheme.colorScheme.primary.copy(alpha = 0.16f),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.45f)),
            ) {
                Text(
                    text = "git",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp),
                )
            }
        }
    }
}

@Composable
private fun RecentDirectoriesSection(
    selectedCwd: String,
    knownCwds: List<String>,
    enabled: Boolean,
    onSelectCwd: (String) -> Unit,
) {
    HorizontalDivider(modifier = Modifier.padding(vertical = 6.dp))
    Text(
        text = "Recent Directories",
        style = MaterialTheme.typography.labelMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp),
    )
    knownCwds.forEach { path ->
        val shortLabel = path.trimEnd('/').substringAfterLast('/').ifBlank { path }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clickable(enabled = enabled) { onSelectCwd(path) }
                .padding(horizontal = 20.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = Icons.Default.Folder,
                contentDescription = null,
                tint = if (path == selectedCwd) {
                    MaterialTheme.colorScheme.primary
                } else {
                    MaterialTheme.colorScheme.onSurfaceVariant
                },
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = shortLabel,
                    style = MaterialTheme.typography.bodyLarge,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = path,
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}
