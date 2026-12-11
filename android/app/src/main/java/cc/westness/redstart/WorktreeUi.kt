package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AccountTree
import androidx.compose.material.icons.filled.DeleteOutline
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import uniffi.redstart_core.SessionInfo
import java.util.concurrent.atomic.AtomicLong

@Composable
internal fun WorktreeSessionBadgeRow(
    worktree: WorktreeInfoUi,
    onCleanup: () -> Unit,
) {
    val isDark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val status = remember(worktree) { WorktreeLogic.formatStatus(worktree) }
    val statusColor = when (status.tone) {
        WorktreeStatusTone.MERGED -> if (isDark) Color(0xFF4ADE80) else Color(0xFF15803D)
        WorktreeStatusTone.DIRTY -> if (isDark) Color(0xFFFBBF24) else Color(0xFFB45309)
        WorktreeStatusTone.ACTIVE -> MaterialTheme.colorScheme.onSurfaceVariant
    }
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Icon(
            imageVector = Icons.Default.AccountTree,
            contentDescription = "Git worktree",
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(12.dp),
        )
        Text(
            text = worktree.branch ?: worktree.headSha.ifBlank { "detached" },
            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false),
        )
        Surface(
            shape = RoundedCornerShape(999.dp),
            color = statusColor.copy(alpha = 0.14f),
            border = BorderStroke(0.5.dp, statusColor.copy(alpha = 0.45f)),
        ) {
            Text(
                text = status.label,
                style = MaterialTheme.typography.labelSmall,
                color = statusColor,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp),
            )
        }
        IconButton(
            onClick = onCleanup,
            modifier = Modifier.size(22.dp),
        ) {
            Icon(
                imageVector = Icons.Default.DeleteOutline,
                contentDescription = "Clean up worktree",
                tint = if (status.tone == WorktreeStatusTone.MERGED) statusColor else MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(14.dp),
            )
        }
    }
}

@Suppress("LongParameterList")
@Composable
internal fun WorktreeOptionSection(
    worktreeMode: Boolean,
    enabled: Boolean,
    onToggle: (Boolean) -> Unit,
    branchInput: String,
    onBranchChange: (String) -> Unit,
    baseRefInput: String,
    onBaseRefChange: (String) -> Unit,
    repoInfo: WorktreeListResultUi?,
    errorMessage: String?,
    isSubmitting: Boolean,
) {
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = if (worktreeMode) 0.4f else 0.22f),
        border = BorderStroke(
            1.dp,
            if (worktreeMode) MaterialTheme.colorScheme.primary.copy(alpha = 0.5f)
            else MaterialTheme.colorScheme.outlineVariant,
        ),
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 20.dp, vertical = 4.dp),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable(enabled = enabled) { onToggle(!worktreeMode) }
                    .padding(horizontal = 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(
                    imageVector = Icons.Default.AccountTree,
                    contentDescription = null,
                    tint = if (worktreeMode) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(18.dp),
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text(text = "Create isolated Git worktree", style = MaterialTheme.typography.bodyMedium)
                    Text(
                        text = "Optional · branch off in a clean working copy",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(checked = worktreeMode, enabled = enabled, onCheckedChange = onToggle)
            }
            if (worktreeMode) {
                HorizontalDivider()
                NewWorktreeFormPanel(
                    branchInput = branchInput,
                    onBranchChange = onBranchChange,
                    baseRefInput = baseRefInput,
                    onBaseRefChange = onBaseRefChange,
                    repoInfo = repoInfo,
                    errorMessage = errorMessage,
                    isSubmitting = isSubmitting,
                )
            }
        }
    }
}

@Composable
internal fun NewWorktreeFormPanel(
    branchInput: String,
    onBranchChange: (String) -> Unit,
    baseRefInput: String,
    onBaseRefChange: (String) -> Unit,
    repoInfo: WorktreeListResultUi?,
    errorMessage: String?,
    isSubmitting: Boolean,
) {
    Column(
        modifier = Modifier.padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) {
            OutlinedTextField(
                value = branchInput,
                onValueChange = onBranchChange,
                label = { Text("Branch (optional)") },
                placeholder = { Text("feat/my-task") },
                singleLine = true,
                enabled = !isSubmitting,
                modifier = Modifier.weight(1.7f),
            )
            OutlinedTextField(
                value = baseRefInput,
                onValueChange = onBaseRefChange,
                label = { Text("Base") },
                placeholder = { Text("main") },
                singleLine = true,
                enabled = !isSubmitting,
                modifier = Modifier.weight(1f),
            )
        }
        val noteText = when {
            repoInfo == null -> "Creates an isolated worktree under .redstart-worktrees/"
            repoInfo.isRepo -> "Creates an isolated worktree off ${repoInfo.defaultBaseRef ?: "HEAD"} under .redstart-worktrees/"
            else -> "Selected folder is not a Git repository."
        }
        Text(
            text = noteText,
            style = MaterialTheme.typography.labelSmall,
            color = if (repoInfo != null && !repoInfo.isRepo) {
                MaterialTheme.colorScheme.error
            } else {
                MaterialTheme.colorScheme.onSurfaceVariant
            },
        )
        if (!errorMessage.isNullOrBlank()) {
            Text(
                text = errorMessage,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
            )
        }
    }
}

