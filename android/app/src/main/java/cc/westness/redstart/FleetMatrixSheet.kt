package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Layers
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.SwapHoriz
import androidx.compose.material3.IconButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun FleetMatrixBottomSheet(
    wsUrl: String,
    token: String?,
    cwd: String,
    onOpenWorktreeSession: (MatrixLegResultUi) -> Unit,
    onDismiss: () -> Unit,
) {
    @Suppress("DEPRECATION")
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    var loading by remember { mutableStateOf(true) }
    var submitting by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var targets by remember { mutableStateOf<MatrixTargetsSnapshotUi?>(null) }
    var selectedHosts by remember { mutableStateOf<Set<String>>(emptySet()) }
    var command by remember { mutableStateOf("") }
    var artifactsInput by remember { mutableStateOf("") }
    var includeWip by remember { mutableStateOf(true) }
    var keepWorktree by remember { mutableStateOf(false) }
    var activeRun by remember { mutableStateOf<MatrixRunSnapshotUi?>(null) }

    LaunchedEffect(wsUrl, cwd) {
        loading = true
        error = null
        WorktreeTeleportApi.fetchMatrixTargets(wsUrl, token, cwd)
            .onSuccess { data ->
                targets = data
                selectedHosts = data.hosts.filter { it.online }.map { it.hostId }.toSet()
                    .ifEmpty { data.hosts.firstOrNull()?.let { setOf(it.hostId) }.orEmpty() }
                if (command.isBlank() && data.presets.isNotEmpty()) {
                    command = data.presets.first().command
                }
                if (data.repoName.isNullOrBlank()) {
                    error = "Open a Git repository workspace to run a Cross-OS Verify Matrix."
                }
            }
            .onFailure { err -> error = err.message ?: "Failed loading fleet targets." }
        loading = false
    }

    LaunchedEffect(wsUrl, activeRun?.matrixId, activeRun?.status) {
        val run = activeRun ?: return@LaunchedEffect
        if (run.status != "running") return@LaunchedEffect
        pollMatrixRunUntilDone(
            wsUrl = wsUrl,
            token = token,
            matrixId = run.matrixId,
            onUpdate = { activeRun = it },
            onLost = { error = it },
        )
    }
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheetState) {
        FleetMatrixSheetBody(
            loading = loading,
            submitting = submitting,
            error = error,
            targets = targets,
            selectedHosts = selectedHosts,
            command = command,
            artifactsInput = artifactsInput,
            includeWip = includeWip,
            keepWorktree = keepWorktree,
            activeRun = activeRun,
            onToggleHost = { id ->
                selectedHosts = if (id in selectedHosts) selectedHosts - id else selectedHosts + id
            },
            onCommandChange = { command = it },
            onArtifactsChange = { artifactsInput = it },
            onToggleWip = { includeWip = it },
            onToggleKeep = { keepWorktree = it },
            onOpenWorktreeSession = onOpenWorktreeSession,
            onDismiss = onDismiss,
            onSubmit = {
                submitting = true
                error = null
                scope.launch {
                    WorktreeTeleportApi.startMatrixRun(
                        wsUrl = wsUrl,
                        token = token,
                        cwd = cwd,
                        hostIds = selectedHosts.toList(),
                        command = command.trim(),
                        artifactPaths = WorktreeTeleportLogic.parseArtifactPaths(artifactsInput),
                        includeWip = includeWip,
                        keepWorktree = keepWorktree,
                    ).onSuccess { run ->
                        activeRun = run
                    }.onFailure { err ->
                        error = err.message ?: "Failed starting matrix verification."
                    }
                    submitting = false
                }
            },
        )
    }
}

