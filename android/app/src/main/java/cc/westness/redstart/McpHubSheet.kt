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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Extension
import androidx.compose.material.icons.filled.Refresh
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
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.PrimaryTabRow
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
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
    @Suppress("DEPRECATION")
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val controller = remember(wsUrl, token, scope) {
        McpHubSheetController(wsUrl = wsUrl, token = token, scope = scope, onNotice = onNotice) { authUrl ->
            runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(authUrl))) }
        }
    }

    LaunchedEffect(controller) { controller.reload() }

    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheetState) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 380.dp, max = 660.dp)
                .padding(horizontal = 16.dp, vertical = 4.dp),
        ) {
            McpHubHeaderRow(snapshot = controller.snapshot, onRefresh = controller::reload)
            if (controller.loading || controller.mutating) LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            controller.feedback?.takeIf { it.isNotBlank() }?.let { msg ->
                Text(
                    text = msg,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(vertical = 4.dp),
                )
            }
            PrimaryTabRow(selectedTabIndex = controller.selectedTab) {
                Tab(selected = controller.selectedTab == 0, onClick = { controller.selectedTab = 0 }, text = { Text("Connected") })
                Tab(selected = controller.selectedTab == 1, onClick = { controller.selectedTab = 1 }, text = { Text("Catalog") })
                Tab(selected = controller.selectedTab == 2, onClick = { controller.selectedTab = 2 }, text = { Text("Custom") })
            }
            Spacer(Modifier.height(10.dp))
            McpHubTabContent(controller = controller)
        }
    }
}

