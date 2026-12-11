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
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.PowerSettingsNew
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.SwapHoriz
import androidx.compose.material.icons.filled.SystemUpdate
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
import java.util.Locale

@OptIn(ExperimentalLayoutApi::class)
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
    onScanQr: (() -> Unit)? = null,
) {
    var showAddPeer by remember { mutableStateOf(false) }
    val extraSavedHosts = remember(savedHosts, fleet.healthHosts) {
        val healthUrls = fleet.healthHosts
            .flatMap { listOf(it.wsUrl, it.webUrl) }
            .filter { it.isNotBlank() }
            .map(FleetMergeHelpers::canonicalHostKey)
            .toSet()
        val healthIds = fleet.healthHosts.map { it.hostId }.toSet()
        savedHosts.filter { s ->
            s.id !in healthIds &&
                (s.serverHostId.isNullOrBlank() || s.serverHostId !in healthIds) &&
                FleetMergeHelpers.canonicalHostKey(s.baseUrl) !in healthUrls
        }
    }

    LazyColumn(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        item {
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
            val peerMeta = fleet.trustedPeers.firstOrNull { it.id == host.peerId || it.hostId == host.hostId }
            FleetHealthHostCard(
                host = host,
                peerMeta = peerMeta,
                waking = host.hostId in fleet.wakingHostIds,
                updating = host.hostId in fleet.updatingHostIds,
                onSwitch = if (!host.isSelf) onSwitchToHealthHost?.let { cb -> { cb(host) } } else null,
                onUpdate = { onUpdateHost(host) },
                onWake = { onWakeHost(host) },
                onDeletePeer = peerMeta?.takeIf { !it.isTailscaleMesh }?.let { p -> { onDeletePeer(p.id) } },
                onMutePeer = peerMeta?.takeIf { it.isTailscaleMesh && it.enabled }?.let { p -> { onToggleMutePeer(p, true) } },
            )
        }
        if (extraSavedHosts.isNotEmpty()) {
            item { Text("Saved Bookmarks", style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant) }
            items(extraSavedHosts, key = { "saved:${it.id}" }) { saved ->
                SavedBookmarkHostRow(
                    saved = saved,
                    isActive = saved.id == activeHostId,
                    onSwitch = { onSelectSavedHost(saved) },
                    onEdit = { onEditSavedHost(saved.id) },
                )
            }
        }
        val mutedPeers = fleet.trustedPeers.filter { !it.enabled }
        if (mutedPeers.isNotEmpty()) {
            item {
                Text(
                    text = "Muted Hosts (${mutedPeers.size})",
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            items(mutedPeers, key = { "muted:${it.id}" }) { peer ->
                FleetCardSurface {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(peer.name, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Medium)
                            Text(
                                text = peer.tailnetDnsName ?: peer.webUrl,
                                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        OutlinedButton(onClick = { onToggleMutePeer(peer, false) }) {
                            Text("Unmute")
                        }
                    }
                }
            }
        }
        item {
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (onScanQr != null) {
                    FilledTonalButton(onClick = onScanQr, modifier = Modifier.weight(1f)) {
                        Icon(Icons.Default.QrCodeScanner, contentDescription = null, modifier = Modifier.size(16.dp))
                        Text(" Scan QR")
                    }
                }
                OutlinedButton(onClick = { showAddPeer = !showAddPeer }, modifier = Modifier.weight(1f)) {
                    Icon(Icons.Default.Add, contentDescription = null, modifier = Modifier.size(16.dp))
                    Text(if (showAddPeer) " Hide form" else " Add host")
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun AddTrustedPeerCard(
    trustedPeers: List<FleetPeerUi>,
    tailnetDiscovered: List<TailnetDiscoveredHost>,
    onSavePeer: (String, String, String?, String?, String?) -> Unit,
) {
    var peerName by remember { mutableStateOf("") }
    var peerUrl by remember { mutableStateOf("") }
    var peerToken by remember { mutableStateOf("") }
    var peerMac by remember { mutableStateOf("") }
    var peerBroadcast by remember { mutableStateOf("") }
    FleetCardSurface {
        Text("Add Trusted Host", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
        val unsavedTailnet = tailnetDiscovered.filter { d ->
            trustedPeers.none { p -> p.webUrl.equals(d.webUrl, ignoreCase = true) }
        }
        if (unsavedTailnet.isNotEmpty()) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                unsavedTailnet.forEach { d ->
                    OutlinedButton(onClick = { onSavePeer(d.hostName, d.webUrl, null, null, null) }) { Text("+ ${d.hostName}") }
                }
            }
        }
        OutlinedTextField(value = peerName, onValueChange = { peerName = it }, label = { Text("Name (e.g. gpu-rig)") }, singleLine = true, modifier = Modifier.fillMaxWidth())
        OutlinedTextField(value = peerUrl, onValueChange = { peerUrl = it }, label = { Text("URL or redstart:// pairing URI") }, singleLine = true, modifier = Modifier.fillMaxWidth())
        OutlinedTextField(value = peerToken, onValueChange = { peerToken = it }, label = { Text("Bearer token (optional)") }, singleLine = true, modifier = Modifier.fillMaxWidth())
        OutlinedTextField(value = peerMac, onValueChange = { peerMac = it }, label = { Text("Wake-on-LAN MAC (optional)") }, singleLine = true, modifier = Modifier.fillMaxWidth())
        OutlinedTextField(value = peerBroadcast, onValueChange = { peerBroadcast = it }, label = { Text("WoL broadcast IP (optional)") }, singleLine = true, modifier = Modifier.fillMaxWidth())
        Button(onClick = { onSavePeer(peerName, peerUrl, peerToken, peerMac, peerBroadcast) }, enabled = peerUrl.isNotBlank()) { Text("Save trusted host") }
    }
}

@Composable
private fun SavedBookmarkHostRow(
    saved: SavedHostProfile,
    isActive: Boolean,
    onSwitch: () -> Unit,
    onEdit: () -> Unit,
) {
    FleetCardSurface {
        Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
            Column(modifier = Modifier.weight(1f)) {
                Text(saved.name, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Medium)
                Text(saved.baseUrl, style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace), color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                if (!isActive) OutlinedButton(onClick = onSwitch) { Text("Switch") }
                OutlinedButton(onClick = onEdit) { Text("Edit") }
            }
        }
    }
}

internal fun formatFleetHostMetricsLine(host: FleetHostHealthUi): String = buildList {
    host.cpuUsagePct?.let { add(String.format(Locale.US, "CPU %.0f%%", it)) }
    if (host.memUsedMb != null && host.memTotalMb != null) {
        add("RAM ${host.memUsedMb / 1024}/${host.memTotalMb / 1024}G")
    }
    if (host.gpuMemUsedMb != null && host.gpuMemTotalMb != null) {
        add("VRAM ${host.gpuMemUsedMb / 1024}/${host.gpuMemTotalMb / 1024}G")
    }
    add("${host.activeTurns} turns")
    if (!host.isSelf && host.latencyMs != null) add("${host.latencyMs}ms")
}.joinToString(" · ")

@OptIn(ExperimentalLayoutApi::class)
@Composable
@Suppress("LongParameterList")
private fun FleetHealthHostCard(
    host: FleetHostHealthUi,
    peerMeta: FleetPeerUi?,
    waking: Boolean,
    updating: Boolean,
    onSwitch: (() -> Unit)?,
    onUpdate: () -> Unit,
    onWake: () -> Unit,
    onDeletePeer: (() -> Unit)?,
    onMutePeer: (() -> Unit)?,
) {
    FleetCardSurface {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(
                    text = host.hostName,
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    FleetHostBadge(if (host.isSelf) "Active" else if (host.online) "Online" else "Offline")
                    if (peerMeta?.isTailscaleMesh == true) FleetHostBadge("Mesh")
                    if (peerMeta?.role == "sandbox") FleetHostBadge("Sandbox")
                    host.serverVersion?.let { v ->
                        Text(
                            text = "v$v",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                Text(
                    text = if (host.online) formatFleetHostMetricsLine(host) else (host.error ?: "Unreachable"),
                    style = if (host.online) {
                        MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace)
                    } else {
                        MaterialTheme.typography.bodySmall
                    },
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (!host.isSelf && onMutePeer != null) {
                OutlinedButton(onClick = onMutePeer) {
                    Text("Mute")
                }
            } else if (!host.isSelf && onDeletePeer != null) {
                IconButton(onClick = onDeletePeer) {
                    Icon(Icons.Default.Delete, contentDescription = "Remove trusted host")
                }
            }
        }
        if (host.installedAgents.isNotEmpty()) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                host.installedAgents.forEach { agent -> FleetHostBadge(agent) }
            }
        }
        FleetHealthHostActions(host = host, waking = waking, updating = updating, onSwitch = onSwitch, onUpdate = onUpdate, onWake = onWake)
    }
}

@Composable
private fun FleetHealthHostActions(
    host: FleetHostHealthUi,
    waking: Boolean,
    updating: Boolean,
    onSwitch: (() -> Unit)?,
    onUpdate: () -> Unit,
    onWake: () -> Unit,
) {
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        if (onSwitch != null && host.online) {
            OutlinedButton(onClick = onSwitch) {
                Icon(Icons.AutoMirrored.Filled.OpenInNew, contentDescription = null, modifier = Modifier.size(15.dp))
                Text(" Switch")
            }
        }
        if (host.online && host.updateAvailable) {
            Button(onClick = onUpdate, enabled = !updating) {
                Icon(Icons.Default.SystemUpdate, contentDescription = null, modifier = Modifier.size(15.dp))
                Text(if (updating) " Updating…" else " Update to v${host.latestVersion ?: "latest"}")
            }
        }
        if (!host.online && host.canWake) {
            Button(onClick = onWake, enabled = !waking) {
                Icon(Icons.Default.PowerSettingsNew, contentDescription = null, modifier = Modifier.size(15.dp))
                Text(if (waking) " Waking…" else " Wake-on-LAN")
            }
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
                    Text(
                        text = hit.sessionTitle ?: hit.sessionId,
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
