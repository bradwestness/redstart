package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@OptIn(ExperimentalMaterial3Api::class)
@Suppress("LongParameterList")
@Composable
internal fun AttentionInboxSheet(
    inbox: AttentionInboxSnapshot,
    busyIds: Set<String>,
    feedback: String? = null,
    onDismissFeedback: () -> Unit = {},
    onDismiss: () -> Unit,
    onMarkAllRead: () -> Unit,
    onJump: (AttentionItemUi) -> Unit,
    onRespondPermission: (AttentionItemUi, String?, Boolean) -> Unit,
    onRespondElicitation: (AttentionItemUi, String) -> Unit,
    onDismissUnread: (String) -> Unit,
    onResolveInterruptedRun: (AttentionItemUi, String) -> Unit = { _, _ -> },
    onResolveParkedWait: (AttentionItemUi, ParkedWaitActionRequest) -> Unit = { _, _ -> },
    onAllHostsSelected: (() -> Unit)? = null,
    allHostsContent: (@Composable () -> Unit)? = null,
    initialAllHosts: Boolean = false,
) {
    var allHostsScope by remember(initialAllHosts) {
        mutableStateOf(initialAllHosts && allHostsContent != null)
    }

    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 4.dp)
                .testTag("attention_inbox_sheet"),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Column {
                    Text(
                        text = "Needs Attention",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    if (!allHostsScope && inbox.counts.total > 0) {
                        Text(
                            text = formatAttentionBreakdown(inbox.counts),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                if (!allHostsScope && inbox.counts.unreadTurns > 0) {
                    TextButton(onClick = onMarkAllRead) {
                        Icon(Icons.Rounded.Check, contentDescription = null, modifier = Modifier.size(16.dp))
                        Spacer(Modifier.width(4.dp))
                        Text("Mark all read")
                    }
                }
            }

            if (allHostsContent != null) {
                HostScopeToggleRow(
                    allHosts = allHostsScope,
                    onSelectScope = { all ->
                        allHostsScope = all
                        if (all) onAllHostsSelected?.invoke()
                    },
                )
            }

            if (allHostsScope && allHostsContent != null) {
                allHostsContent()
                return@ModalBottomSheet
            }

            if (!feedback.isNullOrBlank()) {
                Surface(
                    color = MaterialTheme.colorScheme.tertiaryContainer,
                    contentColor = MaterialTheme.colorScheme.onTertiaryContainer,
                    shape = RoundedCornerShape(10.dp),
                    modifier = Modifier.fillMaxWidth().testTag("attention_sheet_feedback"),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(feedback, style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(1f))
                        TextButton(onClick = onDismissFeedback) { Text("Dismiss") }
                    }
                }
            }

            if (inbox.items.isEmpty()) {
                Surface(
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(20.dp),
                        horizontalArrangement = Arrangement.Center,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.CheckCircle,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.size(20.dp),
                        )
                        Spacer(Modifier.width(8.dp))
                        Text(
                            text = "All caught up — no agents need attention.",
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            } else {
                LazyColumn(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 460.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                    contentPadding = PaddingValues(bottom = 24.dp),
                ) {
                    items(inbox.items, key = { it.id }) { item ->
                        AttentionInboxCard(
                            item = item,
                            enabled = item.id !in busyIds,
                            onJump = {
                                onDismiss()
                                onJump(item)
                            },
                            onRespondPermission = { optId, cancelled ->
                                onRespondPermission(item, optId, cancelled)
                            },
                            onRespondElicitation = { action ->
                                onRespondElicitation(item, action)
                            },
                            onDismissUnread = { onDismissUnread(item.sessionId) },
                            onResolveInterruptedRun = { action ->
                                onResolveInterruptedRun(item, action)
                            },
                            onResolveParkedWait = { req ->
                                onResolveParkedWait(item, req)
                            },
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun AttentionInboxCard(
    item: AttentionItemUi,
    enabled: Boolean,
    onJump: () -> Unit,
    onRespondPermission: (String?, Boolean) -> Unit,
    onRespondElicitation: (String) -> Unit,
    onDismissUnread: () -> Unit,
    onResolveInterruptedRun: (String) -> Unit = {},
    onResolveParkedWait: (ParkedWaitActionRequest) -> Unit = {},
) {
    val borderColor = when {
        item.isBlocking -> MaterialTheme.colorScheme.tertiary.copy(alpha = 0.5f)
        item.isError -> MaterialTheme.colorScheme.error.copy(alpha = 0.5f)
        else -> MaterialTheme.colorScheme.outlineVariant
    }
    Surface(
        shape = RoundedCornerShape(12.dp),
        border = BorderStroke(1.dp, borderColor),
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onJump),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(
                    imageVector = attentionKindIcon(item),
                    contentDescription = null,
                    tint = attentionKindTint(item),
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = attentionKindLabel(item),
                    style = MaterialTheme.typography.labelMedium,
                    color = attentionKindTint(item),
                    fontWeight = FontWeight.SemiBold,
                )
                AttentionAgentChip(
                    label = item.agentLabel,
                    contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                item.scheduleName?.let { sched ->
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.Schedule,
                            contentDescription = "Scheduled task",
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(12.dp),
                        )
                        Text(
                            text = sched,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
            Text(
                text = item.sessionTitle,
                style = MaterialTheme.typography.titleSmall,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (item.summary.isNotBlank()) {
                Text(
                    text = item.summary,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            item.interruptedRun?.let { run ->
                if (!run.diffSummary.isNullOrBlank() || !run.worktreePath.isNullOrBlank()) {
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        run.diffSummary?.takeIf { it.isNotBlank() }?.let { diff ->
                            AttentionAgentChip(
                                label = diff,
                                contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        if (!run.worktreePath.isNullOrBlank()) {
                            AttentionAgentChip(
                                label = "worktree",
                                contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
            item.parkedWait?.let { wait ->
                ParkedWaitMetadataChips(wait)
            }
            AttentionInlineActionRow(
                item = item,
                compact = false,
                enabled = enabled,
                onJump = onJump,
                onRespondPermission = onRespondPermission,
                onRespondElicitation = onRespondElicitation,
                onDismissUnread = onDismissUnread,
                onResolveInterruptedRun = onResolveInterruptedRun,
                onResolveParkedWait = onResolveParkedWait,
            )
        }
    }
}

private fun formatAttentionBreakdown(counts: AttentionCountsUi): String {
    val parts = ArrayList<String>(4)
    if (counts.permissions > 0) {
        parts.add("${counts.permissions} approval${if (counts.permissions == 1) "" else "s"}")
    }
    if (counts.elicitations > 0) parts.add("${counts.elicitations} input")
    if (counts.interruptedRuns > 0) parts.add("${counts.interruptedRuns} interrupted")
    if (counts.waitingHuman > 0) parts.add("${counts.waitingHuman} awaiting reply")
    val passiveParked = (counts.parkedWaits - counts.waitingHuman).coerceAtLeast(0)
    if (passiveParked > 0) parts.add("$passiveParked parked")
    if (counts.unreadTurns > 0) parts.add("${counts.unreadTurns} unread")
    return parts.joinToString(" · ")
}
