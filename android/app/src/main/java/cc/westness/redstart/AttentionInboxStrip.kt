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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.HelpOutline
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.Notifications
import androidx.compose.material.icons.rounded.NotificationsActive
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Security
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@Composable
internal fun TopBarAttentionButton(
    counts: AttentionCountsUi,
    onClick: () -> Unit,
) {
    val total = counts.total
    val hasBlocking = counts.blockingCount > 0
    val badgeLabel = if (total > 99) "99+" else total.toString()
    IconButton(
        onClick = onClick,
        modifier = Modifier.testTag("attention_inbox_button"),
    ) {
        BadgedBox(
            badge = {
                if (total > 0) {
                    Badge(
                        containerColor = if (hasBlocking) {
                            MaterialTheme.colorScheme.error
                        } else {
                            MaterialTheme.colorScheme.primary
                        },
                        contentColor = if (hasBlocking) {
                            MaterialTheme.colorScheme.onError
                        } else {
                            MaterialTheme.colorScheme.onPrimary
                        },
                    ) {
                        Text(badgeLabel)
                    }
                }
            },
        ) {
            Icon(
                imageVector = if (hasBlocking) {
                    Icons.Rounded.NotificationsActive
                } else {
                    Icons.Rounded.Notifications
                },
                contentDescription = if (total > 0) {
                    "Needs attention ($total)"
                } else {
                    "Needs attention inbox"
                },
                tint = when {
                    hasBlocking -> MaterialTheme.colorScheme.error
                    total > 0 -> MaterialTheme.colorScheme.primary
                    else -> MaterialTheme.colorScheme.onSurfaceVariant
                },
            )
        }
    }
}

