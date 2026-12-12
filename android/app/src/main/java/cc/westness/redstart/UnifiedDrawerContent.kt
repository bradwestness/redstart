package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.FilterList
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.LocalRedstartTokens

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

@Composable
internal fun UnifiedSearchAndFilterBar(
    searchQuery: String,
    onSearchChange: (String) -> Unit,
    filters: UnifiedFilterState,
    onFiltersChange: (UnifiedFilterState) -> Unit,
    hosts: List<FleetSessionHostUi>,
    agents: List<FleetSessionAgentUi>,
    drawerOpen: Boolean = true,
) {
    var filterOpen by remember { mutableStateOf(false) }
    var wasDrawerOpen by remember { mutableStateOf(drawerOpen) }
    val focusManager = LocalFocusManager.current
    val keyboardController = LocalSoftwareKeyboardController.current
    LaunchedEffect(drawerOpen) {
        if (wasDrawerOpen && !drawerOpen) {
            focusManager.clearFocus(force = true)
            keyboardController?.hide()
        }
        wasDrawerOpen = drawerOpen
    }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 6.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Surface(shape = RoundedCornerShape(14.dp), color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f), modifier = Modifier.fillMaxWidth()) {
            Row(modifier = Modifier.fillMaxWidth().padding(horizontal = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.Default.Search, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(18.dp))
                TextField(
                    value = searchQuery,
                    onValueChange = { if (drawerOpen) onSearchChange(it) },
                    enabled = drawerOpen,
                    singleLine = true,
                    placeholder = { Text("Search sessions, repos, hosts…", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.75f)) },
                    textStyle = MaterialTheme.typography.bodySmall,
                    colors = TextFieldDefaults.colors(
                        focusedContainerColor = Color.Transparent,
                        unfocusedContainerColor = Color.Transparent,
                        disabledContainerColor = Color.Transparent,
                        focusedIndicatorColor = Color.Transparent,
                        unfocusedIndicatorColor = Color.Transparent,
                        disabledIndicatorColor = Color.Transparent,
                    ),
                    modifier = Modifier
                        .weight(1f)
                        .focusProperties { canFocus = drawerOpen },
                )
                if (searchQuery.isNotEmpty()) {
                    IconButton(onClick = { onSearchChange("") }, enabled = drawerOpen, modifier = Modifier.size(28.dp)) {
                        Icon(Icons.Default.Close, contentDescription = "Clear search", modifier = Modifier.size(16.dp))
                    }
                }
            }
        }

        val chipColors = tonalDrawerChipColors(LocalRedstartTokens.current.tonalFill)
        Row(
            modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            FilterChip(selected = filters.tab == UnifiedFilterTab.LIVE, onClick = { onFiltersChange(filters.copy(tab = UnifiedFilterTab.LIVE)) }, label = { Text("Live") }, border = null, colors = chipColors)
            FilterChip(selected = filters.tab == UnifiedFilterTab.ALL, onClick = { onFiltersChange(filters.copy(tab = UnifiedFilterTab.ALL)) }, label = { Text("All") }, border = null, colors = chipColors)
            FilterChip(selected = filters.tab == UnifiedFilterTab.PINNED, onClick = { onFiltersChange(filters.copy(tab = UnifiedFilterTab.PINNED)) }, label = { Text("Pinned") }, border = null, colors = chipColors)
            val adv = filters.advancedCount
            FilterChip(
                selected = filterOpen || adv > 0,
                onClick = { filterOpen = !filterOpen },
                leadingIcon = { Icon(Icons.Default.FilterList, contentDescription = null, modifier = Modifier.size(16.dp)) },
                label = { Text(if (adv > 0) "Filter ($adv)" else "Filter") },
                border = null,
                colors = chipColors,
            )
        }

        if (filterOpen) {
            UnifiedFilterPopoverCard(
                filters = filters,
                onFiltersChange = onFiltersChange,
                hosts = hosts,
                agents = agents,
            )
        }
    }
}

