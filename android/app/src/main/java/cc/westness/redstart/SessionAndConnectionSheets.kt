package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.CallSplit
import androidx.compose.material.icons.filled.Archive
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Devices
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.SmartToy
import androidx.compose.material.icons.filled.Unarchive
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import uniffi.redstart_core.SessionInfo

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ConnectionSettingsBottomSheet(
    url: String,
    cwd: String,
    additionalDirs: String,
    mcpServers: String,
    discoveredHosts: List<DiscoveredLanHost>,
    onUrlChange: (String) -> Unit,
    onCwdChange: (String) -> Unit,
    onAdditionalDirsChange: (String) -> Unit,
    onMcpServersChange: (String) -> Unit,
    onConnect: () -> Unit,
    onScanQr: () -> Unit,
    onSelectDiscoveredHost: (DiscoveredLanHost) -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        ConnectionSettingsContent(
            url = url,
            cwd = cwd,
            additionalDirs = additionalDirs,
            mcpServers = mcpServers,
            discoveredHosts = discoveredHosts,
            onUrlChange = onUrlChange,
            onCwdChange = onCwdChange,
            onAdditionalDirsChange = onAdditionalDirsChange,
            onMcpServersChange = onMcpServersChange,
            onConnect = onConnect,
            onScanQr = onScanQr,
            onSelectDiscoveredHost = onSelectDiscoveredHost,
        )
    }
}

