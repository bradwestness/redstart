package cc.westness.redstart

import android.content.Intent
import android.net.Uri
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
import androidx.compose.material.icons.filled.Extension
import androidx.compose.material.icons.filled.Hub
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Sync
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.PrimaryTabRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

@Composable
internal fun TopBarFleetButton(
    fleetInboxCount: Int,
    onClick: () -> Unit,
) {
    IconButton(onClick = onClick) {
        if (fleetInboxCount > 0) {
            BadgedBox(
                badge = {
                    Badge {
                        Text(if (fleetInboxCount > 99) "99+" else fleetInboxCount.toString())
                    }
                },
            ) {
                Icon(Icons.Default.Hub, contentDescription = "Fleet Command Center")
            }
        } else {
            Icon(Icons.Default.Hub, contentDescription = "Fleet Command Center")
        }
    }
}

@Composable
internal fun HostAndFleetSheets(
    state: RedstartUiState,
    vm: RedstartViewModel,
    onScanQr: () -> Unit,
) {
    if (!state.isDrivingMode && state.showHostManager) {
        HostManagerBottomSheet(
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
        )
    }

    val context = LocalContext.current
    val reconnectScope = rememberCoroutineScope()
    var showMcpHub by remember(state.activeHostId) { mutableStateOf(false) }

    if (!state.isDrivingMode && state.fleet.isOpen) {
        FleetCommandCenterBottomSheet(
            fleet = state.fleet,
            tailnetDiscovered = state.tailnetDiscoveredHosts,
            onSelectTab = vm.fleet::selectTab,
            onRefresh = { vm.fleet.refreshActiveTab() },
            onSyncNow = vm.fleet::syncFleetState,
            onOpenMcpHub = {
                vm.fleet.dismiss()
                showMcpHub = true
            },
            onCheckUpdates = { vm.fleet.refreshHealth(checkUpdates = true) },
            onUpdateHost = vm.fleet::triggerHostUpdate,
            onRollingUpdateAll = vm.fleet::triggerRollingUpdateAll,
            onWakeHost = vm.fleet::wakeHost,
            onSavePeer = vm.fleet::saveTrustedPeer,
            onDeletePeer = vm.fleet::deleteTrustedPeer,
            onApprovePermission = { entry, optId -> vm.fleet.respondPermission(entry, optId, cancelled = false) },
            onDenyPermission = { entry -> vm.fleet.respondPermission(entry, null, cancelled = true) },
            onDeclineElicitation = { entry -> vm.fleet.respondElicitation(entry, "decline") },
            onMarkRead = vm.fleet::markRead,
            onJumpInbox = { entry ->
                vm.fleet.jumpToHostSession(
                    hostId = entry.hostId,
                    hostWsUrl = entry.hostWsUrl,
                    hostWebUrl = entry.hostWebUrl,
                    isSelf = entry.isSelf,
                    sessionId = entry.item.sessionId,
                    agentId = entry.item.agentId,
                )
            },
            onRunSchedule = vm.fleet::runSchedule,
            onToggleSchedule = vm.fleet::toggleSchedule,
            onSearchQueryChange = vm.fleet::updateSearchQuery,
            onJumpSearch = { hit ->
                vm.fleet.jumpToHostSession(
                    hostId = hit.hostId,
                    hostWsUrl = hit.hostWsUrl,
                    hostWebUrl = hit.hostWebUrl,
                    isSelf = hit.isSelf,
                    sessionId = hit.sessionId,
                )
            },
            onDismiss = vm.fleet::dismiss,
        )
    }

    if (!state.isDrivingMode && showMcpHub) {
        McpHubBottomSheet(
            wsUrl = state.url,
            token = state.token,
            onDismiss = { showMcpHub = false },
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
@Suppress("LongParameterList")
@Composable
internal fun FleetCommandCenterBottomSheet(
    fleet: FleetUiState,
    tailnetDiscovered: List<TailnetDiscoveredHost>,
    onSelectTab: (FleetTab) -> Unit,
    onRefresh: () -> Unit,
    onSyncNow: () -> Unit,
    onOpenMcpHub: () -> Unit = {},
    onCheckUpdates: () -> Unit,
    onUpdateHost: (FleetHostHealthUi) -> Unit,
    onRollingUpdateAll: () -> Unit,
    onWakeHost: (FleetHostHealthUi) -> Unit,
    onSavePeer: (String, String, String?, String?, String?) -> Unit,
    onDeletePeer: (String) -> Unit,
    onApprovePermission: (FleetAttentionItemUi, String) -> Unit,
    onDenyPermission: (FleetAttentionItemUi) -> Unit,
    onDeclineElicitation: (FleetAttentionItemUi) -> Unit,
    onMarkRead: (FleetAttentionItemUi) -> Unit,
    onJumpInbox: (FleetAttentionItemUi) -> Unit,
    onRunSchedule: (FleetScheduleItemUi) -> Unit,
    onToggleSchedule: (FleetScheduleItemUi, Boolean) -> Unit,
    onSearchQueryChange: (String) -> Unit,
    onJumpSearch: (FleetSearchHitUi) -> Unit,
    onDismiss: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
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
                    Icon(Icons.Default.Hub, contentDescription = null, modifier = Modifier.size(20.dp))
                    Text(
                        text = "Fleet Command Center",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    IconButton(onClick = onOpenMcpHub) {
                        Icon(Icons.Default.Extension, contentDescription = "MCP OAuth Hub")
                    }
                    IconButton(onClick = onSyncNow, enabled = !fleet.syncing) {
                        Icon(Icons.Default.Sync, contentDescription = "Sync fleet state")
                    }
                    IconButton(onClick = onRefresh) {
                        Icon(Icons.Default.Refresh, contentDescription = "Refresh fleet")
                    }
                }
            }

            PrimaryTabRow(selectedTabIndex = fleet.activeTab.ordinal) {
                FleetTab.entries.forEach { tab ->
                    Tab(
                        selected = fleet.activeTab == tab,
                        onClick = { onSelectTab(tab) },
                        text = {
                            Text(
                                text = tab.label,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        },
                    )
                }
            }

            if (fleet.loading || fleet.syncing) {
                LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            }

            fleet.feedback?.takeIf { it.isNotBlank() }?.let { msg ->
                Spacer(Modifier.height(8.dp))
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

            Spacer(Modifier.height(10.dp))
            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                when (fleet.activeTab) {
                    FleetTab.INBOX -> FleetInboxTabContent(
                        fleet = fleet,
                        onApprovePermission = onApprovePermission,
                        onDenyPermission = onDenyPermission,
                        onDeclineElicitation = onDeclineElicitation,
                        onMarkRead = onMarkRead,
                        onJump = onJumpInbox,
                    )
                    FleetTab.HEALTH -> FleetHealthTabContent(
                        fleet = fleet,
                        tailnetDiscovered = tailnetDiscovered,
                        onCheckUpdates = onCheckUpdates,
                        onUpdateHost = onUpdateHost,
                        onRollingUpdateAll = onRollingUpdateAll,
                        onWakeHost = onWakeHost,
                        onSavePeer = onSavePeer,
                        onDeletePeer = onDeletePeer,
                    )
                    FleetTab.SCHEDULES -> FleetSchedulesTabContent(
                        fleet = fleet,
                        onRunSchedule = onRunSchedule,
                        onToggleSchedule = onToggleSchedule,
                    )
                    FleetTab.SEARCH -> FleetSearchTabContent(
                        fleet = fleet,
                        onQueryChange = onSearchQueryChange,
                        onJump = onJumpSearch,
                    )
                }
            }
            Spacer(Modifier.height(12.dp))
        }
    }
}
