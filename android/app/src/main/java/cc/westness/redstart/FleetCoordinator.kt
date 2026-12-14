package cc.westness.redstart

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import uniffi.redstart_core.CoreDomainSlots

/**
 * Coordinates the Android Multi-Host Fleet Command Center:
 * - Fleet-wide Needs Attention inbox & schedules
 * - Live Fleet Health grid, rolling self-update, and Wake-on-LAN with `/healthz` auto-connect
 * - Federated FTS5 search (on-device index + live remote peer queries)
 * - Peer-to-peer state sync and Hands-Free Mode fleet alerts
 */
internal class FleetCoordinator(
    private val scope: CoroutineScope,
    private val state: MutableStateFlow<RedstartUiState>,
    private val searchIndex: SessionSearchIndex,
    private val onSelectHostAndSession: (hostId: String, sessionId: String, prefillDraft: String?) -> Unit,
    private val onSelectHostProfile: (SavedHostProfile) -> Unit,
    private val onSelectAgentAndSession: (agentId: String, sessionId: String) -> Unit,
    private val onApplySyncedPrefs: (Map<String, String>) -> Unit,
    private val onSpeakHandsFreeAlert: (String) -> Unit,
    private val fetchInbox: suspend (RedstartUiState) -> FleetInboxApiResult = FleetMergeHelpers::fetchMergedInbox,
    private val fetchHealthData: suspend (RedstartUiState, Boolean) -> Pair<List<FleetHostHealthUi>, List<FleetPeerUi>> =
        FleetMergeHelpers::fetchMergedHealthData,
    private val fetchRemoteSearch: suspend (RedstartUiState, String) -> FleetSearchApiResult? =
        { snap, q -> if (snap.url.isNotBlank()) FleetApiClient.searchFleet(snap.url, snap.token, q) else null },
    private val wakePeer: suspend (RedstartUiState, String) -> Result<FleetWakeApiResult> =
        { snap, peerId -> FleetApiClient.wakeFleetPeer(snap.url, snap.token, peerId) },
    private val probeWakeHealth: suspend (String, String?) -> Boolean =
        { url, token -> ServerSelfUpdateApi.probeHealth(url, token) is ServerHealthProbe.Reachable },
    private val wakePollDelayMs: Long = 3_000L,
    private val onSelectHostAndAgentSession: (hostId: String, sessionId: String, prefillDraft: String?, agentId: String?, fallbackCwd: String?) -> Unit =
        { hid, sid, draft, _, _ -> onSelectHostAndSession(hid, sid, draft) },
    private val triggerUpdate: suspend (RedstartUiState, String?, Boolean) -> Result<FleetUpdateApiResult> =
        { snap, hid, inc -> FleetApiClient.triggerFleetUpdate(snap.url, snap.token, hid, inc) },
    private val probeSelfHealth: suspend (String, String?) -> ServerHealthProbe = ServerSelfUpdateApi::probeHealth,
    private val onReconnectAfterSelfUpdate: (RedstartUiState) -> Unit = {},
    private val updatePoller: FleetUpdatePoller = FleetUpdatePoller(),
    private val slots: CoreDomainSlots = CoreDomainSlots("fleet"),
) {
    private val handsFreePollLock = Any()
    private val wakeJobs = ConcurrentHashMap<String, Job>()
    private val announcedHandsFreeKeys = ConcurrentHashMap.newKeySet<String>()
    private var searchDebounceJob: Job? = null
    private var updatePollJob: Job? = null
    private var handsFreePollJob: Job? = null
    private var handsFreePollHostGen: Long = -1L
    private fun isHostCurrent(myHostGen: Long): Boolean = slots.isHostCurrent(myHostGen)

    private inline fun updateFleetIfCurrent(myHostGen: Long, crossinline transform: (FleetUiState) -> FleetUiState) {
        state.update { cur -> if (isHostCurrent(myHostGen)) cur.copy(fleet = transform(cur.fleet)) else cur }
    }

    private fun <T> launchSlotRefresh(
        slot: String,
        expectedHostGen: Long? = null,
        onStart: (FleetUiState) -> FleetUiState,
        fetch: suspend (RedstartUiState) -> T,
        onApply: (FleetUiState, RedstartUiState, T) -> FleetUiState,
    ) {
        val preHostGen = expectedHostGen ?: slots.hostGen()
        val snap = state.value
        val ticket = slots.beginSlot(slot, preHostGen) ?: return
        val applyIfCurrent: ((FleetUiState) -> FleetUiState) -> Unit = { fn ->
            state.update { cur ->
                if (slots.isSlotCurrent(slot, ticket.hostGen, ticket.opSeq) &&
                    cur.activeHostId == snap.activeHostId &&
                    cur.url == snap.url
                ) cur.copy(fleet = fn(cur.fleet)) else cur
            }
        }
        applyIfCurrent(onStart)
        scope.launch(Dispatchers.IO) {
            val result = fetch(snap)
            if (!slots.isSlotCurrent(slot, ticket.hostGen, ticket.opSeq)) return@launch
            applyIfCurrent { cur -> onApply(cur, snap, result) }
        }
    }

    fun open(tab: FleetTab = FleetTab.INBOX) {
        state.update { it.copy(fleet = it.fleet.copy(isOpen = true)) }
        selectTab(tab)
    }

    fun dismiss() = state.update { it.copy(fleet = it.fleet.copy(isOpen = false, feedback = null)) }

    fun selectTab(tab: FleetTab) {
        state.update { it.copy(fleet = it.fleet.copy(activeTab = tab, feedback = null)) }
        when (tab) {
            FleetTab.INBOX -> refreshInbox()
            FleetTab.HEALTH -> refreshHealth(checkUpdates = false)
            FleetTab.SCHEDULES -> refreshSchedules()
            FleetTab.SEARCH -> {
                val q = state.value.fleet.searchQuery
                if (q.trim().length >= 2) executeSearch(q)
            }
        }
    }

    fun refreshInbox() = launchSlotRefresh(
        slot = "inbox",
        onStart = { if (it.activeTab == FleetTab.INBOX) it.copy(loading = true) else it },
        fetch = fetchInbox,
        onApply = { cur, _, merged ->
            cur.copy(
                loading = if (cur.activeTab == FleetTab.INBOX) false else cur.loading,
                inboxItems = merged.items,
                inboxHostCount = merged.hostCount,
                inboxReachableHosts = merged.reachableHosts,
            )
        },
    )

    val inbox = FleetInboxActionController(::launchInboxAction)

    private fun launchInboxAction(entry: FleetAttentionItemUi, run: suspend (RedstartUiState) -> String?) {
        val snap = state.value
        val myHostGen = slots.hostGen()
        val key = entry.compositeKey
        updateFleetIfCurrent(myHostGen) { it.copy(inboxBusyKeys = it.inboxBusyKeys + key) }
        scope.launch(Dispatchers.IO) {
            val feedback = run(snap)
            if (!isHostCurrent(myHostGen)) return@launch
            updateFleetIfCurrent(myHostGen) { cur ->
                cur.copy(inboxBusyKeys = cur.inboxBusyKeys - key, feedback = feedback ?: cur.feedback)
            }
            if (isHostCurrent(myHostGen)) refreshInbox()
        }
    }

    @Suppress("LongParameterList")
    fun jumpToHostSession(
        hostId: String,
        hostWsUrl: String,
        hostWebUrl: String,
        isSelf: Boolean,
        sessionId: String,
        agentId: String? = null,
        prefillDraft: String? = null,
        fallbackCwd: String? = null,
    ): Boolean {
        dismiss()
        val snap = state.value
        if (isSelf || hostId == snap.activeHostId) {
            when {
                !agentId.isNullOrBlank() && prefillDraft == null && fallbackCwd == null ->
                    onSelectAgentAndSession(agentId, sessionId)
                !agentId.isNullOrBlank() || fallbackCwd != null ->
                    onSelectHostAndAgentSession(snap.activeHostId, sessionId, prefillDraft, agentId, fallbackCwd)
                else -> onSelectHostAndSession(snap.activeHostId, sessionId, prefillDraft)
            }
            return true
        }
        val saved = FleetMergeHelpers.findSavedHost(snap, hostId, hostWsUrl, hostWebUrl)
        if (saved != null) {
            onSelectHostAndAgentSession(saved.id, sessionId, prefillDraft, agentId, fallbackCwd)
            return true
        }
        val msg = "Save this host in Hosts to jump directly."
        state.update { it.withBanner(msg).copy(fleet = it.fleet.copy(feedback = msg)) }
        return false
    }

    fun refreshHealth(checkUpdates: Boolean = false) = launchSlotRefresh(
        slot = "health",
        onStart = { if (it.activeTab == FleetTab.HEALTH) it.copy(loading = true) else it },
        fetch = { snap -> fetchHealthData(snap, checkUpdates) },
        onApply = { cur, _, (merged, peers) ->
            cur.copy(
                loading = if (cur.activeTab == FleetTab.HEALTH) false else cur.loading,
                healthHosts = merged,
                trustedPeers = peers,
            )
        },
    )

    fun triggerHostUpdate(host: FleetHostHealthUi) = launchUpdateFlow(
        targetHostId = host.hostId,
        includeSelf = host.isSelf,
        selfHost = host.takeIf { it.isSelf },
        initialIds = setOf(host.hostId),
        startMsg = "Updating ${host.hostName}…",
    )

    fun triggerRollingUpdateAll() {
        val outdated = state.value.fleet.healthHosts.filter { it.online && it.updateAvailable }
        val selfHost = outdated.firstOrNull { it.isSelf }
        launchUpdateFlow(null, selfHost != null, selfHost, outdated.map { it.hostId }.toSet(), "Starting rolling update…")
    }

    private fun launchUpdateFlow(
        targetHostId: String?,
        includeSelf: Boolean,
        selfHost: FleetHostHealthUi?,
        initialIds: Set<String>,
        startMsg: String,
    ) {
        val snap = state.value
        val myHostGen = slots.hostGen()
        updatePollJob?.cancel()
        updateFleetIfCurrent(myHostGen) { it.copy(updatingHostIds = it.updatingHostIds + initialIds, feedback = startMsg) }
        val job = scope.launch(Dispatchers.IO) {
            updatePoller.runUpdateFlow(
                snap = snap, targetHostId = targetHostId, includeSelf = includeSelf, selfHost = selfHost,
                initialHostIds = initialIds, isActiveHost = { isHostCurrent(myHostGen) },
                triggerUpdate = triggerUpdate, probeSelfHealth = probeSelfHealth,
                fetchHealth = { fetchHealthData(snap, false) },
                updateFleet = { fn -> updateFleetIfCurrent(myHostGen, fn) },
                onSelfRecovered = { onReconnectAfterSelfUpdate(state.value); refreshHealth(checkUpdates = false) },
                onRefreshHealth = { refreshHealth(checkUpdates = false) },
            )
        }
        if (!isHostCurrent(myHostGen)) job.cancel() else updatePollJob = job
    }

    fun wakeHost(host: FleetHostHealthUi) {
        val snap = state.value
        if (snap.url.isBlank()) return
        val myHostGen = slots.hostGen()
        wakeJobs.remove(host.hostId)?.cancel()
        updateFleetIfCurrent(myHostGen) {
            it.copy(wakingHostIds = it.wakingHostIds + host.hostId, feedback = "Sending Wake-on-LAN to ${host.hostName}…")
        }
        lateinit var job: Job
        job = scope.launch(Dispatchers.IO) {
            try {
                runWakeLoop(snap, host, myHostGen)
            } finally {
                wakeJobs.remove(host.hostId, job)
            }
        }
        if (!isHostCurrent(myHostGen)) {
            job.cancel()
        } else {
            wakeJobs[host.hostId] = job
            if (!isHostCurrent(myHostGen)) {
                wakeJobs.remove(host.hostId, job)
                job.cancel()
            }
        }
    }

    private suspend fun runWakeLoop(snap: RedstartUiState, host: FleetHostHealthUi, myHostGen: Long) {
        val res = wakePeer(snap, host.peerId)
        if (!isHostCurrent(myHostGen)) return
        if (res.isFailure) {
            updateFleetIfCurrent(myHostGen) { it.copy(wakingHostIds = it.wakingHostIds - host.hostId, feedback = "Wake failed: ${res.exceptionOrNull()?.message ?: "error"}") }
            return
        }
        val via = res.getOrNull()?.relayedVia?.let { " via $it" }.orEmpty()
        updateFleetIfCurrent(myHostGen) { it.copy(feedback = "WoL sent to ${host.hostName}$via — waiting…") }
        val savedTarget = FleetMergeHelpers.findSavedHost(snap, host.hostId, host.wsUrl, host.webUrl)
        val probeUrl = savedTarget?.baseUrl ?: host.wsUrl.ifBlank { host.webUrl }
        repeat(20) {
            delay(wakePollDelayMs)
            if (!isHostCurrent(myHostGen) || !probeWakeHealth(probeUrl, savedTarget?.token)) return@repeat
            if (!isHostCurrent(myHostGen)) return
            updateFleetIfCurrent(myHostGen) { it.copy(wakingHostIds = it.wakingHostIds - host.hostId, feedback = "${host.hostName} is awake!") }
            if (savedTarget != null && isHostCurrent(myHostGen)) { dismiss(); onSelectHostProfile(savedTarget) }
            else if (isHostCurrent(myHostGen)) refreshHealth(checkUpdates = false)
            return
        }
        updateFleetIfCurrent(myHostGen) { it.copy(wakingHostIds = it.wakingHostIds - host.hostId, feedback = "${host.hostName} did not respond within 60s.") }
    }

    fun saveTrustedPeer(
        name: String,
        urlOrPairing: String,
        peerToken: String?,
        macAddress: String?,
        wolBroadcast: String?,
    ) {
        val snap = state.value; if (snap.url.isBlank()) return
        val myHostGen = slots.hostGen()
        scope.launch(Dispatchers.IO) {
            val res = FleetApiClient.saveFleetPeer(
                snap.url, snap.token, name, urlOrPairing, peerToken, macAddress, wolBroadcast,
            )
            if (!isHostCurrent(myHostGen)) return@launch
            val msg = res.fold(
                onSuccess = { p -> "Saved trusted peer '${p.name}'." },
                onFailure = { err -> "Save failed: ${err.message}" },
            )
            updateFleetIfCurrent(myHostGen) { it.copy(feedback = msg) }
            if (isHostCurrent(myHostGen)) refreshHealth(checkUpdates = false)
        }
    }

    fun deleteTrustedPeer(peerId: String) {
        val snap = state.value; if (snap.url.isBlank()) return
        val myHostGen = slots.hostGen()
        scope.launch(Dispatchers.IO) {
            val ok = FleetApiClient.deleteFleetPeer(snap.url, snap.token, peerId)
            if (!isHostCurrent(myHostGen)) return@launch
            updateFleetIfCurrent(myHostGen) {
                it.copy(feedback = if (ok) "Removed trusted peer." else "Could not remove peer.")
            }
            if (isHostCurrent(myHostGen)) refreshHealth(checkUpdates = false)
        }
    }

    fun setPeerMuted(peer: FleetPeerUi, muted: Boolean) {
        val snap = state.value; if (snap.url.isBlank()) return
        val myHostGen = slots.hostGen()
        scope.launch(Dispatchers.IO) {
            val res = FleetApiClient.saveFleetPeer(
                wsUrl = snap.url,
                token = snap.token,
                name = peer.name,
                urlOrPairing = peer.webUrl.ifBlank { peer.wsUrl },
                peerToken = null,
                macAddress = peer.macAddress,
                wolBroadcast = peer.wolBroadcast,
                enabled = !muted,
                hostId = peer.hostId,
                tailnetDnsName = peer.tailnetDnsName,
            )
            if (!isHostCurrent(myHostGen)) return@launch
            val msg = res.fold(
                onSuccess = { p -> if (muted) "Muted host '${p.name}'." else "Unmuted host '${p.name}'." },
                onFailure = { err -> "Update failed: ${err.message}" },
            )
            updateFleetIfCurrent(myHostGen) { it.copy(feedback = msg) }
            if (isHostCurrent(myHostGen)) refreshHealth(checkUpdates = false)
        }
    }

    fun refreshSchedules() = launchSlotRefresh(
        slot = "schedules",
        onStart = { if (it.activeTab == FleetTab.SCHEDULES) it.copy(loading = true) else it },
        fetch = { snap -> if (snap.url.isNotBlank()) FleetApiClient.fetchFleetSchedules(snap.url, snap.token) else null },
        onApply = { cur, _, res ->
            cur.copy(
                loading = if (cur.activeTab == FleetTab.SCHEDULES) false else cur.loading,
                schedules = res?.schedules.orEmpty(),
            )
        },
    )

    fun runSchedule(entry: FleetScheduleItemUi) {
        val snap = state.value
        val myHostGen = slots.hostGen()
        scope.launch(Dispatchers.IO) {
            val res = FleetApiClient.runFleetSchedule(snap.url, snap.token, entry.hostId, entry.task.id)
            if (!isHostCurrent(myHostGen)) return@launch
            val msg = if (res.isSuccess) "Triggered '${entry.task.name}' on ${entry.hostName}." else "Failed triggering '${entry.task.name}'."
            updateFleetIfCurrent(myHostGen) { it.copy(feedback = msg) }
        }
    }

    fun toggleSchedule(entry: FleetScheduleItemUi, enabled: Boolean) {
        val snap = state.value
        val myHostGen = slots.hostGen()
        scope.launch(Dispatchers.IO) {
            FleetApiClient.toggleFleetSchedule(snap.url, snap.token, entry.hostId, entry.task.id, enabled)
            if (isHostCurrent(myHostGen)) refreshSchedules()
        }
    }

    fun updateSearchQuery(query: String) {
        val myHostGen = slots.hostGen()
        searchDebounceJob?.cancel()
        slots.invalidateSlot("search")
        if (query.trim().length < 2) {
            updateFleetIfCurrent(myHostGen) { it.withClearedSearch(query) }
            return
        }
        updateFleetIfCurrent(myHostGen) { it.withPendingSearch(query) }
        searchDebounceJob = scope.launch {
            delay(180L)
            if (isHostCurrent(myHostGen)) executeSearch(query, expectedHostGen = myHostGen)
        }
    }

    private fun executeSearch(query: String, expectedHostGen: Long? = null) {
        val trimmed = query.trim()
        launchSlotRefresh(
            slot = "search",
            expectedHostGen = expectedHostGen,
            onStart = { cur -> cur.copy(loading = if (cur.activeTab == FleetTab.SEARCH) true else cur.loading, searchLoading = true) },
            fetch = { snap ->
                val localHits = searchIndex.searchAllHosts(query, limit = 30)
                val remote = fetchRemoteSearch(snap, query)
                FleetMergeHelpers.mergeFederatedSearchHits(snap, remote?.hits.orEmpty(), localHits) to remote?.searchedHosts
            },
            onApply = { cur, snap, (merged, searchedHosts) ->
                val hostCount = maxOf(searchedHosts ?: 0, snap.savedHosts.size.coerceAtLeast(1))
                cur.withSearchResults(trimmed, merged, hostCount)
            },
        )
    }

    fun pullSyncedPrefsAsync() {
        val snap = state.value; if (snap.url.isBlank()) return
        val myHostGen = slots.hostGen()
        scope.launch(Dispatchers.IO) {
            FleetApiClient.fetchSyncedPrefs(snap.url, snap.token)
                ?.takeIf { isHostCurrent(myHostGen) }?.let(onApplySyncedPrefs)
        }
    }

    fun syncFleetState() {
        val snap = state.value
        if (snap.url.isBlank()) return
        val myHostGen = slots.hostGen()
        updateFleetIfCurrent(myHostGen) { it.copy(syncing = true, feedback = "Syncing hosts…") }
        scope.launch(Dispatchers.IO) {
            val res = FleetApiClient.runFleetSync(snap.url, snap.token)
            if (!isHostCurrent(myHostGen)) return@launch
            val syncedPrefs = FleetApiClient.fetchSyncedPrefs(snap.url, snap.token)
            if (!isHostCurrent(myHostGen)) return@launch
            syncedPrefs?.let(onApplySyncedPrefs)
            val msg = res.fold(
                onSuccess = { s ->
                    if (s.peersSynced == 0 && s.peersFailed == 0) "Synced preferences (no other hosts configured yet)."
                    else "Synced ${s.peersSynced} host(s)${if (s.peersFailed > 0) ", ${s.peersFailed} failed" else ""}."
                },
                onFailure = { err -> "Sync failed: ${err.message}" },
            )
            updateFleetIfCurrent(myHostGen) { it.copy(syncing = false, feedback = msg) }
        }
    }

    private suspend fun pollAndSpeakHandsFreeAlerts(myGen: Long, myHostGen: Long) {
        val snap = state.value
        if (!snap.isConnected || snap.url.isBlank()) return
        val inbox = try {
            fetchInbox(snap)
        } catch (e: CancellationException) {
            throw e
        } catch (_: Throwable) {
            return
        }
        val active = { slots.isSlotCurrent("hands_free_poll", myHostGen, myGen) && state.value.isHandsFreeMode }
        if (!active()) return
        for (entry in inbox.items) {
            if (!active()) break
            if (!entry.isSelf && announcedHandsFreeKeys.add(entry.compositeKey)) {
                onSpeakHandsFreeAlert(FleetMergeHelpers.formatHandsFreeAlert(entry))
            }
        }
    }

    private fun restartHandsFreePollLocked(myHostGen: Long) {
        val ticket = slots.beginSlot("hands_free_poll", myHostGen) ?: return
        val myGen = ticket.opSeq
        handsFreePollJob?.cancel(); handsFreePollJob = null; announcedHandsFreeKeys.clear()
        handsFreePollHostGen = myHostGen
        handsFreePollJob = scope.launch(Dispatchers.IO) {
            try {
                while (isActive && slots.isSlotCurrent("hands_free_poll", myHostGen, myGen) && state.value.isHandsFreeMode) {
                    pollAndSpeakHandsFreeAlerts(myGen, myHostGen)
                    delay(20_000L)
                }
            } finally {
                if (slots.isSlotCurrent("hands_free_poll", myHostGen, myGen)) announcedHandsFreeKeys.clear()
            }
        }
    }

    fun setHandsFreeModeFleetAlertsActive(active: Boolean) = synchronized(handsFreePollLock) {
        if (active && state.value.isHandsFreeMode) restartHandsFreePollLocked(slots.hostGen())
        else { slots.invalidateSlot("hands_free_poll"); handsFreePollJob?.cancel(); handsFreePollJob = null; announcedHandsFreeKeys.clear() }
    }

    fun resumeHandsFreeModeFleetAlertsIfEligible(isStillCurrent: () -> Boolean = { true }): Unit = synchronized(handsFreePollLock) {
        if (!isStillCurrent() || !state.value.isHandsFreeMode) return
        val myHostGen = slots.hostGen()
        if (handsFreePollJob?.isActive == true && handsFreePollHostGen == myHostGen) return
        restartHandsFreePollLocked(myHostGen)
    }

    fun clear() {
        synchronized(handsFreePollLock) {
            slots.resetHost()
            handsFreePollJob?.cancel(); handsFreePollJob = null; announcedHandsFreeKeys.clear()
        }
        wakeJobs.values.forEach { it.cancel() }; wakeJobs.clear()
        updatePollJob?.cancel(); updatePollJob = null
        searchDebounceJob?.cancel(); searchDebounceJob = null; FeatureNudgeStore.resetHostPrefsSync()
        state.update { it.copy(fleet = FleetUiState()) }
    }
}
