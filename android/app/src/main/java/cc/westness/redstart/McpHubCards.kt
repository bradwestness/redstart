package cc.westness.redstart

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.graphics.Color
import cc.westness.redstart.ui.theme.LocalRedstartTokens

@Composable
internal fun McpConnectedTab(
    snapshot: McpHubSnapshotUi,
    busy: Boolean,
    onConnect: (String, String) -> Unit,
    onDelete: (String) -> Unit,
    onToggleShare: (String, Boolean) -> Unit,
    onToggleAttach: (String, Boolean) -> Unit,
    onToggleRemoteEnabled: (String, Boolean) -> Unit,
    onSelectRemoteProvider: (String, String) -> Unit,
) {
    val tokens = LocalRedstartTokens.current
    LazyColumn {
        items(snapshot.overlaps) { warn ->
            Surface(
                color = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.45f),
                shape = RoundedCornerShape(10.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Row(
                    modifier = Modifier.padding(10.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Icons.Default.Warning, contentDescription = null, modifier = Modifier.size(18.dp))
                    Text("${warn.serverName}: ${warn.hint}", style = MaterialTheme.typography.bodySmall)
                }
            }
        }
        if (snapshot.servers.isEmpty() && snapshot.remoteServers.isEmpty()) {
            item {
                Text(
                    "No external MCP servers configured yet. Pick a preset from Catalog or add a custom URL.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        itemsIndexed(snapshot.servers, key = { _, it -> "local:${it.id}" }) { idx, srv ->
            if (idx > 0) HorizontalDivider(thickness = tokens.hairlineWidth, color = tokens.hairlineColor)
            McpServerCard(
                srv = srv,
                busy = busy,
                onConnect = onConnect,
                onDelete = onDelete,
                onToggleShare = onToggleShare,
                onToggleAttach = onToggleAttach,
            )
        }
        itemsIndexed(snapshot.remoteServers, key = { _, it -> "remote:${it.id}" }) { idx, remote ->
            if (idx > 0 || snapshot.servers.isNotEmpty()) {
                HorizontalDivider(thickness = tokens.hairlineWidth, color = tokens.hairlineColor)
            }
            McpRemoteServerCard(
                srv = remote,
                busy = busy,
                onToggleEnabled = onToggleRemoteEnabled,
                onSelectProvider = onSelectRemoteProvider,
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun McpServerCard(
    srv: McpHubServerUi,
    busy: Boolean,
    onConnect: (String, String) -> Unit,
    onDelete: (String) -> Unit,
    onToggleShare: (String, Boolean) -> Unit,
    onToggleAttach: (String, Boolean) -> Unit,
) {
    val chipColors = FilterChipDefaults.filterChipColors(
        containerColor = LocalRedstartTokens.current.tonalFill,
        labelColor = MaterialTheme.colorScheme.onSurfaceVariant,
        selectedContainerColor = MaterialTheme.colorScheme.primary.copy(alpha = 0.16f),
        selectedLabelColor = MaterialTheme.colorScheme.primary,
    )
    Surface(color = Color.Transparent, modifier = Modifier.fillMaxWidth()) {
        Column(modifier = Modifier.padding(horizontal = 4.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(srv.name, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                    Text(
                        text = srv.endpointUrl ?: srv.stdioCommand.orEmpty(),
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                IconButton(enabled = !busy, onClick = { onDelete(srv.id) }) {
                    Icon(Icons.Default.Delete, contentDescription = "Remove ${srv.name}")
                }
            }
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (srv.transport == "http") {
                    FilterChip(
                        selected = srv.shareWithFleet,
                        enabled = !busy,
                        onClick = { onToggleShare(srv.id, !srv.shareWithFleet) },
                        label = { Text(if (srv.shareWithFleet) "Tailnet shared" else "This host only") },
                        border = null,
                        colors = chipColors,
                    )
                }
                FilterChip(
                    selected = srv.attachDefault,
                    enabled = !busy,
                    onClick = { onToggleAttach(srv.id, !srv.attachDefault) },
                    label = { Text(if (srv.attachDefault) "Auto-attach" else "Scoped only") },
                    border = null,
                    colors = chipColors,
                )
            }
            if (srv.overridesRemoteHosts.isNotEmpty()) {
                Text(
                    text = "Overrides ${srv.overridesRemoteHosts.joinToString(", ")}",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Row(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val approvalNote = if (srv.requireApproval.isNotEmpty()) " · Approval (${srv.requireApproval.size})" else ""
                val statusColor = when (srv.status) {
                    "connected", "ready" -> LocalRedstartTokens.current.okText
                    "auth_expired" -> MaterialTheme.colorScheme.error
                    else -> LocalRedstartTokens.current.warnText
                }
                Text(
                    text = "${mcpStatusLabel(srv.status)}$approvalNote",
                    style = MaterialTheme.typography.labelSmall,
                    color = statusColor,
                )
                Spacer(Modifier.weight(1f))
                if (srv.authMode == "oauth2") {
                    if (srv.needsReconnect) {
                        Button(enabled = !busy, onClick = { onConnect(srv.id, srv.name) }) { Text("Reconnect") }
                    } else {
                        OutlinedButton(enabled = !busy, onClick = { onConnect(srv.id, srv.name) }) { Text("Re-auth") }
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun McpRemoteServerCard(
    srv: McpHubRemoteServerUi,
    busy: Boolean,
    onToggleEnabled: (String, Boolean) -> Unit,
    onSelectProvider: (String, String) -> Unit,
) {
    var providerMenuOpen by remember { mutableStateOf(false) }
    val chipColors = FilterChipDefaults.filterChipColors(
        containerColor = LocalRedstartTokens.current.tonalFill,
        labelColor = MaterialTheme.colorScheme.onSurfaceVariant,
        selectedContainerColor = MaterialTheme.colorScheme.primary.copy(alpha = 0.16f),
        selectedLabelColor = MaterialTheme.colorScheme.primary,
    )
    Surface(
        color = Color.Transparent,
        modifier = Modifier
            .fillMaxWidth()
            .alpha(if (srv.enabled) 1f else 0.65f),
    ) {
        Column(modifier = Modifier.padding(horizontal = 4.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                FlowRow(
                    modifier = Modifier.weight(1f),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(srv.name, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                    RemoteProviderBadge(
                        srv = srv,
                        enabled = !busy,
                        menuOpen = providerMenuOpen,
                        onOpenMenu = { providerMenuOpen = true },
                        onDismissMenu = { providerMenuOpen = false },
                        onSelectProvider = { hostId ->
                            providerMenuOpen = false
                            onSelectProvider(srv.id, hostId)
                        },
                    )
                }
                FilterChip(
                    selected = srv.enabled,
                    enabled = !busy,
                    onClick = { onToggleEnabled(srv.id, !srv.enabled) },
                    label = { Text(if (srv.enabled) "Use here" else "Muted") },
                    border = null,
                    colors = chipColors,
                )
            }
            val metaParts = buildList {
                add(mcpStatusLabel(srv.status))
                add(if (srv.attachDefault) "Auto-attached" else "Scoped only")
                if (srv.requireApprovalCount > 0) add("Approval (${srv.requireApprovalCount})")
                add(
                    if (srv.needsReconnect) "Reconnect required on ${srv.activeHostName}"
                    else "Tokens stay on ${srv.activeHostName}",
                )
            }
            Text(
                text = metaParts.joinToString(" · "),
                style = MaterialTheme.typography.labelSmall,
                color = if (srv.needsReconnect) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun RemoteProviderBadge(
    srv: McpHubRemoteServerUi,
    enabled: Boolean,
    menuOpen: Boolean,
    onOpenMenu: () -> Unit,
    onDismissMenu: () -> Unit,
    onSelectProvider: (String) -> Unit,
) {
    if (srv.providers.size <= 1) {
        Surface(
            color = MaterialTheme.colorScheme.secondaryContainer,
            shape = RoundedCornerShape(8.dp),
        ) {
            Text(
                text = "via ${srv.activeHostName}",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSecondaryContainer,
                modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
            )
        }
        return
    }
    Box {
        FilterChip(
            selected = true,
            enabled = enabled,
            onClick = onOpenMenu,
            label = { Text("via ${srv.activeHostName}") },
            trailingIcon = { Icon(Icons.Default.ArrowDropDown, contentDescription = "Switch provider host") },
            border = null,
            colors = FilterChipDefaults.filterChipColors(
                selectedContainerColor = MaterialTheme.colorScheme.primary.copy(alpha = 0.16f),
                selectedLabelColor = MaterialTheme.colorScheme.primary,
                selectedTrailingIconColor = MaterialTheme.colorScheme.primary,
            ),
        )
        DropdownMenu(expanded = menuOpen, onDismissRequest = onDismissMenu) {
            srv.providers.forEach { p ->
                DropdownMenuItem(
                    text = { Text("${p.hostName} (${mcpStatusLabel(p.status)})") },
                    onClick = { onSelectProvider(p.hostId) },
                )
            }
        }
    }
}

@Composable
internal fun McpCatalogTab(
    catalog: List<McpCatalogEntryUi>,
    installedIds: Set<String>,
    remoteById: Map<String, McpHubRemoteServerUi>,
    busy: Boolean,
    query: String,
    onQueryChange: (String) -> Unit,
    onAdd: (McpCatalogEntryUi) -> Unit,
) {
    val q = query.trim().lowercase()
    val filtered = remember(catalog, q) {
        if (q.isEmpty()) catalog else catalog.filter {
            it.name.lowercase().contains(q) ||
                it.category.lowercase().contains(q) ||
                it.description.lowercase().contains(q)
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        OutlinedTextField(
            value = query,
            onValueChange = onQueryChange,
            label = { Text("Search Linear, GitHub, Notion, Sentry…") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        val tokens = LocalRedstartTokens.current
        LazyColumn {
            itemsIndexed(filtered, key = { _, it -> it.id }) { idx, item ->
                if (idx > 0) HorizontalDivider(thickness = tokens.hairlineWidth, color = tokens.hairlineColor)
                McpCatalogRow(
                    item = item,
                    added = item.id in installedIds,
                    remote = remoteById[item.id],
                    busy = busy,
                    onAdd = { onAdd(item) },
                )
            }
        }
    }
}

@Composable
private fun McpCatalogRow(
    item: McpCatalogEntryUi,
    added: Boolean,
    remote: McpHubRemoteServerUi?,
    busy: Boolean,
    onAdd: () -> Unit,
) {
    Surface(color = Color.Transparent, modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier.padding(horizontal = 4.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text("${item.name} · ${item.category}", style = MaterialTheme.typography.titleSmall)
                Text(
                    item.description,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                if (!added && remote != null) {
                    Text(
                        text = "Shared via ${remote.activeHostName}",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
            }
            when {
                added -> OutlinedButton(onClick = {}, enabled = false) { Text("Added") }
                remote != null -> OutlinedButton(onClick = onAdd, enabled = !busy) { Text("Add local") }
                else -> Button(onClick = onAdd, enabled = !busy) { Text(if (item.authMode == "oauth2") "Connect" else "Add") }
            }
        }
    }
}

private fun mcpStatusLabel(status: String): String = when (status) {
    "connected" -> "Connected"
    "auth_expired" -> "Reconnect required"
    "ready" -> "Ready"
    else -> "Needs auth"
}
