package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.DrawerState
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.hapticfeedback.HapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import uniffi.redstart_core.SessionInfo

@Composable
internal fun MainDrawerContent(
    state: RedstartUiState,
    vm: RedstartViewModel,
    modals: RedstartModalState,
    drawerState: DrawerState,
    scope: CoroutineScope,
    haptics: HapticFeedback,
) {
    val unifiedSessionsFiltered = remember(
        modals.unifiedSnapshot,
        modals.unifiedFilters,
        state.sessionSearchQuery,
        state.searchSnippets,
        state.sessions,
        state.sessionId,
        state.sessionCatalogMeta,
        state.pinnedSessionIds,
        state.archivedSessionIds,
        state.activeTurns,
        state.hostName,
        state.activeAgentId,
        state.availableAgents,
    ) {
        buildUnifiedDrawerSessions(state, modals.unifiedSnapshot, modals.unifiedFilters)
    }

    val drawerInteractive = drawerState.targetValue == DrawerValue.Open
    val drawerKeyboardDismiss = rememberComposerKeyboardDismissState(hasAnyOverlay = !drawerInteractive)
    ModalDrawerSheet(modifier = Modifier.suppressBehindHandsFreeMode(!drawerInteractive)) {
        Column(modifier = Modifier.fillMaxSize().dismissKeyboardOnOutsidePointer(drawerKeyboardDismiss)) {
        UnifiedDrawerHeader(
            onClose = { scope.launch { drawerState.close() } },
            onNewSession = {
                modals.newSessionWorktreeMode = false
                modals.showNewSessionRepoSheet = true
            },
        )
        HorizontalDivider()
        val drawerAgents = modals.unifiedSnapshot?.agents?.takeIf { it.isNotEmpty() }
            ?: state.availableAgents.map { FleetSessionAgentUi(it.id, it.label) }
        UnifiedSearchAndFilterBar(
            searchQuery = state.sessionSearchQuery,
            drawerOpen = drawerInteractive,
            keyboardDismissState = drawerKeyboardDismiss,
            onSearchChange = { q ->
                vm.updateSessionSearch(q)
                vm.fleet.updateSearchQuery(if (q.trim().length >= 2) q else "")
            },
            filters = modals.unifiedFilters,
            onFiltersChange = { next ->
                if (next.tab != modals.unifiedFilters.tab) vm.setUnifiedMenuTab(next.tab)
                modals.unifiedFilters = next
            },
            hosts = modals.unifiedSnapshot?.hosts.orEmpty(),
            agents = drawerAgents,
        )
        UnifiedSessionList(
            sessions = unifiedSessionsFiltered,
            filters = modals.unifiedFilters,
            selfHostId = modals.unifiedSnapshot?.selfHostId,
            hostErrors = modals.unifiedSnapshot?.errors.orEmpty(),
            activeSessionId = state.sessionId,
            activeAgentId = state.activeAgentId,
            showHostTag = modals.unifiedSnapshot?.hasMultipleHosts == true,
            showAgentTag = drawerAgents.size > 1,
            searchQuery = state.sessionSearchQuery,
            searchSnippets = state.searchSnippets,
            knownSessions = modals.unifiedSnapshot?.sessions.orEmpty(),
            fleetState = state.fleet,
            worktrees = state.worktrees,
            onSelect = { item ->
                scope.launch { drawerState.close() }
                selectUnifiedSession(state, vm, item)
            },
            onOpenLocalActions = { item ->
                haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                modals.sessionActionsItem = item
                modals.sessionActionsTarget = if (item.isSelf) {
                    state.sessions.firstOrNull { it.id == item.sessionId }
                        ?: SessionInfo(id = item.sessionId, title = item.title, cwd = item.cwd)
                } else {
                    SessionInfo(id = item.sessionId, title = item.title, cwd = item.cwd)
                }
            },
            onCleanupWorktree = { wt, sid -> modals.worktreeCleanupTarget = WorktreeCleanupTarget(wt, sid) },
            onJumpRemoteHit = { hit ->
                scope.launch { drawerState.close() }
                val jumped = vm.fleet.jumpToHostSession(
                    hit.hostId,
                    hit.hostWsUrl,
                    hit.hostWebUrl,
                    hit.isSelf,
                    hit.sessionId,
                    agentId = hit.agentId,
                    fallbackCwd = hit.cwd,
                )
                if (!jumped) vm.openHostManager()
            },
            modifier = Modifier.weight(1f),
        )
        DrawerFooterDock(
            activeScheduleCount = state.schedules.count { it.enabled },
            hostsSelected = state.showHostManager || state.showConnectionEditor,
            mcpSelected = modals.showMcpHubSheet,
            schedulesSelected = modals.showSchedulesSheet,
            prefsSelected = modals.showSessionAudioSheet || modals.showVoiceSettingsSheet,
            onOpenHosts = {
                scope.launch { drawerState.close() }
                if (state.savedHosts.isNotEmpty() || state.isConnected) {
                    vm.openHostManager()
                } else {
                    vm.toggleConnectionEditor()
                }
            },
            onOpenMcp = {
                scope.launch { drawerState.close() }
                modals.showMcpHubSheet = true
            },
            onOpenSchedules = {
                scope.launch { drawerState.close() }
                vm.refreshSchedules()
                modals.showSchedulesSheet = true
            },
            onOpenPrefs = {
                scope.launch { drawerState.close() }
                modals.showSessionAudioSheet = true
            },
        )
        }
    }
}

