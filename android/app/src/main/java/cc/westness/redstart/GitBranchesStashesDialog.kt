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
import androidx.compose.material.icons.filled.ArrowDownward
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

internal data class BranchStashCallbacks(
    val onSwitchBranch: (String) -> Unit,
    val onCreateBranch: (String) -> Unit,
    val onStashPush: (message: String, includeUntracked: Boolean) -> Unit,
    val onStashPop: (refName: String) -> Unit,
    val onStashDrop: (refName: String) -> Unit,
)

@Suppress("LongParameterList")
@Composable
internal fun GitBranchesAndStashesDialog(
    meta: GitRepoMetaUi,
    initialTab: Int,
    busy: Boolean,
    error: String?,
    callbacks: BranchStashCallbacks,
    onDismiss: () -> Unit,
) {
    var tab by remember(initialTab) { mutableIntStateOf(initialTab) }
    var newBranch by remember { mutableStateOf("") }
    var stashMsg by remember { mutableStateOf("") }
    var includeUntracked by remember { mutableStateOf(true) }
    var confirmDropRef by remember { mutableStateOf<String?>(null) }
    val isDirty = meta.stagedCount + meta.unstagedCount + meta.untrackedCount > 0

    AlertDialog(
        onDismissRequest = { if (!busy) onDismiss() },
        title = { Text("Branches & Stashes") },
        text = {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 380.dp)
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    FilterChip(
                        selected = tab == 0,
                        onClick = { tab = 0 },
                        label = { Text("Branches (${meta.branches.size})") },
                    )
                    FilterChip(
                        selected = tab == 1,
                        onClick = { tab = 1 },
                        label = { Text("Stashes (${meta.stashes.size})") },
                    )
                }
                if (!error.isNullOrBlank()) {
                    Text(
                        text = error,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
                if (tab == 0) {
                    BranchesDialogPane(
                        branches = meta.branches,
                        newBranch = newBranch,
                        busy = busy,
                        onNewBranchChange = { newBranch = it },
                        onCreateBranch = {
                            val trimmed = newBranch.trim()
                            if (trimmed.isNotEmpty()) callbacks.onCreateBranch(trimmed)
                        },
                        onSwitchBranch = callbacks.onSwitchBranch,
                    )
                } else {
                    StashesDialogPane(
                        stashes = meta.stashes,
                        isDirty = isDirty,
                        stashMsg = stashMsg,
                        includeUntracked = includeUntracked,
                        confirmDropRef = confirmDropRef,
                        busy = busy,
                        onStashMsgChange = { stashMsg = it },
                        onIncludeUntrackedChange = { includeUntracked = it },
                        onStashPush = { callbacks.onStashPush(stashMsg.trim(), includeUntracked) },
                        onStashPop = callbacks.onStashPop,
                        onRequestDrop = { ref ->
                            if (confirmDropRef == ref) {
                                confirmDropRef = null
                                callbacks.onStashDrop(ref)
                            } else {
                                confirmDropRef = ref
                            }
                        },
                    )
                }
            }
        },
        confirmButton = {
            TextButton(onClick = onDismiss, enabled = !busy) { Text("Close") }
        },
    )
}

