package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.VolumeOff
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.filled.Hub
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material.icons.outlined.SpaceDashboard
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun RedstartTopBar(
    state: RedstartUiState,
    birdRes: Int,
    showWorkspaceSheet: Boolean,
    showUsageSheet: Boolean,
    onOpenDrawer: () -> Unit,
    onOpenWorkspaceFromTitle: () -> Unit,
    onOpenAttention: () -> Unit,
    onToggleUsage: () -> Unit,
    onToggleVoiceReplies: () -> Unit,
    onOpenPanels: () -> Unit = {},
    onOpenAgentHub: () -> Unit = {},
    onOpenPrivateShellTab: (String?) -> Unit = {},
    onToggleWorkspace: () -> Unit,
) {
    TopAppBar(
        navigationIcon = {
            IconButton(
                onClick = onOpenDrawer,
                modifier = Modifier
                    .padding(start = 6.dp)
                    .size(52.dp)
                    .nudgeAnchor(NudgeId.HOST_SWITCHER),
            ) {
                Box(contentAlignment = Alignment.Center) {
                    Image(
                        painter = painterResource(birdRes),
                        contentDescription = "Open Redstart menu",
                        modifier = Modifier.size(48.dp).clip(CircleShape),
                    )
                    if (state.sessionsAwaitingAttention.isNotEmpty()) {
                        Surface(
                            shape = CircleShape,
                            color = MaterialTheme.colorScheme.primary,
                            border = BorderStroke(2.dp, MaterialTheme.colorScheme.surface),
                            modifier = Modifier.align(Alignment.TopEnd).size(12.dp),
                        ) {}
                    }
                }
            }
        },
        title = {
            RedstartTopBarTitle(state = state, onOpenWorkspace = onOpenWorkspaceFromTitle)
        },
        actions = {
            RedstartTopBarActions(
                state = state,
                showWorkspaceSheet = showWorkspaceSheet,
                showUsageSheet = showUsageSheet,
                onOpenAttention = onOpenAttention,
                onToggleUsage = onToggleUsage,
                onToggleVoiceReplies = onToggleVoiceReplies,
                onOpenPanels = onOpenPanels,
                onOpenAgentHub = onOpenAgentHub,
                onOpenPrivateShellTab = onOpenPrivateShellTab,
                onToggleWorkspace = onToggleWorkspace,
            )
        },
    )
}

