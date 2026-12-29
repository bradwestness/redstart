package cc.westness.redstart

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.OpenInNew
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.PowerSettingsNew
import androidx.compose.material.icons.filled.SystemUpdate
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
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
internal fun AddTrustedPeerCard(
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
        Text("Add Host", style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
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
        Button(onClick = { onSavePeer(peerName, peerUrl, peerToken, peerMac, peerBroadcast) }, enabled = peerUrl.isNotBlank()) { Text("Save host") }
    }
}

@Composable
internal fun SavedBookmarkHostRow(
    saved: SavedHostProfile,
    isActive: Boolean,
    onSwitch: () -> Unit,
    onEdit: () -> Unit,
    onDelete: (() -> Unit)? = null,
) {
    FleetCardSurface {
        Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
            Column(modifier = Modifier.weight(1f)) {
                Text(saved.name, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Medium)
                Text(saved.baseUrl, style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace), color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
                if (!isActive) OutlinedButton(onClick = onSwitch) { Text("Switch") }
                OutlinedButton(onClick = onEdit) { Text("Edit") }
                if (onDelete != null) {
                    IconButton(onClick = onDelete) {
                        Icon(
                            Icons.Default.Delete,
                            contentDescription = "Remove ${saved.name}",
                            tint = MaterialTheme.colorScheme.error,
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun MutedPeerRow(peer: FleetPeerUi, onUnmute: () -> Unit) {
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
            OutlinedButton(onClick = onUnmute) { Text("Unmute") }
        }
    }
}

private fun formatFleetGib(mb: Long): String {
    val gib = mb.toDouble() / 1024.0
    return if (gib < 10.0 && mb % 1024L != 0L) {
        String.format(Locale.US, "%.1f", gib)
    } else {
        String.format(Locale.US, "%.0f", gib)
    }
}

internal fun formatFleetHostMetricsLine(host: FleetHostHealthUi): String = buildList {
    host.cpuUsagePct?.let { add(String.format(Locale.US, "CPU %.0f%%", it)) }
    if (host.memUsedMb != null && host.memTotalMb != null) {
        add("RAM ${host.memUsedMb / 1024}/${host.memTotalMb / 1024}G")
    }
    if (host.gpuMemUsedMb != null && host.gpuMemTotalMb != null && host.gpuMemTotalMb > 0L) {
        add("VRAM ${formatFleetGib(host.gpuMemUsedMb)}/${formatFleetGib(host.gpuMemTotalMb)}G")
    }
    val turnLabel = if (host.activeTurns == 1) "turn" else "turns"
    add("${host.activeTurns} $turnLabel")
    if (!host.isSelf && host.latencyMs != null) add("${host.latencyMs}ms")
}.joinToString(" · ")

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun FleetHostBadgeRow(host: FleetHostHealthUi, peerMeta: FleetPeerUi?) {
    val statusLabel = when {
        host.isSelf -> "Active"
        host.online -> "Online"
        else -> "Offline"
    }
    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        FleetHostBadge(statusLabel)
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
}

@Composable
private fun FleetHostTrailingAction(
    hostName: String,
    isSelf: Boolean,
    onEditHost: (() -> Unit)?,
    onMutePeer: (() -> Unit)?,
    onDeletePeer: (() -> Unit)?,
) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(2.dp)) {
        if (onEditHost != null) {
            IconButton(onClick = onEditHost) {
                Icon(Icons.Default.Edit, contentDescription = "Edit $hostName")
            }
        }
        if (!isSelf && onMutePeer != null) {
            OutlinedButton(onClick = onMutePeer) { Text("Mute") }
        } else if (!isSelf && onDeletePeer != null) {
            IconButton(onClick = onDeletePeer) {
                Icon(
                    Icons.Default.Delete,
                    contentDescription = "Remove $hostName",
                    tint = MaterialTheme.colorScheme.error,
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
@Suppress("LongParameterList")
internal fun FleetHealthHostCard(
    host: FleetHostHealthUi,
    peerMeta: FleetPeerUi?,
    waking: Boolean,
    updating: Boolean,
    onSwitch: (() -> Unit)?,
    onUpdate: () -> Unit,
    onWake: () -> Unit,
    onEditHost: (() -> Unit)? = null,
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
                FleetHostBadgeRow(host = host, peerMeta = peerMeta)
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
            FleetHostTrailingAction(
                hostName = host.hostName,
                isSelf = host.isSelf,
                onEditHost = onEditHost,
                onMutePeer = onMutePeer,
                onDeletePeer = onDeletePeer,
            )
        }
        val localAgents = host.installedAgents.filterNot { it.startsWith("remote_") }
        if (localAgents.isNotEmpty()) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                localAgents.forEach { agent -> FleetHostBadge(agent) }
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
            OutlinedButton(onClick = onWake, enabled = !waking) {
                Icon(Icons.Default.PowerSettingsNew, contentDescription = null, modifier = Modifier.size(15.dp))
                Text(if (waking) " Waking…" else " Wake-on-LAN")
            }
        }
    }
}