private fun formatCleanupStatusMessage(worktree: WorktreeInfoUi): String = when {
    worktree.locked -> "Warning: this worktree is locked. Unlock it or enable force remove."
    worktree.isDirty -> "Warning: this worktree has uncommitted changes."
    !worktree.isMerged -> "Warning: branch has ${worktree.ahead} unmerged commit${if (worktree.ahead == 1) "" else "s"} vs ${worktree.baseRef ?: "main"}."
    worktree.prunable -> "Worktree folder is missing on disk and branch is merged — safe to prune."
    else -> "Merged into ${worktree.baseRef ?: "main"} and clean — safe to remove."
}

@Composable
internal fun WorktreeCleanupDialog(
    worktree: WorktreeInfoUi,
    sessionId: String?,
    isBusy: Boolean,
    errorMessage: String?,
    onConfirm: (deleteBranch: Boolean, force: Boolean, archiveSession: Boolean) -> Unit,
    onDismiss: () -> Unit,
) {
    val branchName = worktree.branch ?: worktree.headSha.ifBlank { "detached" }
    val isSafe = worktree.isMerged && !worktree.isDirty && !worktree.locked
    var deleteBranch by remember(worktree.path) { mutableStateOf(worktree.isMerged) }
    var archiveSession by remember(worktree.path, sessionId) { mutableStateOf(!sessionId.isNullOrBlank()) }
    var forceRemove by remember(worktree.path) { mutableStateOf(false) }
    val statusMsg = remember(worktree) { formatCleanupStatusMessage(worktree) }

    AlertDialog(
        onDismissRequest = { if (!isBusy) onDismiss() },
        title = { Text("Clean Up Worktree") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Icons.Default.AccountTree, contentDescription = null, modifier = Modifier.size(16.dp))
                    Text(
                        text = branchName,
                        style = MaterialTheme.typography.labelLarge.copy(fontFamily = FontFamily.Monospace),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Text(
                    text = worktree.path,
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Surface(
                    shape = RoundedCornerShape(8.dp),
                    color = if (isSafe) {
                        MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.35f)
                    } else {
                        MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.45f)
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = statusMsg,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.padding(8.dp),
                    )
                }
                WorktreeCheckboxRow(
                    checked = deleteBranch,
                    enabled = !isBusy,
                    label = "Delete local branch $branchName",
                    onCheckedChange = { deleteBranch = it },
                )
                if (!sessionId.isNullOrBlank()) {
                    WorktreeCheckboxRow(
                        checked = archiveSession,
                        enabled = !isBusy,
                        label = "Archive session in drawer",
                        onCheckedChange = { archiveSession = it },
                    )
                }
                if (!isSafe) {
                    WorktreeCheckboxRow(
                        checked = forceRemove,
                        enabled = !isBusy,
                        label = "Force remove (discard uncommitted/unmerged changes)",
                        onCheckedChange = { forceRemove = it },
                    )
                }
                if (!errorMessage.isNullOrBlank()) {
                    Text(
                        text = errorMessage,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            }
        },
        confirmButton = {
            Button(
                enabled = !isBusy,
                colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error),
                onClick = { if (!isBusy) onConfirm(deleteBranch, forceRemove, archiveSession) },
            ) {
                Text(if (isBusy) "Removing…" else "Remove")
            }
        },
        dismissButton = {
            TextButton(enabled = !isBusy, onClick = onDismiss) { Text("Cancel") }
        },
    )
}

@Composable
private fun WorktreeCheckboxRow(
    checked: Boolean,
    enabled: Boolean,
    label: String,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .clickable(enabled = enabled) { onCheckedChange(!checked) },
    ) {
        Checkbox(checked = checked, onCheckedChange = onCheckedChange, enabled = enabled)
        Text(text = label, style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(1f))
    }
}

internal data class WorktreeCleanupTarget(
    val worktree: WorktreeInfoUi,
    val sessionId: String?,
)

