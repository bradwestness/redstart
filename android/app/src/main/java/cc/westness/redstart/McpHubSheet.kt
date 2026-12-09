package cc.westness.redstart

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Extension
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.PrimaryTabRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun McpHubBottomSheet(
    wsUrl: String,
    token: String?,
    onDismiss: () -> Unit,
    onNotice: (String) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val nudgeAnchors = LocalNudgeAnchors.current
    val overlayToken = remember { Any() }
    DisposableEffect(nudgeAnchors, overlayToken) {
        nudgeAnchors?.registerOverlay(overlayToken)
        onDispose { nudgeAnchors?.unregisterOverlay(overlayToken) }
    }
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var selectedTab by remember { mutableIntStateOf(0) }
    var loading by remember { mutableStateOf(false) }
    var feedback by remember { mutableStateOf<String?>(null) }
    var snapshot by remember { mutableStateOf(McpHubSnapshotUi()) }
    var catalog by remember { mutableStateOf<List<McpCatalogEntryUi>>(emptyList()) }
    var catalogQuery by remember { mutableStateOf("") }

    fun reload() {
        if (wsUrl.isBlank()) return
        scope.launch {
            loading = true
            val snap = McpHubApiClient.fetchSnapshot(wsUrl, token)
            val cat = McpHubApiClient.fetchCatalog(wsUrl, token)
            loading = false
            if (snap != null) snapshot = snap
            if (cat.isNotEmpty()) catalog = cat
        }
    }

    fun launchOAuth(serverId: String, serverName: String) {
        scope.launch {
            loading = true
            feedback = "Starting OAuth 2.1 for $serverName…"
            McpHubApiClient.startOAuth(wsUrl, token, serverId)
                .onSuccess { authUrl ->
                    loading = false
                    feedback = "Complete sign-in for $serverName in your browser."
                    runCatching {
                        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(authUrl)))
                    }
                }
                .onFailure { err ->
                    loading = false
                    feedback = err.message ?: "OAuth start failed"
                }
        }
    }

    LaunchedEffect(wsUrl, token) { reload() }

    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheetState) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 380.dp, max = 660.dp)
                .padding(horizontal = 16.dp, vertical = 4.dp),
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
                    Icon(Icons.Default.Extension, contentDescription = null, modifier = Modifier.size(20.dp))
                    Text("MCP OAuth Hub", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                }
                IconButton(onClick = ::reload) {
                    Icon(Icons.Default.Refresh, contentDescription = "Refresh MCP Hub")
                }
            }
            if (loading) LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            if (!feedback.isNullOrBlank()) {
                Text(
                    text = feedback.orEmpty(),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(vertical = 4.dp),
                )
            }
            PrimaryTabRow(selectedTabIndex = selectedTab) {
                Tab(selected = selectedTab == 0, onClick = { selectedTab = 0 }, text = { Text("Connected") })
                Tab(selected = selectedTab == 1, onClick = { selectedTab = 1 }, text = { Text("Catalog") })
                Tab(selected = selectedTab == 2, onClick = { selectedTab = 2 }, text = { Text("Custom") })
            }
            Spacer(Modifier.height(10.dp))
            when (selectedTab) {
                0 -> McpConnectedTab(
                    snapshot = snapshot,
                    onConnect = ::launchOAuth,
                    onDelete = { id ->
                        scope.launch {
                            McpHubApiClient.deleteServer(wsUrl, token, id)
                            reload()
                            onNotice("Removed $id")
                        }
                    },
                )
                1 -> McpCatalogTab(
                    catalog = catalog,
                    installedIds = snapshot.servers.map { it.id }.toSet(),
                    query = catalogQuery,
                    onQueryChange = { catalogQuery = it },
                    onAdd = { entry ->
                        if (snapshot.servers.any { it.id == entry.id }) return@McpCatalogTab
                        scope.launch {
                            loading = true
                            val res = McpHubApiClient.upsertServer(
                                wsUrl,
                                token,
                                UpsertMcpHubServerPayload(
                                    id = entry.id,
                                    name = entry.name,
                                    catalogId = entry.id,
                                    transport = entry.transport,
                                    endpointUrl = entry.endpointUrl,
                                    stdioCommand = entry.stdioCommand,
                                    authMode = entry.authMode,
                                    oauthScopes = entry.defaultScopes,
                                ),
                            )
                            loading = false
                            res.onSuccess {
                                reload()
                                selectedTab = 0
                                if (entry.authMode == "oauth2") {
                                    launchOAuth(entry.id, entry.name)
                                } else {
                                    onNotice("Added ${entry.name}")
                                }
                            }.onFailure { feedback = it.message }
                        }
                    },
                )
                else -> McpCustomServerTab(
                    onSave = { payload ->
                        scope.launch {
                            loading = true
                            val res = McpHubApiClient.upsertServer(wsUrl, token, payload)
                            loading = false
                            res.onSuccess { saved ->
                                reload()
                                selectedTab = 0
                                if (saved.authMode == "oauth2") {
                                    launchOAuth(saved.id, saved.name)
                                } else {
                                    onNotice("Saved ${saved.name}")
                                }
                            }.onFailure { feedback = it.message }
                        }
                    },
                )
            }
        }
    }
}

