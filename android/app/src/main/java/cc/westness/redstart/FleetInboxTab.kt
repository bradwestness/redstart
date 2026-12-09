package cc.westness.redstart

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.OpenInNew
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@Composable
internal fun AllHostsInboxContent(
    fleet: FleetUiState,
    onApprovePermission: (FleetAttentionItemUi, String) -> Unit,
    onDenyPermission: (FleetAttentionItemUi) -> Unit,
    onDeclineElicitation: (FleetAttentionItemUi) -> Unit,
    onMarkRead: (FleetAttentionItemUi) -> Unit,
    onJump: (FleetAttentionItemUi) -> Unit,
    onResolveInterruptedRun: (FleetAttentionItemUi, String) -> Unit = { _, _ -> },
    onResolveParkedWait: (FleetAttentionItemUi, ParkedWaitActionRequest) -> Unit = { _, _ -> },
) {
    Column(
        modifier = Modifier.fillMaxWidth().padding(bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (fleet.loading) LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
        FleetFeedbackBanner(fleet.feedback)
        Box(modifier = Modifier.fillMaxWidth().heightIn(max = 440.dp)) {
            FleetInboxTabContent(
                fleet = fleet,
                onApprovePermission = onApprovePermission,
                onDenyPermission = onDenyPermission,
                onDeclineElicitation = onDeclineElicitation,
                onMarkRead = onMarkRead,
                onJump = onJump,
                onResolveInterruptedRun = onResolveInterruptedRun,
                onResolveParkedWait = onResolveParkedWait,
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun FleetInboxTabContent(
    fleet: FleetUiState,
    onApprovePermission: (FleetAttentionItemUi, String) -> Unit,
    onDenyPermission: (FleetAttentionItemUi) -> Unit,
    onDeclineElicitation: (FleetAttentionItemUi) -> Unit,
    onMarkRead: (FleetAttentionItemUi) -> Unit,
    onJump: (FleetAttentionItemUi) -> Unit,
    onResolveInterruptedRun: (FleetAttentionItemUi, String) -> Unit = { _, _ -> },
    onResolveParkedWait: (FleetAttentionItemUi, ParkedWaitActionRequest) -> Unit = { _, _ -> },
) {
    if (fleet.inboxItems.isEmpty()) {
        Text(
            text = "All clear across your hosts (${fleet.inboxReachableHosts}/${fleet.inboxHostCount} hosts).",
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(vertical = 24.dp),
        )
        return
    }
    LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        items(fleet.inboxItems, key = { it.compositeKey }) { entry ->
            FleetInboxEntryCard(
                entry = entry,
                busy = entry.compositeKey in fleet.inboxBusyKeys,
                onApprovePermission = onApprovePermission,
                onDenyPermission = onDenyPermission,
                onDeclineElicitation = onDeclineElicitation,
                onMarkRead = onMarkRead,
                onJump = onJump,
                onResolveInterruptedRun = onResolveInterruptedRun,
                onResolveParkedWait = onResolveParkedWait,
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun FleetInboxEntryCard(
    entry: FleetAttentionItemUi,
    busy: Boolean,
    onApprovePermission: (FleetAttentionItemUi, String) -> Unit,
    onDenyPermission: (FleetAttentionItemUi) -> Unit,
    onDeclineElicitation: (FleetAttentionItemUi) -> Unit,
    onMarkRead: (FleetAttentionItemUi) -> Unit,
    onJump: (FleetAttentionItemUi) -> Unit,
    onResolveInterruptedRun: (FleetAttentionItemUi, String) -> Unit,
    onResolveParkedWait: (FleetAttentionItemUi, ParkedWaitActionRequest) -> Unit,
) {
    FleetCardSurface {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            FleetHostBadge(entry.hostAgentBadge)
            OutlinedButton(onClick = { onJump(entry) }, enabled = !busy) {
                Icon(Icons.AutoMirrored.Filled.OpenInNew, contentDescription = null, modifier = Modifier.size(15.dp))
                Text(if (entry.isSelf) " Open" else " Switch")
            }
        }
        Text(
            text = entry.item.sessionTitle.ifBlank { entry.item.sessionId },
            style = MaterialTheme.typography.titleSmall,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        if (entry.item.summary.isNotBlank()) {
            Text(
                text = entry.item.summary,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
        entry.item.interruptedRun?.let { run ->
            if (!run.diffSummary.isNullOrBlank() || !run.worktreePath.isNullOrBlank()) {
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    run.diffSummary?.takeIf { it.isNotBlank() }?.let { FleetHostBadge(it) }
                    if (!run.worktreePath.isNullOrBlank()) FleetHostBadge("worktree")
                }
            }
        }
        entry.item.parkedWait?.let { wait ->
            ParkedWaitMetadataChips(wait)
        }
        FleetInboxEntryActions(
            entry = entry,
            busy = busy,
            onApprovePermission = onApprovePermission,
            onDenyPermission = onDenyPermission,
            onDeclineElicitation = onDeclineElicitation,
            onMarkRead = onMarkRead,
            onResolveInterruptedRun = onResolveInterruptedRun,
            onResolveParkedWait = onResolveParkedWait,
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun FleetInboxEntryActions(
    entry: FleetAttentionItemUi,
    busy: Boolean,
    onApprovePermission: (FleetAttentionItemUi, String) -> Unit,
    onDenyPermission: (FleetAttentionItemUi) -> Unit,
    onDeclineElicitation: (FleetAttentionItemUi) -> Unit,
    onMarkRead: (FleetAttentionItemUi) -> Unit,
    onResolveInterruptedRun: (FleetAttentionItemUi, String) -> Unit,
    onResolveParkedWait: (FleetAttentionItemUi, ParkedWaitActionRequest) -> Unit,
) {
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        val perm = entry.item.permission
        val elicit = entry.item.elicitation
        val run = entry.item.interruptedRun
        val wait = entry.item.parkedWait
        when {
            perm != null -> {
                perm.options.firstOrNull()?.let { opt ->
                    Button(onClick = { onApprovePermission(entry, opt.optionId) }, enabled = !busy) {
                        Icon(Icons.Default.Check, contentDescription = null, modifier = Modifier.size(15.dp))
                        Text(" ${opt.name}")
                    }
                }
                OutlinedButton(onClick = { onDenyPermission(entry) }, enabled = !busy) {
                    Icon(Icons.Default.Close, contentDescription = null, modifier = Modifier.size(15.dp))
                    Text(" Deny")
                }
            }
            elicit != null -> {
                OutlinedButton(onClick = { onDeclineElicitation(entry) }, enabled = !busy) {
                    Icon(Icons.Default.Close, contentDescription = null, modifier = Modifier.size(15.dp))
                    Text(" Decline")
                }
            }
            run != null -> {
                Button(onClick = { onResolveInterruptedRun(entry, "resume") }, enabled = !busy) {
                    Icon(Icons.Rounded.PlayArrow, contentDescription = null, modifier = Modifier.size(15.dp))
                    Text(" Resume")
                }
                if (run.hasCheckpoint) {
                    OutlinedButton(onClick = { onResolveInterruptedRun(entry, "rewind-retry") }, enabled = !busy) {
                        Icon(Icons.Rounded.History, contentDescription = null, modifier = Modifier.size(15.dp))
                        Text(" Rewind & Retry")
                    }
                }
                OutlinedButton(
                    onClick = { onResolveInterruptedRun(entry, "cancel") },
                    enabled = !busy,
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.error),
                ) {
                    Icon(Icons.Default.Close, contentDescription = null, modifier = Modifier.size(15.dp))
                    Text(" Cancel")
                }
            }
            wait != null -> {
                ParkedWaitInlineButtons(
                    wait = wait,
                    compact = false,
                    enabled = !busy,
                    btnPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
                    onResolve = { req -> onResolveParkedWait(entry, req) },
                )
            }
            else -> {
                OutlinedButton(onClick = { onMarkRead(entry) }, enabled = !busy) {
                    Icon(Icons.Default.Check, contentDescription = null, modifier = Modifier.size(15.dp))
                    Text(" Mark read")
                }
            }
        }
    }
}