@Composable
private fun UnifiedFilterPopoverCard(
    filters: UnifiedFilterState,
    onFiltersChange: (UnifiedFilterState) -> Unit,
    hosts: List<FleetSessionHostUi>,
    agents: List<FleetSessionAgentUi>,
) {
    val tokens = LocalRedstartTokens.current
    val chipColors = tonalDrawerChipColors(MaterialTheme.colorScheme.surface.copy(alpha = 0.65f))
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = tokens.tonalFill,
        border = BorderStroke(tokens.hairlineWidth, tokens.hairlineColor),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(10.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (hosts.size > 1) {
                Text("Host", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                Row(modifier = Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    FilterChip(selected = filters.hostId == null, onClick = { onFiltersChange(filters.copy(hostId = null)) }, label = { Text("All hosts") }, border = null, colors = chipColors)
                    hosts.forEach { host ->
                        val next = if (filters.hostId == host.hostId) null else host.hostId
                        FilterChip(selected = filters.hostId == host.hostId, onClick = { onFiltersChange(filters.copy(hostId = next)) }, label = { Text(if (host.isSelf) "${host.hostName} (this)" else host.hostName) }, border = null, colors = chipColors)
                    }
                }
            }
            if (agents.size > 1) {
                Text("Agent", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                Row(modifier = Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    FilterChip(selected = filters.agentId == null, onClick = { onFiltersChange(filters.copy(agentId = null)) }, label = { Text("All agents") }, border = null, colors = chipColors)
                    agents.forEach { agent ->
                        val next = if (filters.agentId == agent.id) null else agent.id
                        FilterChip(selected = filters.agentId == agent.id, onClick = { onFiltersChange(filters.copy(agentId = next)) }, label = { Text(agent.label) }, border = null, colors = chipColors)
                    }
                }
            }
            HorizontalDivider(thickness = tokens.hairlineWidth, color = tokens.hairlineColor)
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Switch(
                        checked = filters.includeArchived,
                        onCheckedChange = { onFiltersChange(filters.copy(includeArchived = it)) },
                    )
                    Text("Show archived", style = MaterialTheme.typography.bodySmall)
                }
                if (filters.advancedCount > 0) {
                    TextButton(onClick = {
                        onFiltersChange(filters.copy(hostId = null, agentId = null, includeArchived = false))
                    }) {
                        Text("Reset")
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
@Suppress("LongParameterList")
internal fun UnifiedSessionList(
    sessions: List<UnifiedSessionUi>,
    filters: UnifiedFilterState = UnifiedFilterState(),
    selfHostId: String? = null,
    hostErrors: List<FleetSessionHostErrorUi> = emptyList(),
    activeSessionId: String?,
    activeAgentId: String?,
    showHostTag: Boolean,
    showAgentTag: Boolean,
    searchQuery: String,
    searchSnippets: Map<String, String> = emptyMap(),
    knownSessions: List<UnifiedSessionUi> = emptyList(),
    fleetState: FleetUiState,
    worktrees: List<WorktreeInfoUi>,
    onSelect: (UnifiedSessionUi) -> Unit,
    onOpenLocalActions: (UnifiedSessionUi) -> Unit,
    onCleanupWorktree: (WorktreeInfoUi, String) -> Unit,
    onJumpRemoteHit: (FleetSearchHitUi) -> Unit,
    modifier: Modifier = Modifier,
) {
    val activeTab = filters.tab
    val hostFilteredToSelf = filters.hostId != null && filters.hostId == selfHostId
    val filteredRemoteHits = remember(fleetState.searchHits, fleetState.searchResultsQuery, searchQuery, filters, selfHostId) {
        UnifiedMenuLogic.filterDrawerRemoteSearchHits(fleetState, searchQuery, filters, selfHostId)
    }
    val showRemoteHits = activeTab == UnifiedFilterTab.ALL &&
        !hostFilteredToSelf &&
        searchQuery.trim().length >= 2 &&
        (fleetState.searchLoading || filteredRemoteHits.isNotEmpty())
    LazyColumn(modifier = modifier.fillMaxSize()) {
        if (hostErrors.isNotEmpty()) item(key = "host_errors") { UnifiedHostErrorsBanner(hostErrors) }
        if (sessions.isEmpty() && !showRemoteHits) {
            item(key = "empty_sessions") {
                Text(
                    text = UnifiedMenuLogic.emptyListMessage(searchQuery, activeTab),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                )
            }
        } else {
            val groups = UnifiedMenuLogic.partitionLiveAndRecent(sessions, activeTab)
            if (groups.showDividers) {
                item(key = "hdr_live") { UnifiedSessionGroupHeader("Live", showTopDivider = false) }
                unifiedSessionItems(groups.live, activeSessionId, activeAgentId, showHostTag, showAgentTag, searchSnippets, worktrees, onSelect, onOpenLocalActions, onCleanupWorktree)
                item(key = "hdr_recent") { UnifiedSessionGroupHeader("Recent", showTopDivider = true) }
                unifiedSessionItems(groups.recent, activeSessionId, activeAgentId, showHostTag, showAgentTag, searchSnippets, worktrees, onSelect, onOpenLocalActions, onCleanupWorktree)
            } else {
                unifiedSessionItems(sessions, activeSessionId, activeAgentId, showHostTag, showAgentTag, searchSnippets, worktrees, onSelect, onOpenLocalActions, onCleanupWorktree)
            }
            if (showRemoteHits) {
                item(key = "remote_search_hits") {
                    DrawerRemoteSearchSection(query = searchQuery, fleet = fleetState, remoteHits = filteredRemoteHits, knownSessions = knownSessions, onJumpHit = onJumpRemoteHit)
                }
            }
        }
    }
}

@Suppress("LongParameterList")
private fun LazyListScope.unifiedSessionItems(
    list: List<UnifiedSessionUi>,
    activeSessionId: String?,
    activeAgentId: String?,
    showHostTag: Boolean,
    showAgentTag: Boolean,
    searchSnippets: Map<String, String>,
    worktrees: List<WorktreeInfoUi>,
    onSelect: (UnifiedSessionUi) -> Unit,
    onOpenLocalActions: (UnifiedSessionUi) -> Unit,
    onCleanupWorktree: (WorktreeInfoUi, String) -> Unit,
) {
    items(items = list, key = { "${it.hostId}:${it.agentId}:${it.sessionId}" }) { item ->
        val selected = item.isSelf && item.sessionId == activeSessionId && (activeAgentId.isNullOrBlank() || item.agentId == activeAgentId)
        val sessionWt = remember(worktrees, item.cwd, item.isSelf) {
            if (item.isSelf) WorktreeLogic.findWorktreeForCwd(worktrees, item.cwd) else null
        }
        val snippet = if (item.isSelf) searchSnippets[item.sessionId] else null
        UnifiedSessionRow(
            item = item,
            isSelected = selected,
            showHostTag = showHostTag,
            showAgentTag = showAgentTag,
            snippet = snippet,
            worktree = sessionWt,
            onClick = { onSelect(item) },
            onOpenActions = if (item.isSelf) { { onOpenLocalActions(item) } } else { null },
            onCleanupWorktree = sessionWt?.let { wt -> { onCleanupWorktree(wt, item.sessionId) } },
        )
    }
}

@Composable
private fun UnifiedHostErrorsBanner(errors: List<FleetSessionHostErrorUi>) {
    val fg = MaterialTheme.colorScheme.onErrorContainer
    Surface(
        color = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.55f),
        shape = RoundedCornerShape(8.dp),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 4.dp),
    ) {
        Column(Modifier.padding(horizontal = 10.dp, vertical = 6.dp), Arrangement.spacedBy(3.dp)) {
            errors.forEach { err ->
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.Top) {
                    Icon(Icons.Default.Warning, null, Modifier.size(14.dp).padding(top = 2.dp), tint = fg)
                    Text(
                        text = "${err.hostName} · ${err.error}",
                        style = MaterialTheme.typography.labelSmall,
                        color = fg,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
@Suppress("LongParameterList")
private fun UnifiedSessionRow(
    item: UnifiedSessionUi,
    isSelected: Boolean,
    showHostTag: Boolean,
    showAgentTag: Boolean,
    snippet: String?,
    worktree: WorktreeInfoUi?,
    onClick: () -> Unit,
    onOpenActions: (() -> Unit)?,
    onCleanupWorktree: (() -> Unit)?,
) {
    val bg = if (isSelected) {
        MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.65f)
    } else {
        Color.Transparent
    }
    val title = UnifiedMenuLogic.formatDisplayTitle(item.title, item.cwd, item.sessionId)
    val metaLine = UnifiedMenuLogic.formatRowMetaLine(item, showHostTag, showAgentTag)

    Surface(
        color = bg,
        shape = RoundedCornerShape(10.dp),
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 8.dp, vertical = 2.dp)
            .clip(RoundedCornerShape(10.dp))
            .combinedClickable(onClick = onClick, onLongClick = onOpenActions),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = 10.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                UnifiedSessionTitleRow(title, isSelected, item.liveRank, item.pinned)
                if (metaLine.isNotEmpty()) {
                    Text(metaLine, style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace), color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                if (!snippet.isNullOrBlank()) {
                    Text(snippet, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                if (worktree != null && onCleanupWorktree != null) {
                    WorktreeSessionBadgeRow(worktree, onCleanupWorktree)
                }
            }
            if (onOpenActions != null) {
                IconButton(onClick = onOpenActions, modifier = Modifier.size(32.dp)) {
                    Icon(Icons.Default.MoreVert, contentDescription = "Session actions", tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp))
                }
            }
        }
    }
}

@Composable
private fun UnifiedSessionTitleRow(title: String, isSelected: Boolean, liveRank: Int, isPinned: Boolean) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        if (liveRank > 0) {
            val dotColor = if (liveRank >= 2) MaterialTheme.colorScheme.primary else Color(0xFF22C55E)
            Surface(shape = CircleShape, color = dotColor, modifier = Modifier.size(7.dp)) {}
        }
        Text(
            text = title,
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false),
        )
        if (isPinned) {
            Icon(Icons.Default.PushPin, contentDescription = "Pinned", tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(13.dp))
        }
    }
}

@Composable
private fun tonalDrawerChipColors(container: Color) = FilterChipDefaults.filterChipColors(
    containerColor = container,
    labelColor = MaterialTheme.colorScheme.onSurfaceVariant,
    selectedContainerColor = MaterialTheme.colorScheme.primary.copy(alpha = 0.16f),
    selectedLabelColor = MaterialTheme.colorScheme.primary,
    selectedLeadingIconColor = MaterialTheme.colorScheme.primary,
)