@Composable
internal fun WorktreeCleanupDialogHost(
    cleanupTarget: WorktreeCleanupTarget?,
    onCleanup: suspend (
        target: WorktreeCleanupTarget,
        deleteBranch: Boolean,
        force: Boolean,
        archiveSession: Boolean,
    ) -> Result<WorktreeCleanupResultUi>,
    onDismissCleanup: () -> Unit,
) {
    val hostScope = rememberCoroutineScope()
    val cleanupSeq = remember { AtomicLong(0L) }
    val activeSeq = remember(cleanupTarget) { cleanupSeq.incrementAndGet() }
    var cleanupBusy by remember(activeSeq) { mutableStateOf(false) }
    var cleanupError by remember(activeSeq) { mutableStateOf<String?>(null) }
    val latestOnCleanup by rememberUpdatedState(onCleanup)
    val latestOnDismiss by rememberUpdatedState(onDismissCleanup)

    DisposableEffect(Unit) {
        onDispose { cleanupSeq.incrementAndGet() }
    }

    cleanupTarget?.let { target ->
        key(activeSeq) {
            WorktreeCleanupDialog(
                worktree = target.worktree,
                sessionId = target.sessionId,
                isBusy = cleanupBusy,
                errorMessage = cleanupError,
                onConfirm = { delBranch, force, archive ->
                    if (cleanupBusy || activeSeq != cleanupSeq.get()) return@WorktreeCleanupDialog
                    val seq = activeSeq
                    cleanupBusy = true
                    cleanupError = null
                    hostScope.launch {
                        val res = try {
                            latestOnCleanup(target, delBranch, force, archive)
                        } catch (e: CancellationException) {
                            throw e
                        } catch (e: Exception) {
                            Result.failure(e)
                        }
                        if (seq != cleanupSeq.get()) return@launch
                        cleanupBusy = false
                        res.onSuccess { latestOnDismiss() }
                            .onFailure { cleanupError = it.message ?: "Cleanup failed" }
                    }
                },
                onDismiss = {
                    if (!cleanupBusy && activeSeq == cleanupSeq.get()) {
                        latestOnDismiss()
                    }
                },
            )
        }
    }
}

@Composable
@Suppress("LongParameterList")
internal fun SessionDrawerSheetsHost(
    state: RedstartUiState,
    vm: RedstartViewModel,
    knownCwds: List<String>,
    sessionActionsTarget: SessionInfo?,
    showNewSessionSheet: Boolean,
    startInWorktreeMode: Boolean,
    cleanupTarget: WorktreeCleanupTarget?,
    onDismissSessionActions: () -> Unit,
    onDismissNewSession: () -> Unit,
    onDismissCleanup: () -> Unit,
    onCloseDrawer: () -> Unit,
    sessionActionsItem: UnifiedSessionUi? = null,
    onSessionMetaMutated: () -> Unit = {},
    onRequestTeleport: ((TeleportRequestTarget) -> Unit)? = null,
    onRequestHandoff: ((HandoffRequestTarget) -> Unit)? = null,
) {
    sessionActionsTarget?.let { target ->
        val isOther = sessionActionsItem != null && sessionActionsItem.agentId.isNotBlank() && sessionActionsItem.agentId != state.activeAgentId
        val isPinned = if (isOther) sessionActionsItem.pinned else target.id in state.pinnedSessionIds
        val isArchived = if (isOther) sessionActionsItem.archived else target.id in state.archivedSessionIds
        SessionActionsBottomSheet(
            session = target,
            isPinned = isPinned,
            isArchived = isArchived,
            canFork = !isOther && state.agentCapabilities?.forkSession == true,
            canClose = !isOther && state.agentCapabilities?.closeSession == true,
            onTogglePin = { vm.setSessionPinned(target, !isPinned, onSessionMetaMutated) },
            onToggleArchive = {
                if (isArchived) vm.unarchiveSession(target, onSessionMetaMutated)
                else vm.archiveSession(target, onSessionMetaMutated)
            },
            onFork = { vm.forkSession(target); onCloseDrawer() },
            onClose = { vm.closeSession(target) },
            onTeleport = buildSessionTeleportAction(target, state, sessionActionsItem, onCloseDrawer, onRequestTeleport),
            onHandoff = buildSessionHandoffAction(target, state, sessionActionsItem, onCloseDrawer, onRequestHandoff),
            onDismiss = onDismissSessionActions,
        )
    }
    if (showNewSessionSheet) {
        NewSessionRepoBottomSheet(
            currentCwd = state.cwd,
            knownCwds = knownCwds,
            initialWorktreeMode = startInWorktreeMode,
            onStartInCwd = { path -> vm.startNewSessionInCwd(path); onCloseDrawer() },
            onProbeWorktrees = { cwd -> vm.worktrees.probeRepo(cwd) },
            onCreateWorktree = { repoCwd, branch, baseRef, targetAgentId ->
                createWorktreeForSelectedAgent(state, vm, repoCwd, branch, baseRef, targetAgentId, onCloseDrawer)
            },
            activeAgentId = state.activeAgentId,
            availableAgents = state.availableAgents,
            onLoadLaunchTargets = {
                if (state.isConnected) UnifiedMenuApi.fetchLaunchTargets(state.url, state.token) else null
            },
            onSmartLaunch = { hostId, agentId, cwd ->
                executeSmartLaunchFromSheet(state, vm, hostId, agentId, cwd, onCloseDrawer)
            },
            onDismiss = onDismissNewSession,
            onBrowseDirs = vm::browseDirectories,
        )
    }

    WorktreeCleanupDialogHost(
        cleanupTarget = cleanupTarget,
        onCleanup = { target, delBranch, force, archive ->
            vm.worktrees.cleanup(
                wt = target.worktree,
                deleteBranch = delBranch,
                force = force,
                archiveSessionId = if (archive) target.sessionId else null,
            )
        },
        onDismissCleanup = onDismissCleanup,
    )
}
