package cc.westness.redstart

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Dns
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Public
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

@Composable
internal fun HostScopeToggleRow(
    allHosts: Boolean,
    onSelectScope: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        FilterChip(
            selected = !allHosts,
            onClick = { onSelectScope(false) },
            label = { Text("This host") },
        )
        FilterChip(
            selected = allHosts,
            onClick = { onSelectScope(true) },
            leadingIcon = { Icon(Icons.Default.Public, contentDescription = null, modifier = Modifier.size(16.dp)) },
            label = { Text("All hosts") },
        )
    }
}

@Composable
internal fun AllHostsSchedulesContent(
    fleet: FleetUiState,
    onRunSchedule: (FleetScheduleItemUi) -> Unit,
    onToggleSchedule: (FleetScheduleItemUi, Boolean) -> Unit,
) {
    Column(modifier = Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (fleet.loading) LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
        FleetFeedbackBanner(fleet.feedback)
        if (fleet.schedules.isEmpty()) {
            Text(
                text = "No scheduled tasks across your hosts.",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(vertical = 16.dp),
            )
            return
        }
        fleet.schedules.forEach { entry ->
            FleetCardSurface {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        FleetHostBadge(entry.hostAgentBadge)
                        FleetHostBadge(entry.task.cronExpr)
                    }
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Switch(
                            checked = entry.task.enabled,
                            onCheckedChange = { onToggleSchedule(entry, it) },
                        )
                        IconButton(onClick = { onRunSchedule(entry) }) {
                            Icon(Icons.Default.PlayArrow, contentDescription = "Run now")
                        }
                    }
                }
                Text(entry.task.name, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                Text(
                    text = entry.task.prompt,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
internal fun DrawerRemoteSearchSection(
    query: String,
    fleet: FleetUiState,
    remoteHits: List<FleetSearchHitUi> = fleet.remoteSearchHitsFor(query),
    knownSessions: List<UnifiedSessionUi> = emptyList(),
    onJumpHit: (FleetSearchHitUi) -> Unit,
) {
    val knownBySid = remember(knownSessions) { knownSessions.associateBy { it.sessionId } }
    Column(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        HorizontalDivider()
        Text(
            text = "Other hosts",
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(top = 4.dp),
        )
        if (query.trim().length < 2) {
            Text(
                text = "Type at least 2 characters to search other hosts.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        } else if (fleet.isSearchingFor(query) && remoteHits.isEmpty()) {
            Text(
                text = "Searching across hosts…",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        } else if (remoteHits.isEmpty()) {
            Text(
                text = "No matches on other hosts (${fleet.searchHostCount} searched).",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        } else {
            remoteHits.forEach { hit ->
                Surface(
                    shape = RoundedCornerShape(6.dp),
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.3f),
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(6.dp))
                        .clickable { onJumpHit(hit) },
                ) {
                    Column(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 7.dp),
                        verticalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            val known = knownBySid[hit.sessionId]
                            val rawTitle = hit.sessionTitle ?: known?.title
                            val rawCwd = hit.cwd ?: known?.cwd
                            val displayTitle = remember(rawTitle, rawCwd, hit.sessionId) {
                                UnifiedMenuLogic.formatDisplayTitle(
                                    title = rawTitle,
                                    cwd = rawCwd,
                                    sessionId = hit.sessionId,
                                )
                            }
                            FleetHostBadge(if (hit.fromLocalIndex) "${hit.hostName} · Cached" else hit.hostName)
                            Text(
                                text = displayTitle,
                                style = MaterialTheme.typography.labelLarge,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                        }
                        if (hit.snippet.isNotBlank()) {
                            Text(
                                text = hit.snippet,
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun FleetFeedbackBanner(feedback: String?) {
    feedback?.takeIf { it.isNotBlank() }?.let { msg ->
        Surface(
            shape = RoundedCornerShape(10.dp),
            color = MaterialTheme.colorScheme.secondaryContainer,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(
                text = msg,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSecondaryContainer,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
            )
        }
    }
}

@Composable
internal fun HostAndFleetSheets(
    state: RedstartUiState,
    vm: RedstartViewModel,
    onScanQr: () -> Unit,
    showMcpHub: Boolean = false,
    onShowMcpHubChange: (Boolean) -> Unit = {},
) {
    val context = LocalContext.current
    val reconnectScope = rememberCoroutineScope()

    if (!state.isHandsFreeMode && state.showHostManager) {
        UnifiedHostsBottomSheet(
            state = state,
            vm = vm,
            onScanQr = onScanQr,
        )
    }

    if (!state.isHandsFreeMode && showMcpHub) {
        McpHubBottomSheet(
            wsUrl = state.url,
            token = state.token,
            onDismiss = { onShowMcpHubChange(false) },
            onNotice = vm::showBannerNotice,
        )
    }

    state.pendingMcpReconnect?.let { req ->
        McpReconnectAlertDialog(
            req = req,
            onReconnect = {
                val url = state.url
                val tok = state.token
                vm.consumeMcpReconnect()
                reconnectScope.launch {
                    McpHubApiClient.startOAuth(url, tok, req.serverId)
                        .onSuccess { authUrl ->
                            runCatching {
                                context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(authUrl)))
                            }
                        }
                        .onFailure { err -> vm.showBannerNotice(err.message ?: "Reconnect failed") }
                }
            },
            onDismiss = vm::consumeMcpReconnect,
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun UnifiedHostsBottomSheet(
    state: RedstartUiState,
    vm: RedstartViewModel,
    onScanQr: () -> Unit,
) {
    @Suppress("DEPRECATION")
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val fleet = state.fleet
    val showProfileManager = !state.isConnected || state.editingHostId != null

    ModalBottomSheet(onDismissRequest = vm::closeHostManager, sheetState = sheetState) {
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
                    Icon(Icons.Default.Dns, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
                    Text("Hosts", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (state.isConnected) {
                        IconButton(
                            onClick = {
                                vm.refreshTailnetHosts(forceRefresh = true)
                                vm.fleet.refreshHealth(checkUpdates = false)
                            },
                        ) {
                            Icon(Icons.Default.Refresh, contentDescription = "Refresh hosts")
                        }
                    }
                    TextButton(onClick = vm::closeHostManager) { Text("Done") }
                }
            }

            if ((state.isConnected && fleet.loading) || fleet.syncing) {
                LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            }
            if (fleet.feedback != null) {
                Spacer(Modifier.height(6.dp))
                FleetFeedbackBanner(fleet.feedback)
            }
            Spacer(Modifier.height(8.dp))

            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                if (showProfileManager) {
                    HostManagerContent(
                        activeHostId = state.activeHostId,
                        isConnected = state.isConnected,
                        savedHosts = state.savedHosts,
                        tailnetHosts = state.tailnetDiscoveredHosts,
                        tailnetLoading = state.tailnetDiscoveryLoading,
                        lanHosts = state.discoveredHosts,
                        editingHostId = state.editingHostId,
                        onSelectHost = vm::selectHostProfile,
                        onEditHost = vm::startEditingHost,
                        onSaveHost = vm::saveHostProfile,
                        onDeleteHost = vm::deleteHostProfile,
                        onSelectLanHost = vm::connectToDiscoveredHost,
                        onRefreshTailnet = { vm.refreshTailnetHosts(forceRefresh = true) },
                        onScanQr = onScanQr,
                        onDismiss = vm::closeHostManager,
                        showHeader = false,
                    )
                } else {
                    FleetHealthTabContent(
                        fleet = fleet,
                        tailnetDiscovered = state.tailnetDiscoveredHosts,
                        onCheckUpdates = { vm.fleet.refreshHealth(checkUpdates = true) },
                        onUpdateHost = vm.fleet::triggerHostUpdate,
                        onRollingUpdateAll = vm.fleet::triggerRollingUpdateAll,
                        onWakeHost = vm.fleet::wakeHost,
                        onSavePeer = vm.fleet::saveTrustedPeer,
                        onDeletePeer = vm.fleet::deleteTrustedPeer,
                        onToggleMutePeer = vm.fleet::setPeerMuted,
                        onSyncSettings = vm.fleet::syncFleetState,
                        savedHosts = state.savedHosts,
                        activeHostId = state.activeHostId,
                        onSelectSavedHost = { profile ->
                            vm.closeHostManager()
                            if (profile.id != state.activeHostId) vm.selectHostProfile(profile)
                        },
                        onSwitchToHealthHost = { host ->
                            val match = FleetMergeHelpers.findSavedHost(state, host.hostId, host.wsUrl, host.webUrl)
                            if (match != null) {
                                vm.closeHostManager()
                                if (match.id != state.activeHostId) vm.selectHostProfile(match)
                            } else {
                                val normalizedUrl = FleetMergeHelpers.toWsUrl(host.wsUrl.ifBlank { host.webUrl })
                                vm.saveHostProfile(
                                    HostEditInput(
                                        existingHostId = null,
                                        name = host.hostName,
                                        url = normalizedUrl,
                                        token = "",
                                        defaultCwd = "",
                                        additionalDirs = "",
                                        mcpServersRaw = "",
                                        serverHostId = host.hostId,
                                    ),
                                    connectAfter = true,
                                )
                            }
                        },
                        onEditSavedHost = vm::startEditingHost,
                        onDeleteSavedHost = { hostId ->
                            vm.deleteHostProfile(hostId)
                            vm.fleet.refreshHealth(checkUpdates = false)
                        },
                        onScanQr = {
                            vm.closeHostManager()
                            onScanQr()
                        },
                    )
                }
            }
        }
    }
}

@Composable
internal fun RedstartAttentionSheetHost(
    state: RedstartUiState,
    vm: RedstartViewModel,
    initialAllHosts: Boolean = false,
    onDismiss: () -> Unit,
) {
    AttentionInboxSheet(
        inbox = state.attentionInbox,
        busyIds = state.attentionBusyIds,
        feedback = state.attentionFeedback,
        onDismissFeedback = vm::dismissAttentionFeedback,
        onDismiss = { onDismiss(); vm.dismissAttentionFeedback() },
        onMarkAllRead = vm::markAllAttentionRead,
        onJump = vm::jumpToAttentionItem,
        onRespondPermission = vm::respondAttentionPermission,
        onRespondElicitation = vm::respondAttentionElicitation,
        onDismissUnread = vm::markAttentionSessionRead, onResolveInterruptedRun = vm.attentionCoordinator::resolveInterruptedRun, onResolveParkedWait = vm.attentionCoordinator::resolveParkedWait,
        onAllHostsSelected = { vm.fleet.selectTab(FleetTab.INBOX) },
        initialAllHosts = initialAllHosts,
        allHostsContent = {
            AllHostsInboxContent(
                fleet = state.fleet,
                onApprovePermission = { e, opt -> vm.fleet.inbox.respondPermission(e, opt, cancelled = false) },
                onDenyPermission = { e -> vm.fleet.inbox.respondPermission(e, null, cancelled = true) },
                onDeclineElicitation = { e -> vm.fleet.inbox.respondElicitation(e, "decline") },
                onMarkRead = vm.fleet.inbox::markRead,
                onResolveInterruptedRun = vm.fleet.inbox::resolveInterruptedRun,
                onResolveParkedWait = vm.fleet.inbox::resolveParkedWait,
                onJump = { e ->
                    onDismiss()
                    if (!vm.fleet.jumpToHostSession(e.hostId, e.hostWsUrl, e.hostWebUrl, e.isSelf, e.item.sessionId, e.item.agentId)) {
                        vm.openHostManager()
                    }
                },
            )
        },
    )
}

@Composable
internal fun RedstartSchedulesSheetHost(
    state: RedstartUiState,
    vm: RedstartViewModel,
    knownCwds: List<String>,
    onDismiss: () -> Unit,
) {
    SchedulesBottomSheet(
        schedules = state.schedules,
        availableAgents = state.availableAgents,
        defaultAgentId = state.activeAgentId,
        defaultCwd = state.cwd,
        knownCwds = knownCwds,
        errorMessage = state.scheduleError,
        onRefresh = vm::refreshSchedules,
        onSave = vm::saveSchedule,
        onToggleEnabled = { task, enabled ->
            vm.saveSchedule(
                SaveScheduleRequest(
                    id = task.id, name = task.name, prompt = task.prompt, cronExpr = task.cronExpr,
                    agentId = task.agentId, cwd = task.cwd, reuseSession = task.reuseSession, enabled = enabled,
                ),
            )
        },
        onRunNow = vm::runScheduleNow,
        onDelete = vm::deleteSchedule,
        onOpenSession = vm::selectSessionById,
        onDismiss = onDismiss,
        onAllHostsSelected = { vm.fleet.selectTab(FleetTab.SCHEDULES) },
        onRefreshAllHosts = vm.fleet::refreshSchedules,
        allHostsContent = {
            AllHostsSchedulesContent(
                fleet = state.fleet,
                onRunSchedule = vm.fleet::runSchedule,
                onToggleSchedule = vm.fleet::toggleSchedule,
            )
        },
    )
}
