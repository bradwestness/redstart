package cc.westness.redstart

import android.content.SharedPreferences
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import uniffi.redstart_core.ServerHandshakeEventInfo
import java.util.UUID

internal data class HostEditInput(
    val existingHostId: String?,
    val name: String,
    val url: String,
    val token: String,
    val defaultCwd: String,
    val additionalDirs: String,
    val mcpServersRaw: String,
    val serverHostId: String? = null,
    val tailnetDnsName: String? = null,
)

internal data class HostEditResult(
    val profile: SavedHostProfile,
    val urlChangedTarget: Boolean,
    val wasActiveHost: Boolean,
)

internal data class HostConnectParams(
    val url: String,
    val cwd: String,
    val token: String?,
    val hostName: String,
    val preferredSessionId: String? = null,
    val targetHostId: String? = null,
    val serverHostId: String? = null,
    val explicitSessionTarget: Boolean = false,
    val preserveSession: Boolean = false,
    val openEditorOnFailure: Boolean = false,
    val quietFailure: Boolean = false,
)

/**
 * Coordinates multi-host profile persistence, handshake host-identity hydration, tailnet sibling
 * discovery, and host CRUD on behalf of [RedstartViewModel].
 */
internal class HostManagerCoordinator(
    private val prefs: SharedPreferences,
    private val scope: CoroutineScope,
    private val state: MutableStateFlow<RedstartUiState>,
    private val searchIndex: SessionSearchIndex,
    private val currentEpoch: () -> Long,
) {
    private val registryLock = Any()
    private var tailnetJob: Job? = null

    fun cancelDiscovery() {
        tailnetJob?.cancel()
    }

    fun notificationHostSubText(s: RedstartUiState = state.value): String? =
        if (s.savedHosts.size > 1) s.hostName.takeIf { it.isNotBlank() } else null

    fun resolveOrCreateTargetHost(
        hosts: List<SavedHostProfile>,
        url: String,
        preferredHostId: String? = null,
        serverHostId: String? = null,
        fallbackName: String? = null,
        fallbackCwd: String? = null,
        fallbackToken: String? = null,
    ): SavedHostProfile = HostTargetResolver.resolveOrCreateTargetHost(
        hosts, url, preferredHostId, serverHostId, fallbackName, fallbackCwd, fallbackToken,
    )

    fun commitConnectStart(
        resolvedHost: SavedHostProfile,
        trimmedUrl: String,
        cwd: String,
        reqToken: String?,
        isAutoReconnect: Boolean,
        switchingTarget: Boolean,
        switchingHost: Boolean,
    ) = synchronized(registryLock) {
        val targetHosts = HostProfileStore.upsertHost(state.value.savedHosts, resolvedHost)
        HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = resolvedHost.id, hosts = targetHosts))
        state.update {
            val hydrateProfile = switchingHost || it.activeHostId != resolvedHost.id || it.url.isBlank()
            val base = SessionLifecycleReducers.applyConnectStart(
                current = it, trimmedUrl = trimmedUrl, cwd = cwd, token = reqToken,
                hostName = resolvedHost.name, isAutoReconnect = isAutoReconnect,
                switchingTarget = switchingTarget, switchingHost = switchingHost,
            )
            applyHostProjection(base, resolvedHost, targetHosts, hydrateProfile)
        }
    }

    fun persistActiveConnection(
        hostId: String,
        url: String,
        hostName: String,
        cwd: String,
        token: String?,
        sessionId: String?,
        activeAgentId: String?,
        serverHostId: String? = null,
    ): SavedHostProfile = synchronized(registryLock) {
        val cur = state.value
        val existing = HostProfileStore.findMatchingHost(
            hosts = cur.savedHosts,
            hostId = hostId,
            serverHostId = serverHostId,
            url = url,
        )
        val canonicalBase = ServerUrlResolver.canonicalHostBaseUrl(url)
        val resolvedAgent = activeAgentId ?: ServerUrlResolver.inferAgentIdFromUrl(url) ?: existing?.lastAgentId
        val nextAgentSessions = LinkedHashMap<String, String>(existing?.lastSessionsByAgent.orEmpty())
        if (!resolvedAgent.isNullOrBlank() && !sessionId.isNullOrBlank()) {
            nextAgentSessions[resolvedAgent] = sessionId
        }
        val resolvedId = existing?.id ?: hostId.ifBlank { UUID.randomUUID().toString() }
        val acceptedServerHostId = HostProfileStore.acceptNonCollidingServerHostId(
            hosts = cur.savedHosts,
            selfId = resolvedId,
            canonicalBaseUrl = canonicalBase,
            candidate = serverHostId,
        ) ?: HostProfileStore.acceptNonCollidingServerHostId(
            hosts = cur.savedHosts,
            selfId = resolvedId,
            canonicalBaseUrl = canonicalBase,
            candidate = existing?.serverHostId,
        )
        val nextRecentCwds = HostProfileStore.mergeRecentCwds(cwd, existing?.recentCwds ?: cur.recentCwds)
        val updatedProfile = (existing ?: SavedHostProfile(
            id = resolvedId,
            name = hostName,
            baseUrl = canonicalBase,
        )).copy(
            serverHostId = acceptedServerHostId,
            name = hostName.trim().ifBlank { ServerUrlResolver.defaultHostNameForUrl(canonicalBase) },
            baseUrl = canonicalBase,
            defaultCwd = cwd.trim().ifBlank { "." },
            token = token.orEmpty(),
            lastAgentId = resolvedAgent,
            lastSessionId = sessionId ?: existing?.lastSessionId,
            lastSessionsByAgent = nextAgentSessions,
            recentCwds = nextRecentCwds,
            additionalDirs = cur.additionalDirs,
            mcpServersRaw = cur.mcpServersRaw,
            pinnedSessionIds = cur.pinnedSessionIds,
            archivedSessionIds = cur.archivedSessionIds,
            busySendMode = cur.busySendMode.wireValue,
            lastConnectedAtMs = System.currentTimeMillis(),
        )
        val nextHosts = HostProfileStore.upsertHost(cur.savedHosts, updatedProfile)
        HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = updatedProfile.id, hosts = nextHosts))
        state.update {
            it.copy(
                activeHostId = updatedProfile.id,
                savedHosts = nextHosts,
                recentCwds = nextRecentCwds,
            )
        }
        updatedProfile
    }

    fun updateActiveHost(
        expectedEpoch: Long? = null,
        expectedHostId: String? = null,
        transform: (SavedHostProfile) -> SavedHostProfile,
    ): Boolean = synchronized(registryLock) {
        if (expectedEpoch != null && expectedEpoch != currentEpoch()) return false
        val cur = state.value
        val activeId = cur.activeHostId
        if (activeId.isBlank() || (expectedHostId != null && activeId != expectedHostId)) return false
        val nextHosts = HostProfileStore.updateHostById(cur.savedHosts, activeId, transform)
        HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = activeId, hosts = nextHosts))
        state.update { s ->
            if ((expectedEpoch != null && expectedEpoch != currentEpoch()) || s.activeHostId != activeId) s
            else s.copy(savedHosts = nextHosts)
        }
        true
    }

    fun updateHostMeta(
        hostId: String,
        pinned: Set<String>,
        archived: Set<String>,
        expectedEpoch: Long? = null,
    ): Unit = synchronized(registryLock) {
        if (hostId.isBlank()) return
        if (expectedEpoch != null && expectedEpoch != currentEpoch()) return
        val cur = state.value
        if (expectedEpoch != null && cur.activeHostId != hostId) return
        val nextHosts = HostProfileStore.updateHostById(cur.savedHosts, hostId) {
            it.copy(pinnedSessionIds = pinned, archivedSessionIds = archived)
        }
        HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = cur.activeHostId, hosts = nextHosts))
        state.update { it.copy(savedHosts = nextHosts) }
    }

    fun applyConnectSessionMeta(
        hostId: String,
        pinned: Set<String>,
        archived: Set<String>,
        expectedEpoch: Long,
        isSelectionCurrent: () -> Boolean,
    ): Boolean = synchronized(registryLock) {
        if (hostId.isBlank() || expectedEpoch != currentEpoch() || !isSelectionCurrent()) return false
        val cur = state.value
        if (cur.activeHostId != hostId) return false
        val nextHosts = HostProfileStore.updateHostById(cur.savedHosts, hostId) {
            it.copy(pinnedSessionIds = pinned, archivedSessionIds = archived)
        }
        HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = hostId, hosts = nextHosts))
        state.update { s ->
            if (expectedEpoch != currentEpoch() || !isSelectionCurrent() || s.activeHostId != hostId) s
            else s.copy(savedHosts = nextHosts, pinnedSessionIds = pinned, archivedSessionIds = archived)
        }
        true
    }

    fun rememberAgentSession(hostId: String, agentId: String, sessionId: String): Unit = synchronized(registryLock) {
        if (hostId.isBlank() || agentId.isBlank() || sessionId.isBlank()) return
        val cur = state.value
        val nextHosts = HostProfileStore.updateHostById(cur.savedHosts, hostId) { host ->
            host.copy(lastSessionsByAgent = host.lastSessionsByAgent + (agentId to sessionId))
        }
        HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = cur.activeHostId, hosts = nextHosts))
        state.update { it.copy(savedHosts = nextHosts) }
    }

    fun savedSessionForAgent(hostId: String, agentId: String): String? =
        state.value.savedHosts.firstOrNull { it.id == hostId }?.lastSessionsByAgent?.get(agentId)

    private fun buildHandshakeUpdatedHost(
        hosts: List<SavedHostProfile>,
        active: SavedHostProfile,
        handshake: ServerHandshakeEventInfo,
    ): SavedHostProfile? {
        val serverId = handshake.hostId?.trim()?.takeIf { it.isNotBlank() }
        val dnsName = handshake.tailnetDnsName?.trim()?.takeIf { it.isNotBlank() }
        val serverName = handshake.hostName?.trim()?.takeIf { it.isNotBlank() }
        if (serverId == null && dnsName == null && serverName == null) return null
        val acceptedServerId = HostProfileStore.acceptNonCollidingServerHostId(
            hosts = hosts,
            selfId = active.id,
            canonicalBaseUrl = active.baseUrl,
            candidate = serverId,
        )
        val nextServerId = acceptedServerId ?: active.serverHostId
        val nextName = if (active.name.equals("Redstart", ignoreCase = true) && serverName != null) {
            serverName
        } else {
            active.name
        }
        return active.copy(
            serverHostId = nextServerId,
            tailnetDnsName = dnsName ?: active.tailnetDnsName,
            name = nextName,
        ).takeIf { it != active }
    }

    fun applyHandshakeIdentity(
        expectedEpoch: Long,
        expectedHostId: String,
        handshake: ServerHandshakeEventInfo,
    ): Unit = synchronized(registryLock) {
        if (expectedEpoch != currentEpoch() || expectedHostId.isBlank()) return
        val cur = state.value
        if (cur.activeHostId != expectedHostId) return
        val active = cur.savedHosts.firstOrNull { it.id == expectedHostId } ?: return
        val updated = buildHandshakeUpdatedHost(cur.savedHosts, active, handshake) ?: return
        val nextHosts = HostProfileStore.updateHostById(cur.savedHosts, active.id) { updated }
        HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = cur.activeHostId, hosts = nextHosts))
        state.update { s ->
            if (expectedEpoch != currentEpoch() || s.activeHostId != expectedHostId) s
            else s.copy(hostName = updated.name, savedHosts = nextHosts)
        }
    }

    private fun buildEditedProfile(
        hosts: List<SavedHostProfile>,
        existing: SavedHostProfile?,
        input: HostEditInput,
        canonicalBase: String,
        urlChangedTarget: Boolean,
    ): SavedHostProfile {
        val canReuse = existing != null && !urlChangedTarget &&
            ServerUrlResolver.canReuseTokenFor(existing.baseUrl, canonicalBase)
        val resolvedId = existing?.id ?: UUID.randomUUID().toString()
        val resolvedToken = input.token.trim().ifBlank { if (canReuse) existing.token else "" }
        val rawServerId = if (urlChangedTarget) null else {
            input.serverHostId?.takeIf { it.isNotBlank() } ?: if (canReuse) existing.serverHostId else null
        }
        val acceptedServerId = HostProfileStore.acceptNonCollidingServerHostId(
            hosts = hosts,
            selfId = resolvedId,
            canonicalBaseUrl = canonicalBase,
            candidate = rawServerId,
        )
        val resolvedDns = if (urlChangedTarget) null else {
            input.tailnetDnsName?.takeIf { it.isNotBlank() } ?: if (canReuse) existing.tailnetDnsName else null
        }
        val baseProfile = if (existing != null && !urlChangedTarget) {
            existing
        } else {
            SavedHostProfile(id = resolvedId, name = input.name, baseUrl = canonicalBase)
        }
        return baseProfile.copy(
            serverHostId = acceptedServerId,
            tailnetDnsName = resolvedDns,
            name = input.name.trim().ifBlank { ServerUrlResolver.defaultHostNameForUrl(canonicalBase) },
            baseUrl = canonicalBase,
            defaultCwd = input.defaultCwd.trim().ifBlank { "." },
            token = resolvedToken,
            additionalDirs = input.additionalDirs,
            mcpServersRaw = input.mcpServersRaw,
            recentCwds = HostProfileStore.mergeRecentCwds(
                input.defaultCwd,
                if (urlChangedTarget) emptyList() else existing?.recentCwds.orEmpty(),
            ),
        )
    }

    private fun projectSavedHostEdit(
        s: RedstartUiState,
        nextActive: String,
        nextHosts: List<SavedHostProfile>,
        saved: SavedHostProfile,
        urlChangedTarget: Boolean,
    ): RedstartUiState {
        val isActive = nextActive == saved.id
        return s.copy(
            activeHostId = nextActive,
            savedHosts = nextHosts,
            hostName = if (isActive) saved.name else s.hostName,
            additionalDirs = if (isActive) saved.additionalDirs else s.additionalDirs,
            mcpServersRaw = if (isActive) saved.mcpServersRaw else s.mcpServersRaw,
            recentCwds = if (isActive) saved.recentCwds else s.recentCwds,
            pinnedSessionIds = if (isActive && urlChangedTarget) emptySet() else s.pinnedSessionIds,
            archivedSessionIds = if (isActive && urlChangedTarget) emptySet() else s.archivedSessionIds,
        )
    }

    fun saveHostEdit(input: HostEditInput): SavedHostProfile? =
        saveHostEditWithResult(input)?.profile

    fun saveHostEditWithResult(
        input: HostEditInput,
        clearSearchAsync: Boolean = true,
        onActiveTargetRepoint: (() -> Unit)? = null,
    ): HostEditResult? = synchronized(registryLock) {
        val trimmedUrl = input.url.trim()
        if (trimmedUrl.isEmpty() || ServerUrlResolver.parseValidatedWsUri(trimmedUrl) == null) {
            return null
        }
        val cur = state.value
        val canonicalBase = ServerUrlResolver.canonicalHostBaseUrl(trimmedUrl)
        val existing = input.existingHostId?.trim()?.takeIf { it.isNotEmpty() }?.let { id ->
            cur.savedHosts.firstOrNull { it.id == id }
        }
        val urlTakenByOther = cur.savedHosts.any { other ->
            other.id != existing?.id && ServerUrlResolver.isSameHostTarget(other.baseUrl, canonicalBase)
        }
        if (urlTakenByOther) return null
        val urlChangedTarget = existing != null && !ServerUrlResolver.canReuseTokenFor(existing.baseUrl, canonicalBase)
        val wasActiveHost = existing != null && cur.activeHostId == existing.id
        if (wasActiveHost && urlChangedTarget) {
            onActiveTargetRepoint?.invoke()
        }
        val saved = buildEditedProfile(cur.savedHosts, existing, input, canonicalBase, urlChangedTarget)
        if (urlChangedTarget && clearSearchAsync) {
            scope.launch(Dispatchers.IO) { searchIndex.clearHost(existing.id) }
        }
        val nextHosts = HostProfileStore.upsertHost(cur.savedHosts, saved)
        val rawNextActive = cur.activeHostId.ifBlank { saved.id }
        val nextActive = nextHosts.firstOrNull { it.id == rawNextActive }?.id
            ?: nextHosts.firstOrNull()?.id.orEmpty()
        HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = nextActive, hosts = nextHosts))
        state.update { s -> projectSavedHostEdit(s, nextActive, nextHosts, saved, urlChangedTarget) }
        HostEditResult(profile = saved, urlChangedTarget = urlChangedTarget, wasActiveHost = wasActiveHost)
    }

    /**
     * Deletes [hostId] from persisted hosts and clears its local SQLite FTS search index.
     * Returns `Pair(wasActiveHost, nextFallbackHost)`.
     */
    fun deleteHost(
        hostId: String,
        deferActiveHostIdUpdate: Boolean = false,
    ): Pair<Boolean, SavedHostProfile?> = synchronized(registryLock) {
        val cur = state.value
        val wasActive = cur.activeHostId == hostId
        val nextRegistry = HostProfileStore.removeHost(
            HostRegistryState(activeHostId = cur.activeHostId, hosts = cur.savedHosts),
            hostId,
        )
        HostProfileStore.saveRegistry(prefs, nextRegistry)
        scope.launch(Dispatchers.IO) { searchIndex.clearHost(hostId) }
        val fallback = nextRegistry.activeHost
        val nextActiveInState = if (deferActiveHostIdUpdate && wasActive && fallback != null) {
            cur.activeHostId
        } else {
            nextRegistry.activeHostId
        }
        state.update { s ->
            s.copy(
                activeHostId = nextActiveInState,
                savedHosts = nextRegistry.hosts,
                editingHostId = if (s.editingHostId == hostId) null else s.editingHostId,
            )
        }
        wasActive to fallback
    }

    fun resolveTokenForUrl(targetUrl: String): String? =
        HostTargetResolver.resolveTokenForUrl(state.value, targetUrl)

    fun resolveSettingsConnect(url: String, cwd: String, name: String?, tokenOverride: String?): HostConnectParams? =
        HostTargetResolver.resolveSettingsConnect(state.value, url, cwd, name, tokenOverride)

    fun resolveDiscoveredLanConnect(host: DiscoveredLanHost): HostConnectParams? =
        HostTargetResolver.resolveDiscoveredLanConnect(state.value, host)

    fun buildExternalPairingRequest(raw: String): PairingConfirmationRequest? =
        HostTargetResolver.buildExternalPairingRequest(state.value, raw)

    fun resolvePairingPayloadConnect(raw: String): HostConnectParams? =
        HostTargetResolver.resolvePairingPayloadConnect(state.value, raw)

    fun resolveConfirmPairingConnect(req: PairingConfirmationRequest): HostConnectParams? =
        HostTargetResolver.resolveConfirmPairingConnect(state.value, req)

    fun applyHostProjection(
        base: RedstartUiState,
        resolvedHost: SavedHostProfile,
        targetHosts: List<SavedHostProfile>,
        switchingHost: Boolean,
    ): RedstartUiState = if (switchingHost || base.activeHostId != resolvedHost.id) {
        val globalBusy = BusySendMode.fromWire(prefs.getString("busy_send_mode", null))
        base.copy(
            activeHostId = resolvedHost.id,
            savedHosts = targetHosts,
            additionalDirs = resolvedHost.additionalDirs,
            mcpServersRaw = resolvedHost.mcpServersRaw,
            recentCwds = resolvedHost.recentCwds,
            pinnedSessionIds = resolvedHost.pinnedSessionIds,
            archivedSessionIds = resolvedHost.archivedSessionIds,
            busySendMode = resolvedHost.busySendMode?.let(BusySendMode::fromWire) ?: globalBusy,
        )
    } else {
        base.copy(activeHostId = resolvedHost.id, savedHosts = targetHosts)
    }

    fun applyLastHostDeleted(current: RedstartUiState): RedstartUiState =
        SessionLifecycleReducers.applyConnectStart(
            current = current, trimmedUrl = "", cwd = ".", token = null, hostName = "Redstart",
            isAutoReconnect = false, switchingTarget = true, switchingHost = true,
        ).copy(
            activeHostId = "", connectionState = "Not connected", isLoadingSession = false,
            additionalDirs = "", mcpServersRaw = "", recentCwds = emptyList(),
            pinnedSessionIds = emptySet(), archivedSessionIds = emptySet(),
            showHostManager = false, showConnectionEditor = true,
        )

    fun refreshTailnetHosts(forceRefresh: Boolean = false) {
        val s = state.value
        val reqUrl = s.url.trim()
        val reqHostId = s.activeHostId
        if (reqUrl.isEmpty() || !s.isConnected) return
        val myEpoch = currentEpoch()
        tailnetJob?.cancel()
        state.update { it.copy(tailnetDiscoveryLoading = true) }
        tailnetJob = scope.launch(Dispatchers.IO) {
            val snap = TailnetHostsClient.fetch(reqUrl, s.token, refresh = forceRefresh)
            if (!isActive || myEpoch != currentEpoch() || state.value.activeHostId != reqHostId) return@launch
            if (snap != null) {
                val activeBase = ServerUrlResolver.canonicalHostBaseUrl(reqUrl)
                val filteredPeers = snap.discoveredPeers.filterNot { peer ->
                    ServerUrlResolver.canonicalHostBaseUrl(peer.wsUrl).equals(activeBase, ignoreCase = true)
                }
                state.update { cur ->
                    if (myEpoch != currentEpoch() || cur.activeHostId != reqHostId) cur
                    else cur.copy(tailnetDiscoveredHosts = filteredPeers, tailnetDiscoveryLoading = false)
                }
            } else {
                state.update { cur ->
                    if (myEpoch != currentEpoch() || cur.activeHostId != reqHostId) cur
                    else cur.copy(tailnetDiscoveryLoading = false)
                }
            }
        }
    }
}