@Composable
private fun McpConnectedTab(
    snapshot: McpHubSnapshotUi,
    onConnect: (String, String) -> Unit,
    onDelete: (String) -> Unit,
) {
    LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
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
        if (snapshot.servers.isEmpty()) {
            item {
                Text(
                    "No external MCP servers configured yet. Pick a preset from Catalog or add a custom URL.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        items(snapshot.servers, key = { it.id }) { srv ->
            McpServerCard(srv = srv, onConnect = onConnect, onDelete = onDelete)
        }
    }
}

@Composable
private fun McpServerCard(
    srv: McpHubServerUi,
    onConnect: (String, String) -> Unit,
    onDelete: (String) -> Unit,
) {
    Surface(
        tonalElevation = 2.dp,
        shape = RoundedCornerShape(12.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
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
                IconButton(onClick = { onDelete(srv.id) }) {
                    Icon(Icons.Default.Delete, contentDescription = "Remove ${srv.name}")
                }
            }
            Row(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val statusLabel = when (srv.status) {
                    "connected" -> "Connected"
                    "auth_expired" -> "Reconnect required"
                    "ready" -> "Ready"
                    else -> "Needs auth"
                }
                Text(
                    text = "$statusLabel · ${if (srv.shareWithFleet) "Shared with hosts" else "Local host"}",
                    style = MaterialTheme.typography.labelSmall,
                    color = if (srv.needsReconnect) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
                )
                Spacer(Modifier.weight(1f))
                if (srv.authMode == "oauth2") {
                    if (srv.needsReconnect) {
                        Button(onClick = { onConnect(srv.id, srv.name) }) { Text("Reconnect") }
                    } else {
                        OutlinedButton(onClick = { onConnect(srv.id, srv.name) }) { Text("Re-auth") }
                    }
                }
            }
        }
    }
}

@Composable
private fun McpCatalogTab(
    catalog: List<McpCatalogEntryUi>,
    installedIds: Set<String>,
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
        LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            items(filtered, key = { it.id }) { item ->
                val added = item.id in installedIds
                Surface(tonalElevation = 1.dp, shape = RoundedCornerShape(12.dp), modifier = Modifier.fillMaxWidth()) {
                    Row(
                        modifier = Modifier.padding(12.dp),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text("${item.name} · ${item.category}", style = MaterialTheme.typography.titleSmall)
                            Text(
                                item.description,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        if (added) {
                            OutlinedButton(onClick = {}, enabled = false) { Text("Added") }
                        } else {
                            Button(onClick = { onAdd(item) }) {
                                Text(if (item.authMode == "oauth2") "Connect" else "Add")
                            }
                        }
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun McpCustomServerTab(onSave: (UpsertMcpHubServerPayload) -> Unit) {
    var name by remember { mutableStateOf("") }
    var endpoint by remember { mutableStateOf("") }
    var mode by remember { mutableStateOf("http:oauth2") }
    var secret by remember { mutableStateOf("") }
    var approval by remember { mutableStateOf("") }
    var attachDefault by remember { mutableStateOf(true) }
    var shareFleet by remember { mutableStateOf(false) }

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        OutlinedTextField(
            value = name,
            onValueChange = { name = it },
            label = { Text("Display Name") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            listOf(
                "http:oauth2" to "OAuth 2.1",
                "http:bearer" to "Bearer",
                "http:none" to "HTTP None",
                "stdio:none" to "Stdio",
            ).forEach { (key, label) ->
                FilterChip(selected = mode == key, onClick = { mode = key }, label = { Text(label) })
            }
        }
        val isStdio = mode.startsWith("stdio:")
        OutlinedTextField(
            value = endpoint,
            onValueChange = { endpoint = it },
            label = { Text(if (isStdio) "Stdio Command" else "Endpoint URL (https://…)") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = secret,
            onValueChange = { secret = it },
            label = { Text("Optional Client ID / Bearer Token") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = approval,
            onValueChange = { approval = it },
            label = { Text("Approval-gated tools (comma-separated or *)") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = attachDefault, onCheckedChange = { attachDefault = it })
            Text("Default attach", style = MaterialTheme.typography.bodySmall)
            Spacer(Modifier.size(12.dp))
            Checkbox(checked = shareFleet, onCheckedChange = { shareFleet = it })
            Text("Share with trusted hosts", style = MaterialTheme.typography.bodySmall)
        }
        Button(
            enabled = name.isNotBlank() && endpoint.isNotBlank(),
            modifier = Modifier.fillMaxWidth(),
            onClick = {
                val (transport, authMode) = mode.split(":")
                onSave(
                    UpsertMcpHubServerPayload(
                        name = name.trim(),
                        transport = transport,
                        endpointUrl = if (transport == "http") endpoint.trim() else null,
                        stdioCommand = if (transport == "stdio") endpoint.trim() else null,
                        authMode = authMode,
                        oauthClientId = if (authMode == "oauth2") secret.trim().ifBlank { null } else null,
                        bearerToken = if (authMode == "bearer") secret.trim().ifBlank { null } else null,
                        attachDefault = attachDefault,
                        shareWithFleet = shareFleet,
                        requireApproval = approval.split(",").map { it.trim() }.filter { it.isNotEmpty() },
                    ),
                )
            },
        ) { Text("Save MCP Server") }
    }
}

@Composable
internal fun McpReconnectAlertDialog(
    req: PendingMcpReconnectUi,
    onReconnect: () -> Unit,
    onDismiss: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Reconnect ${req.serverName}") },
        text = {
            Text(
                "Authorization expired for ${req.serverName} (HTTP 401). Tap Reconnect to re-authorize via your Redstart OAuth hub.",
            )
        },
        confirmButton = {
            Button(onClick = onReconnect) { Text("Reconnect ${req.serverName}") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Later") } },
    )
}