@Composable
@Suppress("LongParameterList", "LongMethod")
private fun FleetMatrixSheetBody(
    loading: Boolean,
    submitting: Boolean,
    error: String?,
    targets: MatrixTargetsSnapshotUi?,
    selectedHosts: Set<String>,
    command: String,
    artifactsInput: String,
    includeWip: Boolean,
    keepWorktree: Boolean,
    activeRun: MatrixRunSnapshotUi?,
    onToggleHost: (String) -> Unit,
    onCommandChange: (String) -> Unit,
    onArtifactsChange: (String) -> Unit,
    onToggleWip: (Boolean) -> Unit,
    onToggleKeep: (Boolean) -> Unit,
    onOpenWorktreeSession: (MatrixLegResultUi) -> Unit,
    onDismiss: () -> Unit,
    onSubmit: () -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 20.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(Icons.Default.Layers, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
            Text("Cross-OS Verify Matrix", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
        }
        if (loading || submitting || activeRun?.status == "running") {
            LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
        }

        val hosts = targets?.hosts.orEmpty()
        if (hosts.isNotEmpty()) {
            MatrixHostChipsRow(hosts, selectedHosts, onToggleHost)
        }
        val presets = targets?.presets.orEmpty()
        if (presets.isNotEmpty()) {
            MatrixPresetChipsRow(presets, command, onCommandChange)
        }

        OutlinedTextField(
            value = command,
            onValueChange = onCommandChange,
            label = { Text("Build / test command") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = artifactsInput,
            onValueChange = onArtifactsChange,
            label = { Text("Artifact paths to pull back (optional, comma-separated)") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        MatrixSwitchRow("Include uncommitted WIP", includeWip, onToggleWip)
        MatrixSwitchRow("Keep worktrees after pass", keepWorktree, onToggleKeep)

        error?.let { msg ->
            Text(msg, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
        }

        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedButton(onClick = onDismiss, modifier = Modifier.weight(1f)) { Text("Close") }
            Button(
                onClick = onSubmit,
                enabled = !submitting && !loading && selectedHosts.isNotEmpty() && command.isNotBlank() && !targets?.repoName.isNullOrBlank(),
                modifier = Modifier.weight(1.4f),
            ) {
                Text("Run (${selectedHosts.size})")
            }
        }

        activeRun?.let { run ->
            Text(
                text = "${run.repoName} · ${run.branch} (${run.status.uppercase()})",
                style = MaterialTheme.typography.labelLarge,
                fontWeight = FontWeight.SemiBold,
            )
            run.legs.forEach { leg ->
                MatrixLegResultCard(leg = leg, onOpenWorktreeSession = onOpenWorktreeSession)
            }
        }
        Spacer(Modifier.height(16.dp))
    }
}

@Composable
private fun MatrixSwitchRow(label: String, checked: Boolean, onCheckedChange: (Boolean) -> Unit) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(label, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
        Switch(checked = checked, onCheckedChange = onCheckedChange)
    }
}

@Composable
private fun MatrixLegResultCard(
    leg: MatrixLegResultUi,
    onOpenWorktreeSession: (MatrixLegResultUi) -> Unit,
) {
    val statusColor = when (leg.status) {
        "passed" -> MaterialTheme.colorScheme.primary
        "failed" -> MaterialTheme.colorScheme.error
        else -> MaterialTheme.colorScheme.onSurfaceVariant
    }
    Surface(
        shape = RoundedCornerShape(10.dp),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = "${leg.hostName} · ${WorktreeTeleportLogic.formatOsArch(leg.os, leg.arch)}",
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(leg.status.uppercase(), style = MaterialTheme.typography.labelSmall, color = statusColor)
            }
            MatrixLegMetaAndArtifacts(leg)
            MatrixLegLogsAndAction(leg, onOpenWorktreeSession)
        }
    }
}

@Composable
private fun MatrixLegMetaAndArtifacts(leg: MatrixLegResultUi) {
    val meta = listOfNotNull(
        leg.durationMs.takeIf { it > 0L }?.let(WorktreeTeleportLogic::formatDuration),
        leg.exitCode?.let { "exit $it" },
        leg.bundleBytes.takeIf { it > 0 }?.let { "${(it / 1024).coerceAtLeast(1)} KiB" },
    ).joinToString(" · ")
    if (meta.isNotEmpty()) {
        Text(meta, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    leg.error?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
    leg.artifacts.forEach { art ->
        val suffix = if (art.verified) "SHA-256 verified" else (art.error ?: "failed")
        Text(
            text = "${art.relPath} · $suffix",
            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
            color = if (art.verified) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error,
        )
    }
}

@Composable
private fun MatrixLegLogsAndAction(
    leg: MatrixLegResultUi,
    onOpenWorktreeSession: (MatrixLegResultUi) -> Unit,
) {
    var expanded by remember(leg.legId) { mutableStateOf(false) }
    val logs = listOf(leg.stdoutTail, leg.stderrTail)
        .filter { it.isNotBlank() }
        .joinToString("\n--- stderr ---\n")
    if (logs.isNotBlank()) {
        TextButton(onClick = { expanded = !expanded }) {
            Text(if (expanded) "Hide logs" else "Show output (${logs.length} chars)")
        }
        if (expanded) {
            Text(
                text = logs.take(4000),
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
            )
        }
    }
    val canOpenWt = !leg.worktreePath.isNullOrBlank() && !leg.worktreeCleaned &&
        (leg.status == "failed" || leg.status == "passed")
    if (canOpenWt) {
        OutlinedButton(onClick = { onOpenWorktreeSession(leg) }) {
            Text("Open session in worktree")
        }
    }
}
@Composable
internal fun WorkspaceInspectorHeaderActions(
    cwd: String,
    onOpenTeleport: (() -> Unit)?,
    onOpenMatrix: (() -> Unit)?,
    onOpenHandoff: (() -> Unit)? = null,
    onRefresh: () -> Unit,
) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        if (onOpenHandoff != null && cwd.isNotBlank()) {
            IconButton(onClick = onOpenHandoff) {
                Icon(Icons.Default.SwapHoriz, contentDescription = "Continue with another agent")
            }
        }
        if (onOpenTeleport != null && cwd.isNotBlank()) {
            IconButton(onClick = onOpenTeleport) {
                Icon(Icons.AutoMirrored.Filled.Send, contentDescription = "Continue on another host")
            }
        }
        if (onOpenMatrix != null && cwd.isNotBlank()) {
            IconButton(onClick = onOpenMatrix) {
                Icon(Icons.Default.Layers, contentDescription = "Cross-OS Verify Matrix")
            }
        }
        IconButton(onClick = onRefresh) {
            Icon(Icons.Default.Refresh, contentDescription = "Refresh workspace")
        }
    }
}

