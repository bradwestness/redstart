package cc.westness.redstart

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Hub
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.redstart_core.CoreAgentHubNode
import uniffi.redstart_core.CoreAgentHubSnapshot

@Composable
internal fun AgentHubSheetHost(
    state: RedstartUiState,
    vm: RedstartViewModel,
    modals: RedstartModalState,
) {
    if (!modals.showAgentHubSheet) return
    val selfIdentity = resolveAgentHubSelfIdentity(state)
    AgentHubBottomSheet(
        wsUrl = state.url,
        token = state.token,
        selfIdentity = selfIdentity,
        activeSessionId = state.sessionId,
        onJumpToSession = { sessionId, agentId, cwd, hostId, hostWsUrl, hostWebUrl ->
            modals.showAgentHubSheet = false
            val isRemote = !selfIdentity.isSelfNode(hostId, hostWsUrl)
            if (isRemote && !hostId.isNullOrBlank()) {
                vm.fleet.jumpToHostSession(
                    hostId = hostId,
                    hostWsUrl = hostWsUrl.orEmpty(),
                    hostWebUrl = hostWebUrl.orEmpty(),
                    isSelf = false,
                    sessionId = sessionId,
                    agentId = agentId,
                    fallbackCwd = cwd,
                )
            } else {
                val targetAgent = agentId?.takeIf { it.isNotBlank() && it != state.activeAgentId }
                    ?.let { id -> state.availableAgents.firstOrNull { it.id == id } }
                if (targetAgent != null) {
                    vm.selectAgent(targetAgent, targetSessionId = sessionId, targetCwd = cwd)
                } else {
                    vm.selectSessionById(sessionId, fallbackCwd = cwd)
                }
            }
        },
        onDismiss = { modals.showAgentHubSheet = false },
    )
}