@Composable
internal fun AttentionStripBanner(
    inbox: AttentionInboxSnapshot,
    activeSessionId: String?,
    busyIds: Set<String>,
    onJump: (AttentionItemUi) -> Unit,
    onRespondPermission: (AttentionItemUi, String?, Boolean) -> Unit,
    onRespondElicitation: (AttentionItemUi, String) -> Unit,
    onDismissUnread: (String) -> Unit,
    onOpenInbox: () -> Unit,
    onResolveInterruptedRun: (AttentionItemUi, String) -> Unit = { _, _ -> },
    onResolveParkedWait: (AttentionItemUi, ParkedWaitActionRequest) -> Unit = { _, _ -> },
) {
    val item = AttentionInboxApi.pickStripItem(inbox.items, activeSessionId) ?: return
    val isBusy = item.id in busyIds
    val containerColor = when {
        item.isBlocking -> MaterialTheme.colorScheme.tertiaryContainer
        item.isError -> MaterialTheme.colorScheme.errorContainer
        else -> MaterialTheme.colorScheme.secondaryContainer
    }
    val contentColor = when {
        item.isBlocking -> MaterialTheme.colorScheme.onTertiaryContainer
        item.isError -> MaterialTheme.colorScheme.onErrorContainer
        else -> MaterialTheme.colorScheme.onSecondaryContainer
    }

    Surface(
        color = containerColor,
        contentColor = contentColor,
        shape = RoundedCornerShape(12.dp),
        modifier = Modifier
            .fillMaxWidth()
            .testTag("attention_strip")
            .clickable { onJump(item) },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 8.dp),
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
                    modifier = Modifier.size(16.dp),
                )
                AttentionAgentChip(label = item.agentLabel, contentColor = contentColor)
                Text(
                    text = item.sessionTitle,
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (inbox.counts.total > 1) {
                    TextButton(
                        onClick = onOpenInbox,
                        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                    ) {
                        Text("Inbox (${inbox.counts.total})", style = MaterialTheme.typography.labelMedium)
                    }
                }
            }
            if (item.summary.isNotBlank()) {
                Text(
                    text = item.summary,
                    style = MaterialTheme.typography.bodySmall,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            AttentionInlineActionRow(
                item = item,
                compact = true,
                enabled = !isBusy,
                showOpen = item.sessionId != activeSessionId,
                onJump = { onJump(item) },
                onRespondPermission = { optId, cancelled -> onRespondPermission(item, optId, cancelled) },
                onRespondElicitation = { action -> onRespondElicitation(item, action) },
                onDismissUnread = { onDismissUnread(item.sessionId) },
                onResolveInterruptedRun = { action -> onResolveInterruptedRun(item, action) },
                onResolveParkedWait = { req -> onResolveParkedWait(item, req) },
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun AttentionInlineActionRow(
    item: AttentionItemUi,
    compact: Boolean,
    enabled: Boolean,
    showOpen: Boolean = true,
    onJump: () -> Unit,
    onRespondPermission: (String?, Boolean) -> Unit,
    onRespondElicitation: (String) -> Unit,
    onDismissUnread: () -> Unit,
    onResolveInterruptedRun: (String) -> Unit = {},
    onResolveParkedWait: (ParkedWaitActionRequest) -> Unit = {},
) {
    val btnPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
    FlowRow(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        when (item.kind) {
            AttentionKind.PERMISSION -> PermissionInlineButtons(
                perm = item.permission,
                compact = compact,
                enabled = enabled,
                btnPadding = btnPadding,
                onRespond = onRespondPermission,
            )
            AttentionKind.ELICITATION -> ElicitationInlineButtons(
                elic = item.elicitation,
                compact = compact,
                enabled = enabled,
                btnPadding = btnPadding,
                onRespond = onRespondElicitation,
            )
            AttentionKind.INTERRUPTED_RUN -> InterruptedRunInlineButtons(
                run = item.interruptedRun,
                compact = compact,
                enabled = enabled,
                btnPadding = btnPadding,
                onResolve = onResolveInterruptedRun,
            )
            AttentionKind.PARKED_WAIT -> ParkedWaitInlineButtons(
                wait = item.parkedWait,
                compact = compact,
                enabled = enabled,
                btnPadding = btnPadding,
                onResolve = onResolveParkedWait,
            )
            AttentionKind.UNREAD_TURN -> OutlinedButton(
                onClick = onDismissUnread,
                enabled = enabled,
                contentPadding = btnPadding,
            ) {
                Icon(Icons.Rounded.Check, contentDescription = null, modifier = Modifier.size(14.dp))
                Spacer(Modifier.width(4.dp))
                Text("Dismiss", style = MaterialTheme.typography.labelMedium)
            }
        }
        if (showOpen) {
            val jumpLabel = if (item.kind == AttentionKind.ELICITATION || item.permission?.hasQuestions == true) {
                "Jump to answer"
            } else {
                "Open"
            }
            OutlinedButton(onClick = onJump, enabled = enabled, contentPadding = btnPadding) {
                Text(jumpLabel, style = MaterialTheme.typography.labelMedium)
                Spacer(Modifier.width(4.dp))
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.OpenInNew,
                    contentDescription = null,
                    modifier = Modifier.size(14.dp),
                )
            }
        }
    }
}

@Composable
private fun PermissionInlineButtons(
    perm: AttentionPermissionUi?,
    compact: Boolean,
    enabled: Boolean,
    btnPadding: PaddingValues,
    onRespond: (String?, Boolean) -> Unit,
) {
    val opts = if (perm == null || perm.hasQuestions) emptyList() else perm.options.take(if (compact) 2 else 3)
    val hasReject = opts.any { it.isReject }
    opts.forEach { opt ->
        if (opt.isReject) {
            OutlinedButton(
                onClick = { onRespond(opt.optionId, false) },
                enabled = enabled,
                contentPadding = btnPadding,
            ) { Text(opt.name, style = MaterialTheme.typography.labelMedium) }
        } else {
            Button(
                onClick = { onRespond(opt.optionId, false) },
                enabled = enabled,
                contentPadding = btnPadding,
            ) { Text(opt.name, style = MaterialTheme.typography.labelMedium) }
        }
    }
    if (!hasReject) {
        OutlinedButton(
            onClick = { onRespond(null, true) },
            enabled = enabled,
            contentPadding = btnPadding,
            colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.error),
        ) { Text("Deny", style = MaterialTheme.typography.labelMedium) }
    }
}

@Composable
private fun ElicitationInlineButtons(
    elic: AttentionElicitationUi?,
    compact: Boolean,
    enabled: Boolean,
    btnPadding: PaddingValues,
    onRespond: (String) -> Unit,
) {
    if (elic != null && elic.canQuickAccept && !compact) {
        Button(
            onClick = { onRespond("accept") },
            enabled = enabled,
            contentPadding = btnPadding,
        ) { Text("Confirm", style = MaterialTheme.typography.labelMedium) }
    }
    OutlinedButton(
        onClick = { onRespond("decline") },
        enabled = enabled,
        contentPadding = btnPadding,
    ) { Text("Decline", style = MaterialTheme.typography.labelMedium) }
}

@Composable
private fun InterruptedRunInlineButtons(
    run: AttentionInterruptedRunUi?,
    compact: Boolean,
    enabled: Boolean,
    btnPadding: PaddingValues,
    onResolve: (String) -> Unit,
) {
    if (run == null) return
    Button(
        onClick = { onResolve("resume") },
        enabled = enabled,
        contentPadding = btnPadding,
    ) {
        Icon(Icons.Rounded.PlayArrow, contentDescription = null, modifier = Modifier.size(14.dp))
        Spacer(Modifier.width(4.dp))
        Text("Resume", style = MaterialTheme.typography.labelMedium)
    }
    if (run.hasCheckpoint) {
        OutlinedButton(
            onClick = { onResolve("rewind-retry") },
            enabled = enabled,
            contentPadding = btnPadding,
        ) {
            Icon(Icons.Rounded.History, contentDescription = null, modifier = Modifier.size(14.dp))
            Spacer(Modifier.width(4.dp))
            Text(
                if (compact) "Rewind" else "Rewind & Retry",
                style = MaterialTheme.typography.labelMedium,
            )
        }
    }
    OutlinedButton(
        onClick = { onResolve("cancel") },
        enabled = enabled,
        contentPadding = btnPadding,
        colors = if (compact) {
            ButtonDefaults.outlinedButtonColors()
        } else {
            ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.error)
        },
    ) { Text(if (compact) "Dismiss" else "Cancel", style = MaterialTheme.typography.labelMedium) }
}