@Composable
internal fun UnifiedDrawerHeader(
    onClose: () -> Unit,
    onNewSession: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 4.dp, end = 12.dp, top = 6.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        IconButton(onClick = onClose, modifier = Modifier.size(40.dp)) {
            Icon(Icons.Default.Close, contentDescription = "Close menu")
        }
        Text(
            text = "Redstart",
            style = MaterialTheme.typography.titleMedium,
            fontWeight = FontWeight.SemiBold,
            modifier = Modifier.weight(1f),
        )
        if (BuildConfig.DEBUG) {
            Surface(
                shape = RoundedCornerShape(999.dp),
                color = MaterialTheme.colorScheme.tertiaryContainer,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.tertiary.copy(alpha = 0.5f)),
            ) {
                Text(
                    text = "DEV",
                    style = MaterialTheme.typography.labelSmall.copy(
                        fontFamily = FontFamily.Monospace,
                        fontWeight = FontWeight.Bold,
                    ),
                    color = MaterialTheme.colorScheme.onTertiaryContainer,
                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                )
            }
        }
        Surface(
            shape = RoundedCornerShape(999.dp),
            color = MaterialTheme.colorScheme.primary,
            modifier = Modifier
                .clip(RoundedCornerShape(999.dp))
                .clickable(onClick = onNewSession),
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 7.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Icon(
                    imageVector = Icons.Default.Add,
                    contentDescription = "New session",
                    tint = MaterialTheme.colorScheme.onPrimary,
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = "New",
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onPrimary,
                )
            }
        }
    }
}

private fun selectUnifiedSession(
    state: RedstartUiState,
    vm: RedstartViewModel,
    item: UnifiedSessionUi,
) {
    if (item.isSelf && (item.agentId.isBlank() || item.agentId == state.activeAgentId)) {
        val local = state.sessions.firstOrNull { it.id == item.sessionId }
            ?: SessionInfo(id = item.sessionId, title = item.title, cwd = item.cwd)
        vm.selectSession(local)
        return
    }
    val ok = vm.fleet.jumpToHostSession(
        hostId = item.hostId,
        hostWsUrl = item.hostWsUrl,
        hostWebUrl = item.hostWebUrl,
        isSelf = item.isSelf,
        sessionId = item.sessionId,
        agentId = item.agentId,
        fallbackCwd = item.cwd,
    )
    if (!ok) vm.openHostManager()
}

private fun toLocalUnifiedSessionUi(
    state: RedstartUiState,
    session: SessionInfo,
    hostId: String,
    hostName: String,
    activeLabel: String,
    nowSecs: Long,
): UnifiedSessionUi {
    val meta = state.sessionCatalogMeta[session.id]
    val localLive = meta?.liveState ?: if (session.id == state.sessionId && state.isConnected) "live_local" else null
    return UnifiedSessionUi(
        hostId = hostId,
        hostName = hostName,
        hostWebUrl = "",
        hostWsUrl = state.url,
        isSelf = true,
        agentId = state.activeAgentId.orEmpty(),
        agentLabel = activeLabel,
        sessionId = session.id,
        title = session.title,
        cwd = session.cwd,
        updatedAt = meta?.updatedAt?.takeIf { it > 0L } ?: nowSecs,
        pinned = session.id in state.pinnedSessionIds,
        archived = session.id in state.archivedSessionIds,
        activeTurnLabel = state.activeTurns[session.id]?.label,
        liveState = localLive,
    )
}

