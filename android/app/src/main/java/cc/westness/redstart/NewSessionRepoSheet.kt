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
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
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
@OptIn(ExperimentalMaterial3Api::class)
@Composable
@Suppress("LongParameterList")
internal fun NewSessionRepoBottomSheet(
    currentCwd: String,
    knownCwds: List<String>,
    onStartInCwd: (String) -> Unit,
    onDismiss: () -> Unit,
    onBrowseDirs: suspend (String, String?) -> DirectoryListUi? = { _, _ -> null },
    initialWorktreeMode: Boolean = false,
    onProbeWorktrees: (suspend (String) -> WorktreeListResultUi?)? = null,
    onCreateWorktree: (suspend (repoCwd: String, branch: String?, baseRef: String?, targetAgentId: String?) -> Result<WorktreeInfoUi>)? = null,
    activeAgentId: String? = null,
    availableAgents: List<ServerAgentInfo> = emptyList(),
    onLoadLaunchTargets: (suspend () -> LaunchTargetsSnapshotUi?)? = null,
    onSmartLaunch: (suspend (hostId: String?, agentId: String?, cwd: String) -> Result<FleetLaunchResultUi>)? = null,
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
    var launchTargets by remember { mutableStateOf<LaunchTargetsSnapshotUi?>(null) }
    var selectedHostId by remember { mutableStateOf<String?>(null) }
    var selectedAgentId by remember(activeAgentId) { mutableStateOf(activeAgentId) }
    var selectedRepoKey by remember { mutableStateOf<String?>(null) }
    val sheetScope = rememberCoroutineScope()
    @Suppress("DEPRECATION")
    val sheetState = rememberModalBottomSheetState(confirmValueChange = { !isCreatingWorktree })
    val selectedHost = resolveSelectedLaunchHost(launchTargets, selectedHostId)
    val isSelfTarget = isSelfLaunchHost(selectedHost)
    val browseHostId = if (isSelfTarget) null else selectedHost?.hostId
    val isTargetHostOnline = isSelfTarget || selectedHost?.online == true

    NewSessionSheetEffects(
        customCwd = customCwd,
        isSelfTarget = isSelfTarget,
        browseHostId = browseHostId,
        isTargetHostOnline = isTargetHostOnline,
        worktreeMode = worktreeMode,
        baseRefInput = baseRefInput,
        lastAutoBaseRef = lastAutoBaseRef,
        onLoadLaunchTargets = onLoadLaunchTargets,
        onBrowseDirs = onBrowseDirs,
        onProbeWorktrees = onProbeWorktrees,
        onTargetsLoaded = { loaded ->
            launchTargets = loaded
            val nextHostId = selectedHostId ?: loaded.selfHostId
            selectedHostId = nextHostId
            selectedAgentId = reconcileSelectedAgentId(
                selectedAgentId = selectedAgentId,
                selectedHost = resolveSelectedLaunchHost(loaded, nextHostId),
                activeAgentId = activeAgentId,
                fallbackAgents = availableAgents,
            )
        },
        onBrowsingChanged = { isBrowsing = it },
        onDirListingLoaded = { dirListing = it },
        onRepoProbed = { info, nextBase, nextAuto ->
            repoInfo = info
            baseRefInput = nextBase
            lastAutoBaseRef = nextAuto
        },
    )

    val submitCwd: (String) -> Unit = { pathToLaunch ->
        val handled = handleSmartLaunchOrFallback(
            isSelfTarget = isSelfTarget,
            worktreeMode = worktreeMode,
            selectedHost = selectedHost,
            selectedAgentId = selectedAgentId,
            activeAgentId = activeAgentId,
            customCwd = pathToLaunch,
            onSmartLaunch = onSmartLaunch,
            sheetScope = sheetScope,
            onSetBusy = { isCreatingWorktree = it },
            onSetError = { worktreeError = it },
            onDismiss = onDismiss,
        )
        if (!handled) {
            submitNewSessionOrWorktree(
                worktreeMode = worktreeMode,
                onCreateWorktree = onCreateWorktree,
                customCwd = pathToLaunch,
                branchInput = branchInput,
                baseRefInput = baseRefInput,
                selectedAgentId = selectedAgentId,
                sheetScope = sheetScope,
                onStartInCwd = onStartInCwd,
                onDismiss = onDismiss,
                onSetBusy = { isCreatingWorktree = it },
                onSetError = { worktreeError = it },
            )
        }
    }

    ModalBottomSheet(
        onDismissRequest = { if (!isCreatingWorktree) onDismiss() },
        sheetState = sheetState,
    ) {
        NewSessionSheetBody(
            currentCwd = currentCwd,
            customCwd = customCwd,
            knownCwds = knownCwds,
            launchTargets = launchTargets,
            availableAgents = availableAgents,
            selectedHostId = selectedHostId,
            selectedAgentId = selectedAgentId,
            selectedRepoKey = selectedRepoKey,
            isSelfTarget = isSelfTarget,
            dirListing = dirListing,
            isBrowsing = isBrowsing,
            worktreeMode = worktreeMode,
            hasCreateWorktree = onCreateWorktree != null,
            branchInput = branchInput,
            baseRefInput = baseRefInput,
            repoInfo = repoInfo,
            worktreeError = worktreeError,
            isBusy = isCreatingWorktree,
            onCwdChange = { customCwd = it },
            onSelectRepo = { repo ->
                selectedRepoKey = repo.key
                val (nextHost, nextCwd, nextWt) = resolveRepoHostSelection(
                    repo, selectedAgentId, selectedHostId, customCwd, worktreeMode,
                )
                selectedHostId = nextHost
                selectedAgentId = reconcileSelectedAgentId(
                    selectedAgentId = selectedAgentId,
                    selectedHost = resolveSelectedLaunchHost(launchTargets, nextHost),
                    activeAgentId = activeAgentId,
                    fallbackAgents = availableAgents,
                )
                customCwd = nextCwd
                worktreeMode = nextWt
            },
            onSelectAgent = { selectedAgentId = it },
            onSelectHost = { host ->
                selectedHostId = host.hostId
                selectedAgentId = reconcileSelectedAgentId(
                    selectedAgentId = selectedAgentId,
                    selectedHost = host,
                    activeAgentId = activeAgentId,
                    fallbackAgents = availableAgents,
                )
                if (!host.isSelf) worktreeMode = false
                customCwd = resolveHostOverrideSelection(host, launchTargets, selectedRepoKey, currentCwd)
            },
            onToggleWorktree = { next ->
                worktreeMode = next
                worktreeError = null
            },
            onBranchChange = { branchInput = it },
            onBaseRefChange = { baseRefInput = it },
            onSubmitCwd = submitCwd,
            onStartRecentCwd = { path ->
                if (worktreeMode) {
                    customCwd = path
                    worktreeError = null
                } else {
                    submitCwd(path)
                }
            },
        )
    }
}

