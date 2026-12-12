package cc.westness.redstart

import androidx.compose.material3.DrawerState
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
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
    ModalDrawerSheet(modifier = Modifier.suppressBehindDrivingMode(!drawerInteractive)) {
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
                modals.sessionActionsTarget = state.sessions.firstOrNull { it.id == item.sessionId }
                    ?: SessionInfo(id = item.sessionId, title = item.title, cwd = item.cwd)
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

private fun buildUnifiedDrawerSessions(
    state: RedstartUiState,
    snap: FleetSessionsSnapshotUi?,
    filters: UnifiedFilterState,
): List<UnifiedSessionUi> {
    val base = if (snap != null) {
        snap.sessions.map { item ->
            val isActiveAgentRow = item.isSelf &&
                (state.activeAgentId.isNullOrBlank() || item.agentId == state.activeAgentId)
            if (!isActiveAgentRow) {
                item
            } else {
                item.copy(
                    pinned = item.sessionId in state.pinnedSessionIds,
                    archived = item.sessionId in state.archivedSessionIds,
                    activeTurnLabel = state.activeTurns[item.sessionId]?.label ?: item.activeTurnLabel,
                )
            }
        }
    } else {
        val activeLabel = state.availableAgents.firstOrNull { it.id == state.activeAgentId }?.label
            ?: state.activeAgentId.orEmpty()
        state.sessions.map { s ->
            UnifiedSessionUi(
                hostId = state.activeHostId.ifBlank { "self" },
                hostName = state.hostName.ifBlank { "This host" },
                hostWebUrl = "",
                hostWsUrl = state.url,
                isSelf = true,
                agentId = state.activeAgentId.orEmpty(),
                agentLabel = activeLabel,
                sessionId = s.id,
                title = s.title,
                cwd = s.cwd,
                updatedAt = state.sessionCatalogMeta[s.id]?.updatedAt ?: 0L,
                pinned = s.id in state.pinnedSessionIds,
                archived = s.id in state.archivedSessionIds,
                activeTurnLabel = state.activeTurns[s.id]?.label,
                liveState = state.sessionCatalogMeta[s.id]?.liveState,
            )
        }
    }
    return UnifiedMenuLogic.filterSessions(base, filters, state.sessionSearchQuery, state.searchSnippets)
}