@Suppress("LongParameterList")
private class AgentHubSheetController(
    private val scope: kotlinx.coroutines.CoroutineScope,
    private val wsUrl: String,
    private val token: String?,
    private val selfIdentity: AgentHubSelfHostIdentity,
    private val onJumpToSession: (
        sessionId: String,
        agentId: String?,
        cwd: String?,
        hostId: String?,
        hostWsUrl: String?,
        hostWebUrl: String?,
    ) -> Unit,
    private val onDismiss: () -> Unit,
) {
    var uiState by mutableStateOf(AgentHubSheetUiState())
        private set
    var steerNodeId by mutableStateOf<String?>(null)
        private set
    var steerText by mutableStateOf("")
        private set
    private var reloadJob: Job? = null

    private fun remoteHostIdFor(node: CoreAgentHubNode): String? =
        selfIdentity.remoteHostIdFor(node)

    fun resetAndReload() {
        uiState = uiState.copy(snapshot = null, feedback = null)
        reload(uiState.filter, uiState.scope)
    }

    fun reload(
        nextFilter: AgentHubFilterTab = uiState.filter,
        nextScope: AgentHubScopeTab = uiState.scope,
    ) {
        val (nextState, seq) = uiState.startReload(nextFilter, nextScope)
        uiState = nextState
        reloadJob?.cancel()
        reloadJob = scope.launch {
            val fetched = withContext(Dispatchers.IO) {
                AgentHubApi.fetchSnapshot(wsUrl, token, nextFilter, scope = nextScope)
            }
            uiState = uiState.applyReloadResult(seq, fetched)
        }
    }

    fun dismiss() {
        reloadJob?.cancel()
        uiState = uiState.invalidatePending()
        onDismiss()
    }

    fun updateSteerText(text: String) {
        steerText = text
    }

    fun toggleSteer(nodeId: String) {
        steerNodeId = if (steerNodeId == nodeId) null else nodeId
        steerText = ""
    }

    fun jump(node: CoreAgentHubNode) {
        val sid = node.sessionId ?: return
        uiState = uiState.bumpNavEpoch().first
        onJumpToSession(sid, node.agentId, node.cwd, remoteHostIdFor(node), node.hostWsUrl, node.hostWebUrl)
    }

    fun runAction(nodeId: String, work: suspend () -> String) {
        if (nodeId in uiState.busyNodeIds) return
        uiState = uiState.markNodeBusy(nodeId)
        scope.launch {
            try {
                val msg = withContext(Dispatchers.IO) { work() }
                uiState = uiState.copy(feedback = msg)
                reload(uiState.filter, uiState.scope)
            } finally {
                uiState = uiState.clearNodeBusy(nodeId)
            }
        }
    }

    fun submitSteer(node: CoreAgentHubNode) {
        val sid = node.sessionId ?: return
        val prompt = steerText.trim()
        if (prompt.isEmpty()) return
        val remoteHost = remoteHostIdFor(node)
        runAction(node.nodeId) {
            val (ok, msg) = executeAgentHubSteer(wsUrl, token, sid, node.agentId, node.cwd, prompt, remoteHost)
            if (ok) {
                withContext(Dispatchers.Main) {
                    steerNodeId = null
                    steerText = ""
                }
            }
            msg
        }
    }

    fun forkNode(node: CoreAgentHubNode) {
        val sid = node.sessionId ?: return
        if (node.nodeId in uiState.busyNodeIds) return
        val remoteHost = remoteHostIdFor(node)
        val (nextState, epoch) = uiState.bumpNavEpoch()
        uiState = nextState.markNodeBusy(node.nodeId)
        scope.launch {
            try {
                val res = withContext(Dispatchers.IO) {
                    AgentHubApi.forkSession(wsUrl, token, sid, node.agentId, node.cwd, hostId = remoteHost)
                }
                if (uiState.navEpoch == epoch) {
                    if (res != null) {
                        onJumpToSession(res.sessionId, res.agentId, res.cwd, remoteHost, node.hostWsUrl, node.hostWebUrl)
                    } else {
                        uiState = uiState.copy(feedback = "Failed to fork session.")
                    }
                }
            } finally {
                uiState = uiState.clearNodeBusy(node.nodeId)
            }
        }
    }

    fun wakeDag(node: CoreAgentHubNode) {
        val rid = node.runId ?: return
        val remoteHost = remoteHostIdFor(node)
        runAction(node.nodeId) { executeAgentHubWakeDag(wsUrl, token, rid, remoteHost) }
    }

    fun rewindRetry(node: CoreAgentHubNode) {
        val rid = node.runId ?: return
        val remoteHost = remoteHostIdFor(node)
        runAction(node.nodeId) { executeAgentHubRewindRetry(wsUrl, token, rid, remoteHost) }
    }

    fun cancel(node: CoreAgentHubNode) {
        val remoteHost = remoteHostIdFor(node)
        runAction(node.nodeId) {
            executeAgentHubCancel(wsUrl, token, node.sessionId, node.runId, node.agentId, remoteHost)
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Suppress("LongParameterList")
@Composable
internal fun AgentHubBottomSheet(
    wsUrl: String,
    token: String?,
    selfIdentity: AgentHubSelfHostIdentity,
    activeSessionId: String?,
    onJumpToSession: (
        sessionId: String,
        agentId: String?,
        cwd: String?,
        hostId: String?,
        hostWsUrl: String?,
        hostWebUrl: String?,
    ) -> Unit,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val currentOnJump by rememberUpdatedState(onJumpToSession)
    val currentOnDismiss by rememberUpdatedState(onDismiss)
    val controller = remember(wsUrl, token, selfIdentity) {
        AgentHubSheetController(
            scope = scope,
            wsUrl = wsUrl,
            token = token,
            selfIdentity = selfIdentity,
            onJumpToSession = { sid, aid, cwd, hid, hws, hweb -> currentOnJump(sid, aid, cwd, hid, hws, hweb) },
            onDismiss = { currentOnDismiss() },
        )
    }
    val uiState = controller.uiState

    LaunchedEffect(controller) { controller.resetAndReload() }

    ModalBottomSheet(onDismissRequest = controller::dismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(bottom = 16.dp),
        ) {
            AgentHubSheetHeader(
                loading = uiState.loading,
                onRefresh = { controller.reload(uiState.filter, uiState.scope) },
                onClose = controller::dismiss,
            )
            if ((uiState.snapshot?.hostCount ?: 1u) > 1u) {
                AgentHubScopeChipRow(
                    selected = uiState.scope,
                    snapshot = uiState.snapshot,
                    onSelect = { controller.reload(uiState.filter, it) },
                )
            }
            AgentHubFilterChipRow(
                selected = uiState.filter,
                snapshot = uiState.snapshot,
                onSelect = { controller.reload(it, uiState.scope) },
            )
            AgentHubFeedbackBanner(feedback = uiState.feedback)
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            AgentHubNodeList(
                snapshot = uiState.snapshot,
                loading = uiState.loading,
                selfIdentity = selfIdentity,
                activeSessionId = activeSessionId,
                busyNodeIds = uiState.busyNodeIds,
                steerNodeId = controller.steerNodeId,
                steerText = controller.steerText,
                onSteerTextChange = controller::updateSteerText,
                onToggleSteer = controller::toggleSteer,
                onJump = controller::jump,
                onSubmitSteer = controller::submitSteer,
                onFork = controller::forkNode,
                onWakeDag = controller::wakeDag,
                onRewindRetry = controller::rewindRetry,
                onCancel = controller::cancel,
            )
        }
    }
}

@Composable
private fun AgentHubScopeChipRow(
    selected: AgentHubScopeTab,
    snapshot: CoreAgentHubSnapshot?,
    onSelect: (AgentHubScopeTab) -> Unit,
) {
    val hostRatio = snapshot?.let { "${it.reachableHosts}/${it.hostCount}" }.orEmpty()
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        AgentHubScopeTab.entries.forEach { tab ->
            FilterChip(
                selected = selected == tab,
                onClick = { onSelect(tab) },
                label = {
                    Text(
                        if (tab == AgentHubScopeTab.ALL && hostRatio.isNotEmpty()) {
                            "${tab.label} ($hostRatio)"
                        } else {
                            tab.label
                        },
                    )
                },
            )
        }
    }
}

@Composable
private fun AgentHubFilterChipRow(
    selected: AgentHubFilterTab,
    snapshot: CoreAgentHubSnapshot?,
    onSelect: (AgentHubFilterTab) -> Unit,
) {
    LazyRow(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        items(AgentHubFilterTab.entries) { tab ->
            FilterChip(
                selected = selected == tab,
                onClick = { onSelect(tab) },
                label = {
                    Text("${tab.label} (${agentHubFilterCount(snapshot, tab)})")
                },
            )
        }
    }
}

@Composable
private fun AgentHubFeedbackBanner(feedback: String?) {
    val msg = feedback ?: return
    Surface(
        color = MaterialTheme.colorScheme.secondaryContainer,
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 4.dp),
        shape = RoundedCornerShape(8.dp),
    ) {
        Text(
            text = msg,
            style = MaterialTheme.typography.bodySmall,
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
        )
    }
}