@Composable
private fun McpHubHeaderRow(snapshot: McpHubSnapshotUi, onRefresh: () -> Unit) {
    val activeTotal = snapshot.servers.count { it.enabled } + snapshot.remoteServers.count { it.enabled }
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Column {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(Icons.Default.Extension, contentDescription = null, modifier = Modifier.size(20.dp))
                Text("MCP Hub", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            }
            if (activeTotal > 0) {
                val hostSuffix = if (snapshot.hostName.isNotBlank()) " on ${snapshot.hostName}" else ""
                Text(
                    text = "$activeTotal active$hostSuffix",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        IconButton(onClick = onRefresh) {
            Icon(Icons.Default.Refresh, contentDescription = "Refresh MCP Hub")
        }
    }
}

@Composable
private fun McpHubTabContent(controller: McpHubSheetController) {
    val busy = controller.mutating
    when (controller.selectedTab) {
        0 -> McpConnectedTab(
            snapshot = controller.snapshot,
            busy = busy,
            onConnect = controller::launchOAuth,
            onDelete = controller::deleteServer,
            onToggleShare = controller::toggleShare,
            onToggleAttach = controller::toggleAttach,
            onToggleRemoteEnabled = controller::toggleRemoteEnabled,
            onSelectRemoteProvider = controller::selectRemoteProvider,
        )
        1 -> McpCatalogTab(
            catalog = controller.catalog,
            installedIds = controller.snapshot.servers.map { it.id }.toSet(),
            remoteById = controller.snapshot.remoteServers.associateBy { it.id },
            busy = busy,
            query = controller.catalogQuery,
            onQueryChange = { controller.catalogQuery = it },
            onAdd = controller::addCatalogEntry,
        )
        else -> McpCustomServerTab(busy = busy, onSave = controller::saveCustomServer)
    }
}

private class McpHubSheetController(
    private val wsUrl: String,
    private val token: String?,
    private val scope: CoroutineScope,
    private val onNotice: (String) -> Unit,
    private val onOpenAuthUrl: (String) -> Unit,
) {
    var selectedTab by mutableIntStateOf(0)
    var loading by mutableStateOf(false)
    var mutating by mutableStateOf(false)
    var feedback by mutableStateOf<String?>(null)
    var snapshot by mutableStateOf(McpHubSnapshotUi())
    var catalog by mutableStateOf<List<McpCatalogEntryUi>>(emptyList())
    var catalogQuery by mutableStateOf("")
    private var reloadSeq = 0L
    private var reloadJob: Job? = null

    fun reload() {
        if (wsUrl.isBlank()) return
        val seq = ++reloadSeq
        reloadJob?.cancel()
        reloadJob = scope.launch {
            loading = true
            val snapDeferred = async { McpHubApiClient.fetchSnapshot(wsUrl, token) }
            val catDeferred = async { McpHubApiClient.fetchCatalog(wsUrl, token) }
            val snap = snapDeferred.await()
            val cat = catDeferred.await()
            if (seq != reloadSeq) return@launch
            loading = false
            if (snap != null) snapshot = snap
            if (cat.isNotEmpty()) catalog = cat
        }
    }

    fun launchOAuth(serverId: String, serverName: String) {
        runMutation("Starting OAuth 2.1 for $serverName…") {
            McpHubApiClient.startOAuth(wsUrl, token, serverId)
                .onSuccess { authUrl ->
                    feedback = "Complete sign-in for $serverName in your browser."
                    onOpenAuthUrl(authUrl)
                }
                .onFailure { feedback = it.message ?: "OAuth start failed" }
        }
    }

    fun deleteServer(id: String) = runMutation {
        if (McpHubApiClient.deleteServer(wsUrl, token, id)) {
            reload()
            onNotice("Removed $id")
        } else {
            feedback = "Failed removing $id"
        }
    }

    fun toggleShare(id: String, next: Boolean) = runMutation {
        McpHubApiClient.updateServerFlags(wsUrl, token, id, shareWithFleet = next)
            .onSuccess {
                reload()
                feedback = if (next) "Shared $id with tailnet" else "Stopped sharing $id"
            }
            .onFailure { feedback = it.message }
    }

    fun toggleAttach(id: String, next: Boolean) = runMutation {
        McpHubApiClient.updateServerFlags(wsUrl, token, id, attachDefault = next)
            .onSuccess { reload() }
            .onFailure { feedback = it.message }
    }

    fun toggleRemoteEnabled(id: String, next: Boolean) = runMutation {
        McpHubApiClient.updateRemoteOverride(wsUrl, token, id, enabled = next)
            .onSuccess {
                reload()
                feedback = if (next) "Enabled $id on this host" else "Muted $id on this host"
            }
            .onFailure { feedback = it.message }
    }

    fun selectRemoteProvider(id: String, hostId: String) = runMutation {
        McpHubApiClient.updateRemoteOverride(wsUrl, token, id, preferredHostId = hostId)
            .onSuccess { reload() }
            .onFailure { feedback = it.message }
    }

    fun addCatalogEntry(entry: McpCatalogEntryUi) {
        if (snapshot.servers.any { it.id == entry.id }) return
        val payload = UpsertMcpHubServerPayload(
            id = entry.id,
            name = entry.name,
            catalogId = entry.id,
            transport = entry.transport,
            endpointUrl = entry.endpointUrl,
            stdioCommand = entry.stdioCommand,
            authMode = entry.authMode,
            oauthScopes = entry.defaultScopes,
        )
        upsertAndFinish(payload, "Added ${entry.name}")
    }

    fun saveCustomServer(payload: UpsertMcpHubServerPayload) {
        upsertAndFinish(payload, "Saved ${payload.name}")
    }

    private fun upsertAndFinish(payload: UpsertMcpHubServerPayload, noticeText: String) {
        var oauthTarget: Pair<String, String>? = null
        runMutation {
            McpHubApiClient.upsertServer(wsUrl, token, payload)
                .onSuccess { saved ->
                    reload()
                    selectedTab = 0
                    if (saved.authMode == "oauth2") {
                        oauthTarget = saved.id to saved.name
                    } else {
                        onNotice(noticeText)
                    }
                }
                .onFailure { feedback = it.message }
        }.invokeOnCompletion {
            oauthTarget?.let { (id, name) -> launchOAuth(id, name) }
        }
    }

    private fun runMutation(initialFeedback: String? = null, block: suspend () -> Unit): Job {
        if (mutating) return Job().apply { complete() }
        return scope.launch {
            mutating = true
            if (initialFeedback != null) feedback = initialFeedback
            try {
                block()
            } finally {
                mutating = false
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun McpCustomServerTab(busy: Boolean, onSave: (UpsertMcpHubServerPayload) -> Unit) {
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
            if (!isStdio) {
                Spacer(Modifier.size(12.dp))
                Checkbox(checked = shareFleet, onCheckedChange = { shareFleet = it })
                Text("Share with tailnet", style = MaterialTheme.typography.bodySmall)
            }
        }
        Button(
            enabled = !busy && name.isNotBlank() && endpoint.isNotBlank(),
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
                        shareWithFleet = !isStdio && shareFleet,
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
