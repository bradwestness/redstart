package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.OpenInNew
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.SwapHoriz
import androidx.compose.material.icons.filled.SystemUpdate
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.FilledTonalButton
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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

private fun computeExtraSavedHosts(
    savedHosts: List<SavedHostProfile>,
    healthHosts: List<FleetHostHealthUi>,
): List<SavedHostProfile> {
    val healthUrls = healthHosts
        .flatMap { listOf(it.wsUrl, it.webUrl) }
        .filter { it.isNotBlank() }
        .map(FleetMergeHelpers::canonicalHostKey)
        .toSet()
    val healthIds = healthHosts.map { it.hostId }.toSet()
    return savedHosts.filter { s ->
        s.id !in healthIds &&
            (s.serverHostId.isNullOrBlank() || s.serverHostId !in healthIds) &&
            FleetMergeHelpers.canonicalHostKey(s.baseUrl) !in healthUrls
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun FleetHealthToolbar(
    fleet: FleetUiState,
    onSyncSettings: (() -> Unit)?,
    onCheckUpdates: () -> Unit,
    onRollingUpdateAll: () -> Unit,
) {
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (onSyncSettings != null) {
            OutlinedButton(onClick = onSyncSettings, enabled = !fleet.syncing) {
                Icon(Icons.Default.SwapHoriz, contentDescription = null, modifier = Modifier.size(16.dp))
                Text(" Sync settings")
            }
        }
        OutlinedButton(onClick = onCheckUpdates) {
            Icon(Icons.Default.SystemUpdate, contentDescription = null, modifier = Modifier.size(16.dp))
            Text(" Check updates")
        }
        if (fleet.outdatedHostCount > 0) {
            Button(onClick = onRollingUpdateAll) {
                Icon(Icons.Default.SystemUpdate, contentDescription = null, modifier = Modifier.size(16.dp))
                Text(" Update all (${fleet.outdatedHostCount})")
            }
        }
    }
}

private data class PendingForgetHost(
    val name: String,
    val peerId: String?,
    val savedHostId: String?,
)

@Composable
private fun ConfirmForgetHostDialog(
    target: PendingForgetHost,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Remove ${target.name}?") },
        text = {
            val detail = if (target.savedHostId != null) {
                "Removes this saved host, its stored token, and its offline cache from this device. " +
                    "Sessions on the host server itself are untouched."
            } else {
                "Removes this trusted host from your fleet peer list."
            }
            Text(detail)
        },
        confirmButton = {
            TextButton(onClick = onConfirm) {
                Text("Remove", color = MaterialTheme.colorScheme.error)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
}

@Composable
@Suppress("LongParameterList")
private fun FleetHealthHostRow(
    host: FleetHostHealthUi,
    fleet: FleetUiState,
    savedHosts: List<SavedHostProfile>,
    onSwitchToHealthHost: ((FleetHostHealthUi) -> Unit)?,
    onEditSavedHost: (String) -> Unit,
    onUpdateHost: (FleetHostHealthUi) -> Unit,
    onWakeHost: (FleetHostHealthUi) -> Unit,
    onRequestForget: (PendingForgetHost) -> Unit,
    onToggleMutePeer: (FleetPeerUi, Boolean) -> Unit,
) {
    val peerMeta = fleet.trustedPeers.firstOrNull { it.id == host.peerId || it.hostId == host.hostId }
    val savedMatch = FleetMergeHelpers.findSavedHost(savedHosts, host.hostId, host.wsUrl, host.webUrl)
    val removablePeerId = peerMeta?.takeIf { !it.isTailscaleMesh }?.id
    val removableSavedId = savedMatch?.id?.takeIf { peerMeta?.isTailscaleMesh != true }
    val onForget = if (removablePeerId != null || removableSavedId != null) {
        { onRequestForget(PendingForgetHost(host.hostName, removablePeerId, removableSavedId)) }
    } else {
        null
    }
    FleetHealthHostCard(
        host = host,
        peerMeta = peerMeta,
        waking = host.hostId in fleet.wakingHostIds,
        updating = host.hostId in fleet.updatingHostIds,
        onSwitch = if (!host.isSelf) onSwitchToHealthHost?.let { cb -> { cb(host) } } else null,
        onUpdate = { onUpdateHost(host) },
        onWake = { onWakeHost(host) },
        onEditHost = savedMatch?.let { saved -> { onEditSavedHost(saved.id) } },
        onDeletePeer = onForget,
        onMutePeer = peerMeta?.takeIf { it.isTailscaleMesh && it.enabled }?.let { p -> { onToggleMutePeer(p, true) } },
    )
}

@Composable
private fun FleetHealthFooterActions(
    showAddPeer: Boolean,
    onScanQr: (() -> Unit)?,
    onToggleAddPeer: () -> Unit,
) {
    Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        if (onScanQr != null) {
            FilledTonalButton(onClick = onScanQr, modifier = Modifier.weight(1f)) {
                Icon(Icons.Default.QrCodeScanner, contentDescription = null, modifier = Modifier.size(16.dp))
                Text(" Scan QR")
            }
        }
        OutlinedButton(onClick = onToggleAddPeer, modifier = Modifier.weight(1f)) {
            Icon(Icons.Default.Add, contentDescription = null, modifier = Modifier.size(16.dp))
            Text(if (showAddPeer) " Hide form" else " Add host")
        }
    }
}

@Composable
@Suppress("LongParameterList", "LongMethod")
internal fun FleetHealthTabContent(
    fleet: FleetUiState,
    tailnetDiscovered: List<TailnetDiscoveredHost>,
    onCheckUpdates: () -> Unit,
    onUpdateHost: (FleetHostHealthUi) -> Unit,
    onRollingUpdateAll: () -> Unit,
    onWakeHost: (FleetHostHealthUi) -> Unit,
    onSavePeer: (String, String, String?, String?, String?) -> Unit,
    onDeletePeer: (String) -> Unit,
    onToggleMutePeer: (FleetPeerUi, Boolean) -> Unit = { _, _ -> },
    onSyncSettings: (() -> Unit)? = null,
    savedHosts: List<SavedHostProfile> = emptyList(),
    activeHostId: String = "",
    onSelectSavedHost: (SavedHostProfile) -> Unit = {},
    onSwitchToHealthHost: ((FleetHostHealthUi) -> Unit)? = null,
    onEditSavedHost: (String) -> Unit = {},
    onDeleteSavedHost: (String) -> Unit = {},
    onScanQr: (() -> Unit)? = null,
) {
    var showAddPeer by remember { mutableStateOf(false) }
    var pendingForgetHost by remember { mutableStateOf<PendingForgetHost?>(null) }
    val extraSavedHosts = remember(savedHosts, fleet.healthHosts) {
        computeExtraSavedHosts(savedHosts, fleet.healthHosts)
    }
    val mutedPeers = remember(fleet.trustedPeers) { fleet.trustedPeers.filter { !it.enabled } }

    pendingForgetHost?.let { target ->
        ConfirmForgetHostDialog(
            target = target,
            onConfirm = {
                pendingForgetHost = null
                target.peerId?.let(onDeletePeer)
                target.savedHostId?.let(onDeleteSavedHost)
            },
            onDismiss = { pendingForgetHost = null },
        )
    }

    LazyColumn(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        item {
            FleetHealthToolbar(
                fleet = fleet,
                onSyncSettings = onSyncSettings,
                onCheckUpdates = onCheckUpdates,
                onRollingUpdateAll = onRollingUpdateAll,
            )
        }
        if (showAddPeer) {
            item {
                AddTrustedPeerCard(
                    trustedPeers = fleet.trustedPeers,
                    tailnetDiscovered = tailnetDiscovered,
                    onSavePeer = { name, url, token, mac, bcast ->
                        onSavePeer(name, url, token, mac, bcast)
                        showAddPeer = false
                    },
                )
            }
        }
        items(fleet.healthHosts, key = { "${it.peerId}:${it.hostId}" }) { host ->
            FleetHealthHostRow(
                host = host,
                fleet = fleet,
                savedHosts = savedHosts,
                onSwitchToHealthHost = onSwitchToHealthHost,
                onEditSavedHost = onEditSavedHost,
                onUpdateHost = onUpdateHost,
                onWakeHost = onWakeHost,
                onRequestForget = { pendingForgetHost = it },
                onToggleMutePeer = onToggleMutePeer,
            )
        }
        if (extraSavedHosts.isNotEmpty()) {
            item {
                Text(
                    text = "Saved Bookmarks",
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            items(extraSavedHosts, key = { "saved:${it.id}" }) { saved ->
                SavedBookmarkHostRow(
                    saved = saved,
                    isActive = saved.id == activeHostId,
                    onSwitch = { onSelectSavedHost(saved) },
                    onEdit = { onEditSavedHost(saved.id) },
                    onDelete = {
                        pendingForgetHost = PendingForgetHost(
                            name = saved.name,
                            peerId = null,
                            savedHostId = saved.id,
                        )
                    },
                )
            }
        }
        if (mutedPeers.isNotEmpty()) {
            item {
                Text(
                    text = "Muted Hosts (${mutedPeers.size})",
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            items(mutedPeers, key = { "muted:${it.id}" }) { peer ->
                MutedPeerRow(peer = peer, onUnmute = { onToggleMutePeer(peer, false) })
            }
        }
        item {
            FleetHealthFooterActions(
                showAddPeer = showAddPeer,
                onScanQr = onScanQr,
                onToggleAddPeer = { showAddPeer = !showAddPeer },
            )
        }
    }
}

@Composable
internal fun FleetSchedulesTabContent(
    fleet: FleetUiState,
    onRunSchedule: (FleetScheduleItemUi) -> Unit,
    onToggleSchedule: (FleetScheduleItemUi, Boolean) -> Unit,
) {
    if (fleet.schedules.isEmpty()) {
        Text("No scheduled tasks across your hosts.", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(vertical = 24.dp))
        return
    }
    LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        items(fleet.schedules, key = { it.compositeKey }) { entry ->
            FleetCardSurface {
                Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        FleetHostBadge(entry.hostAgentBadge)
                        FleetHostBadge(entry.task.cronExpr)
                    }
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Switch(checked = entry.task.enabled, onCheckedChange = { onToggleSchedule(entry, it) })
                        IconButton(onClick = { onRunSchedule(entry) }) { Icon(Icons.Default.PlayArrow, contentDescription = "Run now") }
                    }
                }
                Text(entry.task.name, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                Text(entry.task.prompt, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
internal fun FleetSearchTabContent(
    fleet: FleetUiState,
    onQueryChange: (String) -> Unit,
    onJump: (FleetSearchHitUi) -> Unit,
) {
    Column(modifier = Modifier.fillMaxWidth()) {
        OutlinedTextField(
            value = fleet.searchQuery,
            onValueChange = onQueryChange,
            placeholder = { Text("Search sessions across all hosts…") },
            leadingIcon = { Icon(Icons.Default.Search, contentDescription = null) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        Spacer(Modifier.height(10.dp))
        if (fleet.searchQuery.trim().length < 2) {
            Text(
                text = "Type at least 2 characters for federated FTS5 transcript search.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            return
        }
        if (fleet.searchHits.isEmpty() && !fleet.isSearchingFor(fleet.searchQuery)) {
            Text(
                text = "No matches across ${fleet.searchHostCount} host(s).",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            return
        }
        LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            items(fleet.searchHits, key = { it.compositeKey }) { hit ->
                FleetCardSurface {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        FleetHostBadge(if (hit.fromLocalIndex) "${hit.hostName} · Cached" else hit.hostName)
                        OutlinedButton(onClick = { onJump(hit) }) {
                            Icon(Icons.AutoMirrored.Filled.OpenInNew, contentDescription = null, modifier = Modifier.size(15.dp))
                            Text(if (hit.isSelf) " Open" else " Switch")
                        }
                    }
                    val displayTitle = remember(hit.sessionTitle, hit.cwd, hit.sessionId) {
                        UnifiedMenuLogic.formatDisplayTitle(hit.sessionTitle, hit.cwd, hit.sessionId)
                    }
                    Text(
                        text = displayTitle,
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = hit.snippet,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 3,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@Composable
internal fun FleetHostBadge(label: String) {
    Surface(
        shape = RoundedCornerShape(999.dp),
        color = MaterialTheme.colorScheme.surfaceVariant,
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
internal fun FleetCardSurface(content: @Composable () -> Unit) {
    Surface(
        shape = RoundedCornerShape(12.dp),
        tonalElevation = 1.dp,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            content()
        }
    }
}