@Composable
private fun RedstartTopBarActions(
    state: RedstartUiState,
    showWorkspaceSheet: Boolean,
    showUsageSheet: Boolean,
    onOpenAttention: () -> Unit,
    onToggleUsage: () -> Unit,
    onToggleVoiceReplies: () -> Unit,
    onOpenPanels: () -> Unit,
    onOpenAgentHub: () -> Unit,
    onOpenPrivateShellTab: (String?) -> Unit,
    onToggleWorkspace: () -> Unit,
) {
    if (state.isConnected || state.attentionInbox.counts.total > 0 || state.fleet.inboxTotalCount > 0) {
        TopBarAttentionButton(counts = state.attentionInbox.counts, onClick = onOpenAttention)
    }
    if (state.isConnected || state.usedTokens != null || state.sessionUsage != null) {
        TopBarContextRingButton(
            usedTokens = state.usedTokens,
            maxTokens = state.maxTokens,
            rateLimitUtilization = state.sessionUsage?.rateLimitUtilization,
            isActive = showUsageSheet,
            onClick = onToggleUsage,
        )
    }
    IconButton(onClick = onToggleVoiceReplies) {
        Icon(
            imageVector = if (state.voiceRepliesEnabled) Icons.AutoMirrored.Filled.VolumeUp else Icons.AutoMirrored.Filled.VolumeOff,
            contentDescription = if (state.voiceRepliesEnabled) "Mute spoken replies" else "Enable spoken replies",
            tint = if (state.voiceRepliesEnabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
    TopBarAgentHubButton(state = state, onClick = onOpenAgentHub)
    TopBarPanelsButton(state = state, onClick = onOpenPanels)
    TopBarPtyAttentionButton(state = state, onOpenPrivateShellTab = onOpenPrivateShellTab)
    if (state.isConnected) {
        IconButton(onClick = onToggleWorkspace) {
            Icon(
                imageVector = if (showWorkspaceSheet) PanelRightCloseIcon else PanelRightOpenIcon,
                contentDescription = if (showWorkspaceSheet) "Hide workspace panel" else "Show workspace panel",
                tint = if (showWorkspaceSheet) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun TopBarAgentHubButton(
    state: RedstartUiState,
    onClick: () -> Unit,
) {
    if (!state.isConnected) return
    val activeCount = state.activeTurns.size
    IconButton(onClick = onClick) {
        BadgedBox(
            badge = {
                if (activeCount > 0) {
                    Badge(
                        containerColor = MaterialTheme.colorScheme.primary,
                        contentColor = MaterialTheme.colorScheme.onPrimary,
                    ) {
                        Text(if (activeCount > 99) "99+" else activeCount.toString())
                    }
                }
            },
        ) {
            Icon(
                imageVector = Icons.Default.Hub,
                contentDescription = "Open Session Tree & Agent Hub",
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun TopBarPanelsButton(
    state: RedstartUiState,
    onClick: () -> Unit,
) {
    if (!state.isConnected || state.sessionPanels.isEmpty()) return
    val panelCount = state.sessionPanels.size
    IconButton(onClick = onClick) {
        BadgedBox(
            badge = {
                Badge(
                    containerColor = MaterialTheme.colorScheme.primary,
                    contentColor = MaterialTheme.colorScheme.onPrimary,
                ) {
                    Text(if (panelCount > 99) "99+" else panelCount.toString())
                }
            },
        ) {
            Icon(
                imageVector = Icons.Outlined.SpaceDashboard,
                contentDescription = "Open dynamic panels ($panelCount)",
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun TopBarPtyAttentionButton(
    state: RedstartUiState,
    onOpenPrivateShellTab: (String?) -> Unit,
) {
    if (!state.isConnected || state.ptyTabsAttentionIds.isEmpty()) return
    val targetSid = state.pendingPtyAttention?.sessionId ?: state.ptyTabsAttentionIds.firstOrNull()
    IconButton(onClick = { onOpenPrivateShellTab(targetSid) }) {
        Box(contentAlignment = Alignment.Center) {
            Icon(
                imageVector = Icons.Default.Terminal,
                contentDescription = "Open Private Shell tab needing attention",
                tint = MaterialTheme.colorScheme.tertiary,
            )
            Surface(
                shape = CircleShape,
                color = MaterialTheme.colorScheme.error,
                modifier = Modifier.align(Alignment.TopEnd).size(10.dp),
            ) {}
        }
    }
}

@Composable
private fun RedstartTopBarTitle(
    state: RedstartUiState,
    onOpenWorkspace: () -> Unit,
) {
    val activeSessionTitle = state.sessions
        .firstOrNull { it.id == state.sessionId }
        ?.title
        ?.takeIf { it.isNotBlank() }
    val primaryTitle = when {
        state.sessionId != null -> activeSessionTitle
            ?: if (state.isLoadingSession || !state.isConnected) "Loading…" else "New session"
        state.isLoadingSession || (!state.isConnected && state.url.isNotBlank()) -> "Loading…"
        else -> state.hostName
    }
    val displayCwd = state.cwd
        .trim()
        .trimEnd('/', '\\')
        .let { trimmed -> trimmed.substringAfterLast('/').substringAfterLast('\\').ifBlank { trimmed } }
    val activeAgent = state.availableAgents.firstOrNull { it.id == state.activeAgentId }
    val activeAgentLabel = activeAgent?.let { formatAgentChipLabel(it.label, it.remoteHostName) }
    val subtitle = if (state.isConnected) {
        listOfNotNull(
            displayCwd.takeIf { it.isNotBlank() },
            activeAgentLabel?.takeIf { it.isNotBlank() },
            state.hostName.takeIf { it.isNotBlank() },
        ).joinToString(" · ").ifBlank { state.connectionState }
    } else {
        state.connectionState
    }

    Column(
        modifier = if (state.isConnected) {
            Modifier.nudgeAnchor(NudgeId.GIT_ACTIONS).clickable(onClick = onOpenWorkspace)
        } else {
            Modifier
        },
    ) {
        Text(text = primaryTitle, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(
            text = subtitle,
            style = MaterialTheme.typography.labelSmall.copy(
                fontFamily = if (state.isConnected && displayCwd.isNotBlank()) {
                    FontFamily.Monospace
                } else {
                    FontFamily.Default
                },
            ),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
internal fun RedstartStatusBanners(
    state: RedstartUiState,
    vm: RedstartViewModel,
    showTailscaleCard: Boolean,
    onOpenAttention: () -> Unit,
    onOpenPrivateShellTab: (String?) -> Unit = {},
) {
    val context = LocalContext.current
    val retryConnect = {
        vm.connect(
            url = state.url,
            cwd = state.cwd,
            token = state.token,
            hostName = state.hostName,
            preferredSessionId = state.sessionId,
        )
    }
    if (showTailscaleCard) {
        TailscaleReminderCard(
            hostName = state.hostName,
            onOpenTailscale = { TailscaleVpnMonitor.openTailscaleOrVpnSettings(context) },
            onRetry = retryConnect,
        )
    }
    if (!state.isHandsFreeMode) {
        ServerCompatibilityNotice(
            handshake = state.serverHandshake,
            dismissedKey = state.dismissedCompatibilityKey,
            onDismissSoftBanner = vm::dismissCompatibilityBanner,
            onRetryConnect = retryConnect,
            onOpenHostSettings = vm::openHostManager,
            suppressDialogs = state.isHandsFreeMode,
            isUpdatingServer = state.isUpdatingServer,
            serverUpdateNotice = state.serverUpdateNotice,
            onTriggerSelfUpdate = vm.serverSelfUpdate::triggerUpdate,
        )
    }
    val showReconnectBanner = !state.isConnected &&
        state.url.isNotBlank() &&
        !state.showConnectionEditor &&
        !showTailscaleCard &&
        state.serverHandshake?.isHardIncompatible() != true
    if (showReconnectBanner) {
        Surface(
            color = MaterialTheme.colorScheme.surfaceVariant,
            shape = MaterialTheme.shapes.small,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = state.connectionState,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.weight(1f),
                )
                TextButton(onClick = vm::reconnectNow) { Text("Continue here") }
            }
        }
    }
    if (!state.isHandsFreeMode && state.attentionInbox.items.isNotEmpty()) {
        AttentionStripBanner(
            inbox = state.attentionInbox,
            activeSessionId = state.sessionId,
            busyIds = state.attentionBusyIds,
            onJump = vm::jumpToAttentionItem,
            onRespondPermission = vm::respondAttentionPermission,
            onRespondElicitation = vm::respondAttentionElicitation,
            onDismissUnread = vm::markAttentionSessionRead,
            onResolveInterruptedRun = vm.attentionCoordinator::resolveInterruptedRun,
            onResolveParkedWait = vm.attentionCoordinator::resolveParkedWait,
            onOpenInbox = onOpenAttention,
        )
    }
    PtyAttentionBannerHost(
        state = state,
        vm = vm,
        onOpenPrivateShellTab = onOpenPrivateShellTab,
    )
    state.bannerMessage?.let { msg ->
        val targetSid = state.bannerSessionId?.takeIf {
            it.isNotBlank() && (
                it != state.sessionId || (
                    !state.bannerAgentId.isNullOrBlank() &&
                        !state.bannerAgentId.equals(state.activeAgentId, ignoreCase = true)
                    )
                )
        }
        ErrorBannerCard(
            message = msg,
            targetSessionId = targetSid,
            onJumpSession = { sid -> vm.selectAgentAndSession(state.bannerAgentId, sid) },
            onDismiss = vm::dismissBanner,
        )
    }
}

@Composable
private fun TailscaleReminderCard(
    hostName: String,
    onOpenTailscale: () -> Unit,
    onRetry: () -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.secondaryContainer,
        shape = MaterialTheme.shapes.medium,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.45f)),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = "Connect to Tailscale first",
                style = MaterialTheme.typography.titleSmall,
                color = MaterialTheme.colorScheme.onSecondaryContainer,
            )
            Text(
                text = "Tailscale VPN doesn't appear connected on this device. Turn on Tailscale to reach $hostName — Redstart will reconnect automatically.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSecondaryContainer.copy(alpha = 0.9f),
            )
            Row(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Button(onClick = onOpenTailscale) { Text("Open Tailscale") }
                OutlinedButton(onClick = onRetry) { Text("Retry") }
            }
        }
    }
}

@Composable
private fun PtyAttentionBannerHost(
    state: RedstartUiState,
    vm: RedstartViewModel,
    onOpenPrivateShellTab: (String?) -> Unit,
) {
    if (state.isHandsFreeMode) return
    val attn = state.pendingPtyAttention ?: return
    PtyAttentionBannerCard(
        attn = attn,
        onOpenTab = {
            vm.dismissPtyAttention()
            onOpenPrivateShellTab(attn.sessionId)
        },
        onDismiss = vm::dismissPtyAttention,
    )
}

@Composable
private fun PtyAttentionBannerCard(
    attn: PendingPtyAttentionUi,
    onOpenTab: () -> Unit,
    onDismiss: () -> Unit,
) {
    val isError = attn.status == "error"
    Surface(
        color = if (isError) {
            MaterialTheme.colorScheme.errorContainer
        } else {
            MaterialTheme.colorScheme.tertiaryContainer
        },
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(
            1.dp,
            if (isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.tertiary,
        ),
        modifier = Modifier.fillMaxWidth().clickable(onClick = onOpenTab),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = Icons.Default.Terminal,
                contentDescription = null,
                tint = if (isError) {
                    MaterialTheme.colorScheme.onErrorContainer
                } else {
                    MaterialTheme.colorScheme.onTertiaryContainer
                },
                modifier = Modifier.size(18.dp),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = formatPtyAttentionTitle(attn),
                    style = MaterialTheme.typography.labelMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = formatPtyAttentionSubtitle(attn),
                    style = MaterialTheme.typography.bodySmall,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            TextButton(onClick = onOpenTab) { Text("Open tab") }
            TextButton(onClick = onDismiss) { Text("Dismiss") }
        }
    }
}