@Composable
internal fun AttentionAgentChip(label: String, contentColor: Color) {
    Surface(
        shape = RoundedCornerShape(999.dp),
        border = BorderStroke(1.dp, contentColor.copy(alpha = 0.28f)),
        color = Color.Transparent,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            fontFamily = FontFamily.Monospace,
            modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp),
            maxLines = 1,
        )
    }
}

@Composable
internal fun ErrorBannerCard(
    message: String,
    targetSessionId: String?,
    onJumpSession: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.errorContainer,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier
            .fillMaxWidth()
            .then(
                if (targetSessionId != null) {
                    Modifier.clickable { onJumpSession(targetSessionId) }
                } else {
                    Modifier
                },
            ),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 10.dp, vertical = 6.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(message, style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(1f))
            TextButton(onClick = onDismiss) { Text("Dismiss") }
        }
    }
}

internal fun attentionKindIcon(item: AttentionItemUi): ImageVector = when {
    item.kind == AttentionKind.PERMISSION -> Icons.Rounded.Security
    item.kind == AttentionKind.ELICITATION -> Icons.AutoMirrored.Rounded.HelpOutline
    item.kind == AttentionKind.INTERRUPTED_RUN -> Icons.Rounded.History
    item.kind == AttentionKind.PARKED_WAIT -> parkedWaitKindIcon(item)
    item.isError -> Icons.Rounded.ErrorOutline
    else -> Icons.Rounded.CheckCircle
}

@Composable
internal fun attentionKindTint(item: AttentionItemUi): Color = when {
    item.isBlocking -> MaterialTheme.colorScheme.tertiary
    item.isError -> MaterialTheme.colorScheme.error
    else -> MaterialTheme.colorScheme.primary
}

internal fun attentionKindLabel(item: AttentionItemUi): String = when {
    item.kind == AttentionKind.PERMISSION -> "Approval needed"
    item.kind == AttentionKind.ELICITATION -> "Input needed"
    item.kind == AttentionKind.INTERRUPTED_RUN -> "Interrupted run"
    item.kind == AttentionKind.PARKED_WAIT -> parkedWaitKindLabel(item)
    item.isError -> "Turn failed"
    else -> "Finished"
}