private fun overlaySnapshotWithLocalSessions(
    state: RedstartUiState,
    snap: FleetSessionsSnapshotUi,
    activeLabel: String,
    nowSecs: Long,
): List<UnifiedSessionUi> {
    val seenSelf = HashSet<String>(snap.sessions.size)
    val overlaid = snap.sessions.mapTo(ArrayList(snap.sessions.size + state.sessions.size)) { item ->
        val isActiveAgentRow = item.isSelf &&
            (state.activeAgentId.isNullOrBlank() || item.agentId == state.activeAgentId)
        if (!isActiveAgentRow) return@mapTo item
        seenSelf.add(item.sessionId)
        val localMeta = state.sessionCatalogMeta[item.sessionId]
        val localLive = localMeta?.liveState
            ?: item.liveState
            ?: if (item.sessionId == state.sessionId && state.isConnected) "live_local" else null
        val freshUpdatedAt = maxOf(item.updatedAt, localMeta?.updatedAt ?: 0L)
        item.copy(
            updatedAt = freshUpdatedAt,
            pinned = item.sessionId in state.pinnedSessionIds,
            archived = item.sessionId in state.archivedSessionIds,
            activeTurnLabel = state.activeTurns[item.sessionId]?.label ?: item.activeTurnLabel,
            liveState = localLive,
        )
    }
    val hostId = snap.selfHostId.ifBlank { state.activeHostId.ifBlank { "self" } }
    val hostName = snap.selfHostName.ifBlank { state.hostName.ifBlank { "This host" } }
    for (s in state.sessions) {
        if (s.id.isBlank() || !seenSelf.add(s.id)) continue
        overlaid.add(0, toLocalUnifiedSessionUi(state, s, hostId, hostName, activeLabel, nowSecs))
    }
    return overlaid
}

internal fun buildUnifiedDrawerSessions(
    state: RedstartUiState,
    snap: FleetSessionsSnapshotUi?,
    filters: UnifiedFilterState,
): List<UnifiedSessionUi> {
    val activeLabel = state.availableAgents.firstOrNull { it.id == state.activeAgentId }?.label
        ?: state.activeAgentId.orEmpty()
    val nowSecs = System.currentTimeMillis() / 1000L
    val base = if (snap != null) {
        overlaySnapshotWithLocalSessions(state, snap, activeLabel, nowSecs)
    } else {
        val hostId = state.activeHostId.ifBlank { "self" }
        val hostName = state.hostName.ifBlank { "This host" }
        state.sessions.map { s -> toLocalUnifiedSessionUi(state, s, hostId, hostName, activeLabel, nowSecs) }
    }
    return UnifiedMenuLogic.filterSessions(
        sessions = base,
        filters = filters,
        query = state.sessionSearchQuery,
        searchSnippets = state.searchSnippets,
        activeSessionId = state.sessionId,
        activeAgentId = state.activeAgentId,
    )
}

/**
 * Keeps the unified session drawer catalog and ordering synced off-canvas whenever the server
 * pushes catalog revisions or the active session/turn state changes, avoiding a visible reorder
 * flash after the drawer opens.
 */
@Composable
internal fun UnifiedDrawerCatalogSyncEffect(
    state: RedstartUiState,
    vm: RedstartViewModel,
    modals: RedstartModalState,
    drawerState: DrawerState,
) {
    LaunchedEffect(
        state.isConnected,
        state.activeHostId,
        state.sessionId,
        state.url,
        state.token,
        state.catalogPushRev,
        state.isGenerating,
        modals.unifiedFilters.includeArchived,
        modals.unifiedRefreshTick,
    ) {
        if (state.isConnected) {
            vm.refreshSessions()
            vm.syncActiveTurns()
            modals.refreshUnifiedSnapshot(state.url, state.token)
        }
    }
    val drawerOpening = drawerState.isOpen || drawerState.targetValue == DrawerValue.Open
    LaunchedEffect(drawerOpening, state.isConnected) {
        if (drawerOpening && state.isConnected) {
            vm.syncActiveTurns()
            modals.refreshUnifiedSnapshot(state.url, state.token)
        }
    }
}