@Composable
internal fun ConnectionSettingsContent(
    url: String,
    cwd: String,
    additionalDirs: String,
    mcpServers: String = "",
    discoveredHosts: List<DiscoveredLanHost>,
    onUrlChange: (String) -> Unit,
    onCwdChange: (String) -> Unit,
    onAdditionalDirsChange: (String) -> Unit,
    onMcpServersChange: (String) -> Unit = {},
    onConnect: () -> Unit,
    onScanQr: () -> Unit,
    onSelectDiscoveredHost: (DiscoveredLanHost) -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .navigationBarsPadding()
            .imePadding()
            .padding(bottom = 20.dp),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp, vertical = 4.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(text = "Connection Settings", style = MaterialTheme.typography.titleMedium)
            TextButton(onClick = onScanQr) { Text("Scan QR") }
        }
        HorizontalDivider()

        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (discoveredHosts.isNotEmpty()) {
                Text(
                    text = "Nearby on LAN",
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.primary,
                )
                discoveredHosts.forEach { host ->
                    Surface(
                        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.7f),
                        shape = MaterialTheme.shapes.small,
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { onSelectDiscoveredHost(host) },
                    ) {
                        Column(modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp)) {
                            Text(text = host.name, style = MaterialTheme.typography.titleSmall)
                            Text(
                                text = host.url,
                                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
                HorizontalDivider(modifier = Modifier.padding(vertical = 2.dp))
            }

            OutlinedTextField(
                value = url,
                onValueChange = onUrlChange,
                label = { Text("Tailscale ACP URL") },
                placeholder = { Text("wss://my-host.tail12345.ts.net:8444/acp") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = cwd,
                onValueChange = onCwdChange,
                label = { Text("Workspace Directory") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = additionalDirs,
                onValueChange = onAdditionalDirsChange,
                label = { Text("Additional Directories (optional, comma-separated)") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = mcpServers,
                onValueChange = onMcpServersChange,
                label = { Text("MCP Servers (optional, name=https://…)") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(top = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Button(onClick = onConnect, modifier = Modifier.weight(1f)) { Text("Connect") }
                Button(
                    onClick = onScanQr,
                    colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.secondary),
                ) {
                    Text("Scan QR")
                }
            }
        }
    }
}

@Suppress("LongParameterList")
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SessionActionsBottomSheet(
    session: SessionInfo,
    isPinned: Boolean,
    isArchived: Boolean,
    canFork: Boolean,
    canClose: Boolean,
    onTogglePin: () -> Unit,
    onToggleArchive: () -> Unit,
    onFork: () -> Unit,
    onClose: () -> Unit,
    onDismiss: () -> Unit,
    onTeleport: (() -> Unit)? = null,
    onHandoff: (() -> Unit)? = null,
    hostLabel: String? = null,
    onOpenOnHost: (() -> Unit)? = null,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        SessionActionsContent(
            session = session,
            isPinned = isPinned,
            isArchived = isArchived,
            canFork = canFork,
            canClose = canClose,
            onTogglePin = { onTogglePin(); onDismiss() },
            onToggleArchive = { onToggleArchive(); onDismiss() },
            onFork = { onFork(); onDismiss() },
            onClose = { onClose(); onDismiss() },
            onTeleport = onTeleport?.let { fn -> { fn(); onDismiss() } },
            onHandoff = onHandoff?.let { fn -> { fn(); onDismiss() } },
            hostLabel = hostLabel,
            onOpenOnHost = onOpenOnHost?.let { fn -> { fn(); onDismiss() } },
        )
    }
}

@Composable
private fun SessionActionsHeader(session: SessionInfo, cleanHost: String?) {
    val subtitle = listOfNotNull(cleanHost, session.cwd?.takeIf { it.isNotBlank() }).joinToString(" · ")
    Column(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(
            text = session.title?.takeIf { it.isNotBlank() } ?: session.id.take(12),
            style = MaterialTheme.typography.titleMedium,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
        if (subtitle.isNotEmpty()) {
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Suppress("LongParameterList")
@Composable
internal fun SessionActionsContent(
    session: SessionInfo,
    isPinned: Boolean,
    isArchived: Boolean,
    canFork: Boolean,
    canClose: Boolean,
    onTogglePin: () -> Unit,
    onToggleArchive: () -> Unit,
    onFork: () -> Unit,
    onClose: () -> Unit,
    onTeleport: (() -> Unit)? = null,
    onHandoff: (() -> Unit)? = null,
    hostLabel: String? = null,
    onOpenOnHost: (() -> Unit)? = null,
) {
    val cleanHost = hostLabel?.trim()?.takeIf { it.isNotEmpty() }
    Column(modifier = Modifier.fillMaxWidth().padding(bottom = 24.dp)) {
        SessionActionsHeader(session, cleanHost)
        HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))

        if (onOpenOnHost != null && cleanHost != null) {
            SessionActionRow(
                icon = Icons.Default.Devices,
                iconTint = MaterialTheme.colorScheme.primary,
                title = "Open on $cleanHost",
                subtitle = "Switch host and open this session",
                onClick = onOpenOnHost,
            )
        }
        SessionActionRow(
            icon = Icons.Default.PushPin,
            iconTint = if (isPinned) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
            title = if (isPinned) "Unpin session" else "Pin to top",
            subtitle = if (isPinned) "Remove from pinned threads" else "Keep this session at the top of your list",
            onClick = onTogglePin,
        )
        SessionActionRow(
            icon = if (isArchived) Icons.Default.Unarchive else Icons.Default.Archive,
            title = if (isArchived) "Unarchive session" else "Archive session",
            subtitle = if (isArchived) "Restore to your main session list" else "Hide in this app without closing on host",
            onClick = onToggleArchive,
        )
        if (canFork) {
            SessionActionRow(
                icon = Icons.AutoMirrored.Filled.CallSplit,
                title = "Fork session",
                subtitle = "Branch conversation into a new session",
                onClick = onFork,
            )
        }
        if (onHandoff != null) {
            SessionActionRow(
                icon = Icons.Default.SmartToy,
                iconTint = MaterialTheme.colorScheme.primary,
                title = "Switch agent",
                subtitle = "Continue this session with another agent in this workspace",
                onClick = onHandoff,
            )
        }
        if (onTeleport != null) {
            SessionActionRow(
                icon = Icons.Default.Devices,
                iconTint = MaterialTheme.colorScheme.primary,
                title = "Move to host",
                subtitle = "Copy worktree & uncommitted WIP to another host",
                onClick = onTeleport,
            )
        }
        if (canClose) {
            HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))
            SessionActionRow(
                icon = Icons.Default.Close,
                iconTint = MaterialTheme.colorScheme.error,
                titleColor = MaterialTheme.colorScheme.error,
                title = "Close session on host",
                subtitle = "End session via ACP session/close",
                onClick = onClose,
            )
        }
    }
}

@Composable
private fun SessionActionRow(
    icon: ImageVector,
    title: String,
    subtitle: String,
    iconTint: Color = MaterialTheme.colorScheme.onSurface,
    titleColor: Color = Color.Unspecified,
    onClick: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .padding(horizontal = 20.dp, vertical = 14.dp),
        horizontalArrangement = Arrangement.spacedBy(16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(imageVector = icon, contentDescription = null, tint = iconTint)
        Column(modifier = Modifier.weight(1f)) {
            Text(text = title, style = MaterialTheme.typography.bodyLarge, color = titleColor)
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Suppress("LongParameterList")
internal fun dispatchRemoteSessionMeta(
    remote: UnifiedSessionUi,
    state: RedstartUiState,
    vm: RedstartViewModel,
    modals: RedstartModalState,
    scope: CoroutineScope,
    pinned: Boolean? = null,
    archived: Boolean? = null,
) {
    val hostId = remote.hostId.trim()
    val hostName = remote.hostName.ifBlank { hostId }
    modals.remoteMetaCoordinator.dispatch(
        scope = scope,
        request = RemoteSessionMetaDispatch(
            wsUrl = state.url,
            token = state.token,
            hostId = hostId,
            sessionId = remote.sessionId,
            pinned = pinned,
            archived = archived,
        ),
        readCurrent = { modals.findRemoteSessionMeta(hostId, remote.sessionId) },
        onPatchSnapshot = { h, sid, nextPin, nextArch ->
            modals.patchUnifiedSessionMeta(h, sid, nextPin, nextArch)
        },
        onRefresh = { modals.unifiedRefreshTick += 1 },
        onFailure = { err ->
            vm.showBannerNotice("Could not update session on $hostName: ${err.message ?: "peer unavailable"}")
        },
        onInvalidatePendingRefresh = { modals.invalidatePendingUnifiedRefresh() },
    )
}

private fun buildRemoteOpenAction(
    remote: UnifiedSessionUi?,
    vm: RedstartViewModel,
    onCloseDrawer: () -> Unit,
): (() -> Unit)? {
    if (remote == null || remote.isSelf) return null
    return {
        onCloseDrawer()
        val ok = vm.fleet.jumpToHostSession(
            hostId = remote.hostId,
            hostWsUrl = remote.hostWsUrl,
            hostWebUrl = remote.hostWebUrl,
            isSelf = false,
            sessionId = remote.sessionId,
            agentId = remote.agentId,
            fallbackCwd = remote.cwd,
        )
        if (!ok) vm.openHostManager()
    }
}

@Suppress("LongParameterList")
@Composable
internal fun RenderSessionActionsSheetHost(
    target: SessionInfo,
    state: RedstartUiState,
    vm: RedstartViewModel,
    item: UnifiedSessionUi?,
    onCloseDrawer: () -> Unit,
    onDismiss: () -> Unit,
    onSessionMetaMutated: () -> Unit,
    onDispatchRemoteMeta: (remote: UnifiedSessionUi, pinned: Boolean?, archived: Boolean?) -> Unit,
    onRequestTeleport: ((TeleportRequestTarget) -> Unit)?,
    onRequestHandoff: ((HandoffRequestTarget) -> Unit)?,
) {
    val remote = item?.takeIf { !it.isSelf }
    val isOther = remote != null || (item != null && item.agentId.isNotBlank() && item.agentId != state.activeAgentId)
    val otherItem = item?.takeIf { isOther }
    val isPinned = otherItem?.pinned ?: (target.id in state.pinnedSessionIds)
    val isArchived = otherItem?.archived ?: (target.id in state.archivedSessionIds)
    SessionActionsBottomSheet(
        session = target,
        isPinned = isPinned,
        isArchived = isArchived,
        canFork = !isOther && state.agentCapabilities?.forkSession == true,
        canClose = !isOther && state.agentCapabilities?.closeSession == true,
        onTogglePin = {
            if (remote != null) {
                onDispatchRemoteMeta(remote, !isPinned, null)
            } else {
                vm.setSessionPinned(target, !isPinned, onSessionMetaMutated)
            }
        },
        onToggleArchive = {
            if (remote != null) {
                onDispatchRemoteMeta(remote, null, !isArchived)
            } else if (isArchived) {
                vm.unarchiveSession(target, onSessionMetaMutated)
            } else {
                vm.archiveSession(target, onSessionMetaMutated)
            }
        },
        onFork = { vm.forkSession(target); onCloseDrawer() },
        onClose = { vm.closeSession(target) },
        onTeleport = buildSessionTeleportAction(target, state, item, onCloseDrawer, onRequestTeleport),
        onHandoff = buildSessionHandoffAction(target, state, item, onCloseDrawer, onRequestHandoff),
        hostLabel = remote?.let { it.hostName.ifBlank { it.hostId } },
        onOpenOnHost = buildRemoteOpenAction(remote, vm, onCloseDrawer),
        onDismiss = onDismiss,
    )
}