@Composable
internal fun NewSessionPathInputRow(
    customCwd: String,
    onCwdChange: (String) -> Unit,
    worktreeMode: Boolean,
    isSubmitting: Boolean,
    allowBlankSubmit: Boolean = false,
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
            enabled = (customCwd.isNotBlank() || allowBlankSubmit) && !isSubmitting,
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
internal fun DirectoryBrowserCard(
    customCwd: String,
    dirListing: DirectoryListUi?,
    isBrowsing: Boolean,
    offlineNotice: String? = null,
    onSelectCwd: (String) -> Unit,
) {
    val canNavigate = offlineNotice == null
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
                currentPath = if (canNavigate) {
                    dirListing?.currentDir ?: customCwd.ifBlank { "/" }
                } else {
                    customCwd.ifBlank { "/" }
                },
                parentDir = if (canNavigate) dirListing?.parentDir else null,
                homeEnabled = canNavigate,
                onSelectCwd = onSelectCwd,
            )
            HorizontalDivider()
            val entries = if (canNavigate) dirListing?.entries.orEmpty() else emptyList()
            when {
                offlineNotice != null -> {
                    Text(
                        text = offlineNotice,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(12.dp),
                    )
                }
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
                            "No folders matching \"${dirListing.filter}\""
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
    homeEnabled: Boolean = true,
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
            TextButton(enabled = homeEnabled, onClick = { onSelectCwd("~") }) {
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
internal fun RecentDirectoriesSection(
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
    val selectedKey = HostProfileStore.canonicalCwdKey(selectedCwd)
    knownCwds.forEach { path ->
        val shortLabel = path.trimEnd('/').substringAfterLast('/').ifBlank { path }
        val isSelected = selectedKey.isNotEmpty() && HostProfileStore.canonicalCwdKey(path) == selectedKey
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
                tint = if (isSelected) {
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
