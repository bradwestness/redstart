package cc.westness.redstart

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Devices
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import uniffi.redstart_core.SessionInfo

@OptIn(ExperimentalMaterial3Api::class)
@Composable
@Suppress("LongParameterList")
internal fun WorktreeTeleportBottomSheet(
    wsUrl: String,
    token: String?,
    target: TeleportRequestTarget,
    activeAgentId: String?,
    onTeleportSuccess: (TeleportResultUi) -> Unit,
    onDismiss: () -> Unit,
) {
    @Suppress("DEPRECATION")
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    var loading by remember { mutableStateOf(true) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var snapshot by remember { mutableStateOf<MatrixTargetsSnapshotUi?>(null) }
    var selectedHostId by remember { mutableStateOf<String?>(null) }
    var selectedAgentId by remember { mutableStateOf(activeAgentId?.takeIf { it.isNotBlank() }) }
    var includeWip by remember { mutableStateOf(true) }
    var includeCheckpoints by remember { mutableStateOf(true) }
    LaunchedEffect(wsUrl, target.cwd) {
        loading = true
        error = null
        WorktreeTeleportApi.fetchMatrixTargets(wsUrl, token, target.cwd)
            .onSuccess { data ->
                snapshot = data
                val preferred = data.hosts.firstOrNull { !it.isSelf && it.online }
                    ?: data.hosts.firstOrNull { !it.isSelf }
                    ?: data.hosts.firstOrNull()
                selectedHostId = preferred?.hostId
                selectedAgentId = preferred?.agents?.firstOrNull { it == activeAgentId }
                    ?: preferred?.agents?.firstOrNull()
                if (data.repoName.isNullOrBlank()) {
                    error = "Current workspace is not a Git repository."
                }
            }
            .onFailure { err -> error = err.message ?: "Failed loading hosts." }
        loading = false
    }

    ModalBottomSheet(
        onDismissRequest = { if (!busy) onDismiss() },
        sheetState = sheetState,
    ) {
        WorktreeTeleportSheetBody(
            target = target,
            loading = loading,
            busy = busy,
            error = error,
            snapshot = snapshot,
            selectedHostId = selectedHostId,
            selectedAgentId = selectedAgentId,
            includeWip = includeWip,
            includeCheckpoints = includeCheckpoints,
            onSelectHost = { host ->
                selectedHostId = host.hostId
                selectedAgentId = host.agents.firstOrNull { it == activeAgentId } ?: host.agents.firstOrNull()
            },
            onSelectAgent = { selectedAgentId = it },
            onToggleWip = { includeWip = it },
            onToggleCheckpoints = { includeCheckpoints = it },
            onDismiss = onDismiss,
            onSubmit = {
                val hostId = selectedHostId ?: return@WorktreeTeleportSheetBody
                busy = true
                error = null
                scope.launch {
                    WorktreeTeleportApi.teleportWorktree(
                        wsUrl = wsUrl,
                        token = token,
                        targetHostId = hostId,
                        cwd = target.cwd,
                        sessionId = target.sessionId,
                        sourceAgentId = target.sourceAgentId,
                        targetAgentId = selectedAgentId,
                        includeWip = includeWip,
                        includeCheckpoints = includeCheckpoints,
                    ).onSuccess { res ->
                        busy = false
                        onTeleportSuccess(res)
                    }.onFailure { err ->
                        busy = false
                        error = err.message ?: "Worktree teleport failed."
                    }
                }
            },
        )
    }
}

@Composable
@Suppress("LongParameterList", "LongMethod")
private fun WorktreeTeleportSheetBody(
    target: TeleportRequestTarget,
    loading: Boolean,
    busy: Boolean,
    error: String?,
    snapshot: MatrixTargetsSnapshotUi?,
    selectedHostId: String?,
    selectedAgentId: String?,
    includeWip: Boolean,
    includeCheckpoints: Boolean,
    onSelectHost: (MatrixTargetHostUi) -> Unit,
    onSelectAgent: (String) -> Unit,
    onToggleWip: (Boolean) -> Unit,
    onToggleCheckpoints: (Boolean) -> Unit,
    onDismiss: () -> Unit,
    onSubmit: () -> Unit,
) {
    val hosts = snapshot?.hosts.orEmpty()
    val selectedHost = hosts.firstOrNull { it.hostId == selectedHostId } ?: hosts.firstOrNull()
    val agents = selectedHost?.agents.orEmpty()

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 20.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(Icons.Default.Devices, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
            Text("Continue on Another Host", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
        }
        val repoSubtitle = snapshot?.repoName?.let { name ->
            val dirty = if (snapshot.isDirty) " · dirty WIP" else ""
            "$name (${snapshot.branch ?: "HEAD"}$dirty)"
        } ?: target.cwd
        Text(
            text = repoSubtitle,
            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (loading || busy) LinearProgressIndicator(modifier = Modifier.fillMaxWidth())

        if (hosts.isNotEmpty()) {
            TeleportHostChipsRow(hosts, selectedHost?.hostId, busy, onSelectHost)
        }
        if (agents.size > 1) {
            TeleportAgentChipsRow(agents, selectedAgentId, busy, onSelectAgent)
        }

        TeleportToggleRow("Include uncommitted changes (WIP)", includeWip, !busy, onToggleWip)
        TeleportToggleRow("Include checkpoint history", includeCheckpoints, !busy, onToggleCheckpoints)

        error?.let { msg ->
            Text(msg, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
        }
        TeleportSubmitRow(
            busy = busy,
            canSubmit = !busy && !loading && selectedHost != null && !snapshot?.repoName.isNullOrBlank(),
            targetHostName = selectedHost?.hostName,
            onDismiss = onDismiss,
            onSubmit = onSubmit,
        )
        Spacer(Modifier.height(16.dp))
    }
}

@Composable
private fun TeleportHostChipsRow(
    hosts: List<MatrixTargetHostUi>,
    selectedHostId: String?,
    busy: Boolean,
    onSelectHost: (MatrixTargetHostUi) -> Unit,
) {
    Text("Target Host", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    Row(
        modifier = Modifier.horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        hosts.forEach { host ->
            val suffix = if (host.isSelf) " (this)" else ""
            val label = "${host.hostName}$suffix · ${WorktreeTeleportLogic.formatOsArch(host.os, host.arch)}"
            FilterChip(
                selected = host.hostId == selectedHostId,
                onClick = { if (!busy) onSelectHost(host) },
                label = { Text(label) },
            )
        }
    }
    if (hosts.isNotEmpty() && hosts.all { it.isSelf }) {
        Text(
            text = "Only this host is currently online. Teleporting creates an isolated worktree here — add sibling hosts in Hosts to teleport across machines.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}
@Composable
private fun TeleportAgentChipsRow(
    agents: List<String>,
    selectedAgentId: String?,
    busy: Boolean,
    onSelectAgent: (String) -> Unit,
) {
    Text("Agent on Target Host", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    Row(
        modifier = Modifier.horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        agents.forEach { aid ->
            FilterChip(
                selected = aid == selectedAgentId,
                onClick = { if (!busy) onSelectAgent(aid) },
                label = { Text(aid) },
            )
        }
    }
}

@Composable
private fun TeleportSubmitRow(
    busy: Boolean,
    canSubmit: Boolean,
    targetHostName: String?,
    onDismiss: () -> Unit,
    onSubmit: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        OutlinedButton(onClick = onDismiss, enabled = !busy, modifier = Modifier.weight(1f)) {
            Text("Cancel")
        }
        Button(onClick = onSubmit, enabled = canSubmit, modifier = Modifier.weight(1.4f)) {
            if (busy) {
                CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
            } else {
                Text(targetHostName?.let { "Teleport to $it" } ?: "Teleport")
            }
        }
    }
}

@Composable
private fun TeleportToggleRow(
    label: String,
    checked: Boolean,
    enabled: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(label, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
        Switch(checked = checked, onCheckedChange = onCheckedChange, enabled = enabled)
    }
}

internal fun buildSessionTeleportAction(
    target: SessionInfo,
    state: RedstartUiState,
    item: UnifiedSessionUi?,
    onCloseDrawer: () -> Unit,
    onRequestTeleport: ((TeleportRequestTarget) -> Unit)?,
): (() -> Unit)? {
    val fn = onRequestTeleport ?: return null
    if (item != null && !item.isSelf) return null
    val cwd = target.cwd?.takeIf { it.isNotBlank() } ?: state.cwd
    val agentId = item?.agentId ?: state.activeAgentId
    return if (cwd.isNotBlank()) {
        {
            onCloseDrawer()
            fn(TeleportRequestTarget(cwd, target.id, agentId))
        }
    } else {
        null
    }
}