@Suppress("LongParameterList")
@Composable
private fun BranchesDialogPane(
    branches: List<GitBranchEntryUi>,
    newBranch: String,
    busy: Boolean,
    onNewBranchChange: (String) -> Unit,
    onCreateBranch: () -> Unit,
    onSwitchBranch: (String) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        OutlinedTextField(
            value = newBranch,
            onValueChange = onNewBranchChange,
            enabled = !busy,
            singleLine = true,
            placeholder = { Text("New branch…") },
            textStyle = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
            modifier = Modifier.weight(1f),
        )
        Button(
            onClick = onCreateBranch,
            enabled = !busy && newBranch.trim().isNotEmpty(),
        ) {
            Text("Create")
        }
    }
    if (branches.isEmpty()) {
        Text(
            text = "No local branches yet.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        return
    }
    branches.forEach { b ->
        Surface(
            shape = RoundedCornerShape(8.dp),
            color = if (b.isCurrent) {
                MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.45f)
            } else {
                MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f)
            },
            border = BorderStroke(
                1.dp,
                if (b.isCurrent) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant,
            ),
            modifier = Modifier
                .fillMaxWidth()
                .clickable(enabled = !busy && !b.isCurrent) { onSwitchBranch(b.name) },
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 10.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = b.name,
                    style = MaterialTheme.typography.bodySmall.copy(
                        fontFamily = FontFamily.Monospace,
                        fontWeight = if (b.isCurrent) FontWeight.SemiBold else FontWeight.Normal,
                    ),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (b.ahead > 0) {
                    Icon(Icons.Default.ArrowUpward, contentDescription = null, modifier = Modifier.size(12.dp))
                    Text("${b.ahead}", style = MaterialTheme.typography.labelSmall)
                }
                if (b.behind > 0) {
                    Icon(Icons.Default.ArrowDownward, contentDescription = null, modifier = Modifier.size(12.dp))
                    Text("${b.behind}", style = MaterialTheme.typography.labelSmall)
                }
                if (b.isCurrent) {
                    Text(
                        text = "Current",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
            }
        }
    }
}

@Suppress("LongParameterList")
@Composable
private fun StashesDialogPane(
    stashes: List<GitStashEntryUi>,
    isDirty: Boolean,
    stashMsg: String,
    includeUntracked: Boolean,
    confirmDropRef: String?,
    busy: Boolean,
    onStashMsgChange: (String) -> Unit,
    onIncludeUntrackedChange: (Boolean) -> Unit,
    onStashPush: () -> Unit,
    onStashPop: (String) -> Unit,
    onRequestDrop: (String) -> Unit,
) {
    if (isDirty) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            OutlinedTextField(
                value = stashMsg,
                onValueChange = onStashMsgChange,
                enabled = !busy,
                singleLine = true,
                placeholder = { Text("Optional stash message") },
                textStyle = MaterialTheme.typography.bodySmall,
                modifier = Modifier.weight(1f),
            )
            Button(onClick = onStashPush, enabled = !busy) { Text("Stash") }
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "Include untracked files (-u)",
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.weight(1f),
            )
            Switch(
                checked = includeUntracked,
                onCheckedChange = onIncludeUntrackedChange,
                enabled = !busy,
            )
        }
    } else {
        Text(
            text = "Working tree is clean.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
    if (stashes.isEmpty()) {
        Text(
            text = "No stashes saved.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        return
    }
    stashes.forEach { s ->
        val confirming = confirmDropRef == s.refName
        Surface(
            shape = RoundedCornerShape(8.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 10.dp, vertical = 7.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = "${s.refName} ${s.age}".trim(),
                        style = MaterialTheme.typography.labelSmall.copy(
                            fontFamily = FontFamily.Monospace,
                            fontWeight = FontWeight.SemiBold,
                        ),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = s.message,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                OutlinedButton(onClick = { onStashPop(s.refName) }, enabled = !busy) {
                    Text("Pop", style = MaterialTheme.typography.labelSmall)
                }
                if (confirming) {
                    Button(
                        onClick = { onRequestDrop(s.refName) },
                        enabled = !busy,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = MaterialTheme.colorScheme.error,
                            contentColor = MaterialTheme.colorScheme.onError,
                        ),
                    ) {
                        Text("Drop?", style = MaterialTheme.typography.labelSmall)
                    }
                } else {
                    IconButton(
                        onClick = { onRequestDrop(s.refName) },
                        enabled = !busy,
                        modifier = Modifier.size(32.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Default.Delete,
                            contentDescription = "Drop stash",
                            tint = MaterialTheme.colorScheme.error,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
            }
        }
    }
}
