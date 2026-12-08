package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp

internal sealed interface GitActionDialogState {
    data class Discard(val path: String) : GitActionDialogState
    data object Commit : GitActionDialogState
    data class Push(val meta: GitRepoMetaUi) : GitActionDialogState
    data class BranchesStashes(val meta: GitRepoMetaUi, val initialTab: Int) : GitActionDialogState
}

@Suppress("LongParameterList")
@Composable
internal fun GitActionDialogHost(
    activeDialog: GitActionDialogState?,
    host: GitActionsHost,
    stagedCount: Int,
    hasUnstaged: Boolean,
    busy: Boolean,
    error: String?,
    onRunOp: (closeOnSuccess: Boolean, op: () -> Result<GitActionResultUi>) -> Unit,
    onDismiss: () -> Unit,
) {
    when (activeDialog) {
        is GitActionDialogState.Discard -> GitDiscardConfirmDialog(
            path = activeDialog.path,
            repoLabel = host.cwd,
            busy = busy,
            error = error,
            onConfirm = {
                onRunOp(true) { host.api.discard(host.wsUrl, host.token, host.cwd, listOf(activeDialog.path)) }
            },
            onDismiss = onDismiss,
        )
        GitActionDialogState.Commit -> GitCommitDialog(
            stagedCount = stagedCount,
            hasUnstaged = hasUnstaged,
            busy = busy,
            error = error,
            onCommit = { msg, stageAll ->
                onRunOp(true) { host.api.commit(host.wsUrl, host.token, host.cwd, msg, stageAll) }
            },
            onDismiss = onDismiss,
        )
        is GitActionDialogState.Push -> GitPushConfirmDialog(
            meta = activeDialog.meta,
            busy = busy,
            error = error,
            onConfirm = { setUpstream, remote ->
                onRunOp(true) {
                    host.api.sync(host.wsUrl, host.token, host.cwd, "push", remote, setUpstream, true)
                }
            },
            onDismiss = onDismiss,
        )
        is GitActionDialogState.BranchesStashes -> GitBranchesAndStashesDialog(
            meta = activeDialog.meta,
            initialTab = activeDialog.initialTab,
            busy = busy,
            error = error,
            callbacks = BranchStashCallbacks(
                onSwitchBranch = { name ->
                    onRunOp(true) { host.api.branch(host.wsUrl, host.token, host.cwd, "switch", name) }
                },
                onCreateBranch = { name ->
                    onRunOp(true) { host.api.branch(host.wsUrl, host.token, host.cwd, "create", name) }
                },
                onStashPush = { msg, inc ->
                    onRunOp(true) {
                        host.api.stash(host.wsUrl, host.token, host.cwd, "push", msg.ifBlank { null }, inc, null, false)
                    }
                },
                onStashPop = { ref ->
                    onRunOp(true) { host.api.stash(host.wsUrl, host.token, host.cwd, "pop", null, false, ref, false) }
                },
                onStashDrop = { ref ->
                    onRunOp(true) { host.api.stash(host.wsUrl, host.token, host.cwd, "drop", null, false, ref, true) }
                },
            ),
            onDismiss = onDismiss,
        )
        null -> Unit
    }
}

