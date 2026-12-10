package cc.westness.redstart

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Dns
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Wifi
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.LocalRedstartTokens

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun HostManagerBottomSheet(
    activeHostId: String,
    isConnected: Boolean,
    savedHosts: List<SavedHostProfile>,
    tailnetHosts: List<TailnetDiscoveredHost>,
    tailnetLoading: Boolean,
    lanHosts: List<DiscoveredLanHost>,
    editingHostId: String?,
    onSelectHost: (SavedHostProfile) -> Unit,
    onEditHost: (String?) -> Unit,
    onSaveHost: (HostEditInput, Boolean) -> Boolean,
    onDeleteHost: (String) -> Unit,
    onSelectLanHost: (DiscoveredLanHost) -> Unit,
    onRefreshTailnet: () -> Unit,
    onScanQr: () -> Unit,
    onDismiss: () -> Unit,
    showHeader: Boolean = true,
) {
    @Suppress("DEPRECATION")
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
    ) {
        HostManagerContent(
            activeHostId = activeHostId,
            isConnected = isConnected,
            savedHosts = savedHosts,
            tailnetHosts = tailnetHosts,
            tailnetLoading = tailnetLoading,
            lanHosts = lanHosts,
            editingHostId = editingHostId,
            onSelectHost = onSelectHost,
            onEditHost = onEditHost,
            onSaveHost = onSaveHost,
            onDeleteHost = onDeleteHost,
            onSelectLanHost = onSelectLanHost,
            onRefreshTailnet = onRefreshTailnet,
            onScanQr = onScanQr,
            onDismiss = onDismiss,
            showHeader = showHeader,
        )
    }
}
@Suppress("LongParameterList", "LongMethod")
@Composable
internal fun HostManagerContent(
    activeHostId: String,
    isConnected: Boolean,
    savedHosts: List<SavedHostProfile>,
    tailnetHosts: List<TailnetDiscoveredHost>,
    tailnetLoading: Boolean,
    lanHosts: List<DiscoveredLanHost>,
    editingHostId: String?,
    onSelectHost: (SavedHostProfile) -> Unit,
    onEditHost: (String?) -> Unit,
    onSaveHost: (HostEditInput, Boolean) -> Boolean,
    onDeleteHost: (String) -> Unit,
    onSelectLanHost: (DiscoveredLanHost) -> Unit,
    onRefreshTailnet: () -> Unit,
    onScanQr: () -> Unit,
    onDismiss: () -> Unit,
    showHeader: Boolean = true,
) {
    var addingNew by remember { mutableStateOf(false) }
    var prefillTailnet by remember { mutableStateOf<TailnetDiscoveredHost?>(null) }
    var pendingDeleteHost by remember { mutableStateOf<SavedHostProfile?>(null) }

    val editingProfile = remember(editingHostId, savedHosts) {
        editingHostId?.let { id -> savedHosts.firstOrNull { it.id == id } }
    }

    if (pendingDeleteHost != null) {
        val target = pendingDeleteHost!!
        AlertDialog(
            onDismissRequest = { pendingDeleteHost = null },
            title = { Text("Remove ${target.name}?") },
            text = {
                Text(
                    "Removes this saved host, its stored token, and its offline search cache from this device. " +
                        "Sessions on the host server itself are untouched.",
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        pendingDeleteHost = null
                        onDeleteHost(target.id)
                    },
                ) {
                    Text("Remove", color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = {
                TextButton(onClick = { pendingDeleteHost = null }) { Text("Cancel") }
            },
        )
    }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 8.dp)
            .verticalScroll(rememberScrollState()),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (addingNew || editingProfile != null) {
            HostProfileEditorForm(
                existing = editingProfile,
                prefillTailnet = prefillTailnet,
                onCancel = {
                    addingNew = false
                    prefillTailnet = null
                    onEditHost(null)
                },
                onSave = { input, connectAfter ->
                    val ok = onSaveHost(input, connectAfter)
                    if (ok) {
                        addingNew = false
                        prefillTailnet = null
                    }
                    ok
                },
            )
            Spacer(Modifier.height(12.dp))
            return
        }

        if (showHeader) {
            HostManagerHeaderRow(
                isConnected = isConnected,
                tailnetLoading = tailnetLoading,
                onRefreshTailnet = onRefreshTailnet,
                onDismiss = onDismiss,
            )
        }

        if (savedHosts.isEmpty()) {
            Text(
                text = "No hosts saved yet. Scan a pairing QR code or add a Tailscale Redstart host below.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        } else {
            val tokens = LocalRedstartTokens.current
            Column {
                savedHosts.forEachIndexed { idx, host ->
                    if (idx > 0) HorizontalDivider(thickness = tokens.hairlineWidth, color = tokens.hairlineColor)
                    SavedHostCard(
                        host = host,
                        isActive = host.id == activeHostId,
                        onSelect = {
                            onDismiss()
                            if (host.id != activeHostId) onSelectHost(host)
                        },
                        onEdit = { onEditHost(host.id) },
                        onDelete = { pendingDeleteHost = host },
                    )
                }
            }
        }

        val unsavedTailnet = remember(tailnetHosts, savedHosts) {
            val savedBases = savedHosts.map { ServerUrlResolver.canonicalHostBaseUrl(it.baseUrl).lowercase() }.toSet()
            tailnetHosts.filterNot {
                ServerUrlResolver.canonicalHostBaseUrl(it.wsUrl).lowercase() in savedBases
            }
        }
        if (unsavedTailnet.isNotEmpty()) {
            TailnetDiscoveredHostsSection(
                peers = unsavedTailnet,
                onSaveHost = onSaveHost,
                onDismiss = onDismiss,
                onPrefillTailnet = { peer ->
                    prefillTailnet = peer
                    addingNew = true
                },
            )
        }

        val unsavedLanHosts = remember(lanHosts, savedHosts) {
            WorktreeTeleportLogic.filterUnsavedLanHosts(lanHosts, savedHosts)
        }
        if (unsavedLanHosts.isNotEmpty()) {
            LanDiscoveredHostsSection(
                lanHosts = unsavedLanHosts,
                onSelect = { lan ->
                    onDismiss()
                    onSelectLanHost(lan)
                },
            )
        }

        HorizontalDivider()
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            FilledTonalButton(
                onClick = {
                    onDismiss()
                    onScanQr()
                },
                modifier = Modifier.weight(1f),
            ) {
                Icon(Icons.Default.QrCodeScanner, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(Modifier.size(6.dp))
                Text("Scan QR")
            }
            OutlinedButton(
                onClick = {
                    prefillTailnet = null
                    addingNew = true
                },
                modifier = Modifier.weight(1f),
            ) {
                Icon(Icons.Default.Add, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(Modifier.size(6.dp))
                Text("Add Host")
            }
        }
        Spacer(Modifier.height(12.dp))
    }
}

@Composable
private fun SavedHostCard(
    host: SavedHostProfile,
    isActive: Boolean,
    onSelect: () -> Unit,
    onEdit: () -> Unit,
    onDelete: () -> Unit,
) {
    val containerColor = if (isActive) {
        MaterialTheme.colorScheme.primary.copy(alpha = 0.12f)
    } else {
        androidx.compose.ui.graphics.Color.Transparent
    }
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = containerColor,
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .clickable(onClick = onSelect),
    ) {
        Row(
            modifier = Modifier.padding(start = 12.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = host.name,
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = if (isActive) FontWeight.SemiBold else FontWeight.Medium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (isActive) {
                        Icon(
                            Icons.Default.Check,
                            contentDescription = "Active host",
                            tint = MaterialTheme.colorScheme.primary,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
                Text(
                    text = ServerUrlResolver.displayHostAddress(host.baseUrl),
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            IconButton(onClick = onEdit, modifier = Modifier.size(36.dp)) {
                Icon(Icons.Default.Edit, contentDescription = "Edit ${host.name}", modifier = Modifier.size(18.dp))
            }
            IconButton(onClick = onDelete, modifier = Modifier.size(36.dp)) {
                Icon(
                    Icons.Default.Delete,
                    contentDescription = "Remove ${host.name}",
                    tint = MaterialTheme.colorScheme.error,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}

@Composable
private fun DiscoveredTailnetHostCard(
    peer: TailnetDiscoveredHost,
    onAdd: () -> Unit,
) {
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = androidx.compose.ui.graphics.Color.Transparent,
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .clickable(onClick = onAdd),
    ) {
        Row(
            modifier = Modifier.padding(12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Column(modifier = Modifier.weight(1f)) {
                val suffix = buildList {
                    if (peer.os.isNotBlank()) add(peer.os)
                    if (peer.meshVerified) add("Mesh") else if (peer.tailscaleAuth) add("Zero-token")
                    if (peer.role == "sandbox") add("Sandbox")
                }.joinToString(" · ")
                Text(
                    text = if (suffix.isNotBlank()) "${peer.hostName} · $suffix" else peer.hostName,
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = FontWeight.Medium,
                )
                Text(
                    text = peer.dnsName.ifBlank { ServerUrlResolver.displayHostAddress(peer.wsUrl) },
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Text(
                text = if (peer.tailscaleAuth) "Connect" else "Add",
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.primary,
            )
        }
    }
}

@Composable
private fun LanDiscoveredHostsSection(
    lanHosts: List<DiscoveredLanHost>,
    onSelect: (DiscoveredLanHost) -> Unit,
) {
    val tokens = LocalRedstartTokens.current
    HorizontalDivider(thickness = tokens.hairlineWidth, color = tokens.hairlineColor)
    Text("Nearby on LAN", style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
    Column {
        lanHosts.forEachIndexed { idx, lan ->
            if (idx > 0) HorizontalDivider(thickness = tokens.hairlineWidth, color = tokens.hairlineColor)
            Surface(
                shape = RoundedCornerShape(10.dp),
                color = androidx.compose.ui.graphics.Color.Transparent,
                modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable { onSelect(lan) },
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Icon(Icons.Default.Wifi, contentDescription = null, modifier = Modifier.size(18.dp))
                    Column(modifier = Modifier.weight(1f)) {
                        Text(lan.name, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
                        Text(
                            ServerUrlResolver.displayHostAddress(lan.url),
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    Text("Connect", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary)
                }
            }
        }
    }
}

@Composable
private fun TailnetDiscoveredHostsSection(
    peers: List<TailnetDiscoveredHost>,
    onSaveHost: (HostEditInput, Boolean) -> Boolean,
    onDismiss: () -> Unit,
    onPrefillTailnet: (TailnetDiscoveredHost) -> Unit,
) {
    val tokens = LocalRedstartTokens.current
    HorizontalDivider(thickness = tokens.hairlineWidth, color = tokens.hairlineColor)
    Text("Discovered on Tailnet", style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
    Column {
        peers.forEachIndexed { idx, peer ->
            if (idx > 0) HorizontalDivider(thickness = tokens.hairlineWidth, color = tokens.hairlineColor)
            DiscoveredTailnetHostCard(peer = peer, onAdd = {
                if (peer.tailscaleAuth) {
                    val input = HostEditInput(
                        existingHostId = null, name = peer.hostName, url = peer.wsUrl, token = "",
                        defaultCwd = ".", additionalDirs = "", mcpServersRaw = "",
                        serverHostId = peer.hostId, tailnetDnsName = peer.dnsName.ifBlank { null },
                    )
                    if (onSaveHost(input, true)) onDismiss()
                } else {
                    onPrefillTailnet(peer)
                }
            })
        }
    }
}

@Composable
private fun HostManagerHeaderRow(
    isConnected: Boolean,
    tailnetLoading: Boolean,
    onRefreshTailnet: () -> Unit,
    onDismiss: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(Icons.Default.Dns, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
            Text("Saved Hosts", style = MaterialTheme.typography.titleLarge)
        }
        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            if (isConnected) {
                IconButton(onClick = onRefreshTailnet, enabled = !tailnetLoading) {
                    if (tailnetLoading) {
                        CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
                    } else {
                        Icon(Icons.Default.Refresh, contentDescription = "Refresh tailnet hosts")
                    }
                }
            }
            TextButton(onClick = onDismiss) { Text("Done") }
        }
    }
}