@Composable
private fun AgentHubSheetHeader(
    loading: Boolean,
    onRefresh: () -> Unit,
    onClose: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(
            imageVector = Icons.Default.Hub,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.primary,
            modifier = Modifier.size(20.dp),
        )
        Text(
            text = "Agent Hub",
            style = MaterialTheme.typography.titleMedium,
            fontWeight = FontWeight.SemiBold,
            modifier = Modifier.weight(1f),
        )
        if (loading) {
            CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
        }
        IconButton(onClick = onRefresh) {
            Icon(imageVector = Icons.Default.Refresh, contentDescription = "Refresh Agent Hub")
        }
        IconButton(onClick = onClose) {
            Icon(imageVector = Icons.Default.Close, contentDescription = "Close Agent Hub")
        }
    }
}

@Suppress("LongParameterList")
@Composable
private fun AgentHubNodeList(
    snapshot: CoreAgentHubSnapshot?,
    loading: Boolean,
    selfIdentity: AgentHubSelfHostIdentity,
    activeSessionId: String?,
    busyNodeIds: Set<String>,
    steerNodeId: String?,
    steerText: String,
    onSteerTextChange: (String) -> Unit,
    onToggleSteer: (String) -> Unit,
    onJump: (CoreAgentHubNode) -> Unit,
    onSubmitSteer: (CoreAgentHubNode) -> Unit,
    onFork: (CoreAgentHubNode) -> Unit,
    onWakeDag: (CoreAgentHubNode) -> Unit,
    onRewindRetry: (CoreAgentHubNode) -> Unit,
    onCancel: (CoreAgentHubNode) -> Unit,
) {
    val nodes = snapshot?.nodes.orEmpty()
    if (loading && nodes.isEmpty()) {
        AgentHubLoadingShimmer()
        return
    }
    if (!loading && nodes.isEmpty()) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                imageVector = Icons.Default.Hub,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(28.dp),
            )
            Text(
                text = "No matching sessions, forks, or background tasks yet.",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        return
    }
    val palette = snapshot?.palette.orEmpty()
    LazyColumn(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(max = 520.dp),
    ) {
        items(nodes, key = { it.nodeId }) { node ->
            val isSelf = selfIdentity.isSelfNode(node.hostId, node.hostWsUrl)
            AgentHubNodeRow(
                node = node,
                palette = palette,
                isCurrent = isSelf && activeSessionId != null && node.sessionId == activeSessionId,
                busy = node.nodeId in busyNodeIds,
                showSteerInput = steerNodeId == node.nodeId,
                steerText = steerText,
                onSteerTextChange = onSteerTextChange,
                onToggleSteer = { onToggleSteer(node.nodeId) },
                onJump = { onJump(node) },
                onSubmitSteer = { onSubmitSteer(node) },
                onFork = { onFork(node) },
                onWakeDag = { onWakeDag(node) },
                onRewindRetry = { onRewindRetry(node) },
                onCancel = { onCancel(node) },
            )
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f))
        }
    }
}