@Composable
internal fun GitDiscardConfirmDialog(
    path: String,
    repoLabel: String? = null,
    busy: Boolean,
    error: String?,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = { if (!busy) onDismiss() },
        title = { Text("Discard changes?") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (!repoLabel.isNullOrBlank()) {
                    Text(
                        text = repoLabel,
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Text(
                    text = "This permanently discards unstaged edits (or deletes an untracked file) for:",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Surface(
                    shape = RoundedCornerShape(8.dp),
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                ) {
                    Text(
                        text = path,
                        style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 10.dp, vertical = 7.dp),
                    )
                }
                if (!error.isNullOrBlank()) {
                    Text(
                        text = error,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            }
        },
        confirmButton = {
            Button(
                onClick = onConfirm,
                enabled = !busy,
                colors = ButtonDefaults.buttonColors(
                    containerColor = MaterialTheme.colorScheme.error,
                    contentColor = MaterialTheme.colorScheme.onError,
                ),
            ) {
                Text(if (busy) "Discarding…" else "Discard")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, enabled = !busy) { Text("Cancel") }
        },
    )
}

@Suppress("LongParameterList")
@Composable
internal fun GitCommitDialog(
    stagedCount: Int,
    hasUnstaged: Boolean,
    busy: Boolean,
    error: String?,
    onCommit: (message: String, stageAll: Boolean) -> Unit,
    onDismiss: () -> Unit,
) {
    var message by remember { mutableStateOf("") }
    var stageAll by remember(stagedCount, hasUnstaged) { mutableStateOf(stagedCount == 0 && hasUnstaged) }
    val countText = if (stagedCount > 0) {
        "$stagedCount staged file${if (stagedCount == 1) "" else "s"}"
    } else {
        "No files staged yet"
    }

    AlertDialog(
        onDismissRequest = { if (!busy) onDismiss() },
        title = { Text("Commit Changes") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(
                    text = countText,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                OutlinedTextField(
                    value = message,
                    onValueChange = { message = it },
                    enabled = !busy,
                    label = { Text("Commit message") },
                    placeholder = { Text("feat: add quick git actions") },
                    minLines = 2,
                    maxLines = 5,
                    modifier = Modifier.fillMaxWidth(),
                )
                if (hasUnstaged) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = "Stage all changes before committing",
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.weight(1f),
                        )
                        Switch(
                            checked = stageAll,
                            onCheckedChange = { stageAll = it },
                            enabled = !busy,
                        )
                    }
                }
                if (!error.isNullOrBlank()) {
                    Text(
                        text = error,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            }
        },
        confirmButton = {
            Button(
                onClick = { onCommit(message.trim(), stageAll) },
                enabled = !busy && message.trim().isNotEmpty(),
            ) {
                Text(if (busy) "Committing…" else "Commit")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, enabled = !busy) { Text("Cancel") }
        },
    )
}

@Composable
internal fun GitPushConfirmDialog(
    meta: GitRepoMetaUi,
    busy: Boolean,
    error: String?,
    onConfirm: (setUpstream: Boolean, remote: String?) -> Unit,
    onDismiss: () -> Unit,
) {
    val branch = meta.branch ?: "HEAD"
    val defaultRemote = meta.remotes.firstOrNull() ?: "origin"
    val needsUpstream = meta.upstream.isNullOrBlank()
    var setUpstream by remember(meta) { mutableStateOf(needsUpstream) }
    val targetDesc = meta.upstream ?: "$defaultRemote/$branch"

    AlertDialog(
        onDismissRequest = { if (!busy) onDismiss() },
        title = { Text("Push to Remote?") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (!meta.repoRoot.isNullOrBlank()) {
                    Text(
                        text = meta.repoRoot,
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Surface(
                    shape = RoundedCornerShape(8.dp),
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                ) {
                    val aheadText = if (meta.ahead > 0) " (${meta.ahead} ahead)" else ""
                    Text(
                        text = "$branch to $targetDesc$aheadText",
                        style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 10.dp, vertical = 7.dp),
                    )
                }
                if (needsUpstream) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = "Set upstream (-u $defaultRemote)",
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.weight(1f),
                        )
                        Switch(
                            checked = setUpstream,
                            onCheckedChange = { setUpstream = it },
                            enabled = !busy,
                        )
                    }
                }
                Text(
                    text = "Uses standard non-force git push. Any forge PR/MR URL printed by the remote will appear as a one-tap link.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                if (!error.isNullOrBlank()) {
                    Text(
                        text = error,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            }
        },
        confirmButton = {
            Button(
                onClick = { onConfirm(setUpstream, if (setUpstream) defaultRemote else null) },
                enabled = !busy,
            ) {
                Text(if (busy) "Pushing…" else "Push")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, enabled = !busy) { Text("Cancel") }
        },
    )
}