private suspend fun pollMatrixRunUntilDone(
    wsUrl: String,
    token: String?,
    matrixId: String,
    onUpdate: (MatrixRunSnapshotUi) -> Unit,
    onLost: (String) -> Unit,
) {
    var failures = 0
    while (true) {
        delay(1200L)
        val res = WorktreeTeleportApi.fetchMatrixRun(wsUrl, token, matrixId)
        val updated = res.getOrNull()
        if (updated == null) {
            failures += 1
            if (failures >= 3) {
                onLost(res.exceptionOrNull()?.message ?: "Lost connection while polling matrix run.")
                return
            }
            continue
        }
        failures = 0
        onUpdate(updated)
        if (updated.status != "running") return
    }
}

@Composable
private fun MatrixHostChipsRow(
    hosts: List<MatrixTargetHostUi>,
    selectedHosts: Set<String>,
    onToggleHost: (String) -> Unit,
) {
    Text("Target Hosts", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    Row(
        modifier = Modifier.horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        hosts.forEach { host ->
            val label = "${host.hostName} · ${WorktreeTeleportLogic.formatOsArch(host.os, host.arch)}"
            FilterChip(
                selected = host.hostId in selectedHosts,
                onClick = { onToggleHost(host.hostId) },
                label = { Text(label) },
            )
        }
    }
}

@Composable
private fun MatrixPresetChipsRow(
    presets: List<MatrixCommandPresetUi>,
    command: String,
    onCommandChange: (String) -> Unit,
) {
    Row(
        modifier = Modifier.horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        presets.forEach { preset ->
            FilterChip(
                selected = command.trim() == preset.command,
                onClick = { onCommandChange(preset.command) },
                label = { Text(preset.label) },
            )
        }
    }
}

internal suspend fun openMatrixWorktreeSession(
    state: RedstartUiState,
    vm: RedstartViewModel,
    leg: MatrixLegResultUi,
) {
    val wt = leg.worktreePath ?: return
    if (!leg.sessionId.isNullOrBlank()) {
        val jumped = vm.fleet.jumpToHostSession(leg.hostId, "", leg.hostWebUrl, leg.isSelf, leg.sessionId, leg.agentId, fallbackCwd = wt)
        if (!jumped) vm.openHostManager()
        return
    }
    UnifiedMenuApi.launchSession(state.url, state.token, leg.hostId, leg.agentId, wt)
        .onSuccess { res -> handleMatrixWorktreeLaunch(vm, res, wt) }
        .onFailure { err -> vm.showBannerNotice(err.message ?: "Failed opening worktree session") }
}

private fun handleMatrixWorktreeLaunch(
    vm: RedstartViewModel,
    res: FleetLaunchResultUi,
    wt: String,
) {
    if (res.waking) {
        vm.showBannerNotice("Waking ${res.hostName} via Wake-on-LAN…")
    } else if (!res.sessionId.isNullOrBlank()) {
        val jumped = vm.fleet.jumpToHostSession(
            res.hostId,
            res.hostWsUrl,
            res.hostWebUrl,
            res.isSelf,
            res.sessionId,
            res.agentId,
            fallbackCwd = wt,
        )
        if (!jumped) vm.openHostManager()
    }
}
