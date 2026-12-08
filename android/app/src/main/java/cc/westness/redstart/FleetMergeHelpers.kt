package cc.westness.redstart

import android.content.SharedPreferences
import cc.westness.redstart.ui.theme.ThemePreference
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update

/**
 * Pure fan-out, deduplication, and LWW preference merge helpers backing [FleetCoordinator].
 */
internal object FleetMergeHelpers {
    private data class KnownHostSet(
        val urls: MutableSet<String> = LinkedHashSet(),
        val hostIds: MutableSet<String> = LinkedHashSet(),
    )

    private fun KnownHostSet.addHost(hostId: String?, wsUrl: String?, webUrl: String?) {
        hostId?.trim()?.takeIf { it.isNotEmpty() }?.let(hostIds::add)
        wsUrl?.trim()?.takeIf { it.isNotEmpty() }?.let { urls.add(canonicalHostKey(it)) }
        webUrl?.trim()?.takeIf { it.isNotEmpty() }?.let { urls.add(canonicalHostKey(it)) }
    }

    private fun KnownHostSet.matches(host: SavedHostProfile): Boolean =
        canonicalHostKey(host.baseUrl) in urls ||
            (!host.serverHostId.isNullOrBlank() && host.serverHostId in hostIds)

    private fun buildKnownInboxHosts(
        snap: RedstartUiState,
        items: Collection<FleetAttentionItemUi>,
        peers: List<FleetPeerUi>,
    ): KnownHostSet = KnownHostSet().apply {
        if (snap.url.isNotBlank()) urls.add(canonicalHostKey(snap.url))
        items.forEach { addHost(it.hostId, it.hostWsUrl, it.hostWebUrl) }
        peers.filter { it.enabled }.forEach { addHost(it.hostId, it.wsUrl, it.webUrl) }
    }

    private fun wrapExtraHostItem(host: SavedHostProfile, webUrl: String, item: AttentionItemUi): FleetAttentionItemUi =
        FleetAttentionItemUi(
            hostId = host.serverHostId?.takeIf { it.isNotBlank() } ?: host.id,
            hostName = host.name,
            hostWebUrl = webUrl,
            hostWsUrl = host.baseUrl,
            isSelf = false,
            item = item,
        )

    suspend fun fetchMergedInbox(snap: RedstartUiState): FleetInboxApiResult = coroutineScope {
        val byKey = LinkedHashMap<String, FleetAttentionItemUi>()
        var hostCount = 0
        var reachable = 0
        var serverPeers: List<FleetPeerUi>? = null

        if (snap.url.isNotBlank()) {
            val inboxDeferred = async { FleetApiClient.fetchFleetInbox(snap.url, snap.token) }
            val peersDeferred = async { FleetApiClient.fetchFleetPeers(snap.url, snap.token) }
            val serverRes = inboxDeferred.await()
            serverPeers = peersDeferred.await()
            if (serverRes != null) {
                hostCount = serverRes.hostCount
                reachable = serverRes.reachableHosts
                serverRes.items.forEach { byKey[it.compositeKey] = it }
            }
        }

        val known = buildKnownInboxHosts(snap, byKey.values, serverPeers ?: snap.fleet.trustedPeers)
        val extraHosts = snap.savedHosts.filter { h ->
            h.id != snap.activeHostId && h.baseUrl.isNotBlank() && !known.matches(h)
        }
        val extraResults = extraHosts.map { host ->
            async { host to AttentionInboxApi.fetchInbox(host.baseUrl, host.token) }
        }.awaitAll()

        extraResults.forEach { (host, inbox) ->
            hostCount += 1
            if (inbox != null) {
                reachable += 1
                val webUrl = toWebUrl(host.baseUrl)
                inbox.items.forEach { item ->
                    val wrapped = wrapExtraHostItem(host, webUrl, item)
                    byKey.putIfAbsent(wrapped.compositeKey, wrapped)
                }
            }
        }

        val sorted = byKey.values.sortedWith(
            compareBy<FleetAttentionItemUi> { it.item.priority }
                .thenByDescending { it.item.createdAtMs }
                .thenBy { it.hostName.lowercase() },
        )
        FleetInboxApiResult(
            items = sorted,
            hostCount = maxOf(hostCount, snap.savedHosts.size.coerceAtLeast(1)),
            reachableHosts = reachable.coerceAtLeast(if (snap.isConnected) 1 else 0),
        )
    }

    private suspend fun probeMissingSavedHost(
        snap: RedstartUiState,
        host: SavedHostProfile,
        checkUpdates: Boolean,
    ): FleetHostHealthUi {
        val start = System.currentTimeMillis()
        val probe = ServerSelfUpdateApi.probeHealth(host.baseUrl, host.token)
        val latency = (System.currentTimeMillis() - start).coerceAtLeast(1L)
        val online = probe is ServerHealthProbe.Reachable
        val ver = (probe as? ServerHealthProbe.Reachable)?.serverVersion
        val upd = if (online && checkUpdates) {
            (runCatching { ServerSelfUpdateApi.checkForUpdate(host.baseUrl, host.token) }.getOrNull()
                as? ServerUpdateCheckOutcome.Checked)?.result
        } else {
            null
        }
        return FleetHostHealthUi(
            peerId = host.id,
            hostId = host.serverHostId?.takeIf { it.isNotBlank() } ?: host.id,
            hostName = host.name,
            webUrl = toWebUrl(host.baseUrl),
            wsUrl = host.baseUrl,
            isSelf = host.id == snap.activeHostId,
            online = online,
            latencyMs = if (online) latency else null,
            serverVersion = ver,
            latestVersion = upd?.latestVersion,
            updateAvailable = upd?.updateAvailable == true,
            canSelfUpdate = upd?.let { it.eligible && it.assetAvailable } ?: false,
            error = if (online) null else "Host offline",
        )
    }

    suspend fun mergeSavedHostsIntoHealth(
        snap: RedstartUiState,
        serverHosts: List<FleetHostHealthUi>,
        checkUpdates: Boolean,
    ): List<FleetHostHealthUi> = coroutineScope {
        val out = ArrayList(serverHosts)
        val hasSelf = serverHosts.any { it.isSelf }
        val known = KnownHostSet().apply {
            serverHosts.forEach { addHost(it.hostId, it.wsUrl, it.webUrl) }
            if (hasSelf && snap.url.isNotBlank()) urls.add(canonicalHostKey(snap.url))
        }
        val missing = snap.savedHosts.filter { h ->
            !(hasSelf && h.id == snap.activeHostId) && h.baseUrl.isNotBlank() && !known.matches(h)
        }
        val probed = missing.map { host -> async { probeMissingSavedHost(snap, host, checkUpdates) } }.awaitAll()
        out.addAll(probed)
        out.sortedWith(
            compareByDescending<FleetHostHealthUi> { it.isSelf }
                .thenByDescending { it.online }
                .thenBy { it.hostName.lowercase() },
        )
    }

    fun mergeFederatedSearchHits(
        snap: RedstartUiState,
        remoteHits: List<FleetSearchHitUi>,
        localHits: List<LocalFleetSearchHit>,
    ): List<FleetSearchHitUi> {
        val merged = LinkedHashMap<String, FleetSearchHitUi>()
        val hostById = snap.savedHosts.associateBy { it.id }
        remoteHits.forEach { merged[it.compositeKey] = it }
        localHits.forEach { lh ->
            val saved = hostById[lh.hostId]
            val hostName = saved?.name ?: if (lh.hostId == snap.activeHostId) snap.hostName else lh.hostId
            val wsUrl = saved?.baseUrl ?: if (lh.hostId == snap.activeHostId) snap.url else ""
            val key = "${lh.hostId}:${lh.sessionId}"
            if (key !in merged) {
                merged[key] = FleetSearchHitUi(
                    hostId = lh.hostId,
                    hostName = hostName,
                    hostWebUrl = if (wsUrl.isNotBlank()) toWebUrl(wsUrl) else "",
                    hostWsUrl = wsUrl,
                    isSelf = lh.hostId == snap.activeHostId,
                    sessionId = lh.sessionId,
                    snippet = lh.snippet,
                    fromLocalIndex = true,
                )
            }
        }
        return merged.values.toList()
    }

    fun findSavedHost(
        snap: RedstartUiState,
        hostId: String,
        wsUrl: String,
        webUrl: String,
    ): SavedHostProfile? {
        val normalizedWs = toWsUrl(wsUrl)
        val normalizedWeb = toWsUrl(webUrl)
        return snap.savedHosts.firstOrNull { h ->
            h.id == hostId ||
                (!h.serverHostId.isNullOrBlank() && h.serverHostId == hostId) ||
                (normalizedWs.isNotBlank() && ServerUrlResolver.isSameHostTarget(h.baseUrl, normalizedWs)) ||
                (normalizedWeb.isNotBlank() && ServerUrlResolver.isSameHostTarget(h.baseUrl, normalizedWeb))
        }
    }

    fun toWebUrl(wsUrl: String): String = wsUrl
        .trim()
        .replaceFirst(Regex("^wss://", RegexOption.IGNORE_CASE), "https://")
        .replaceFirst(Regex("^ws://", RegexOption.IGNORE_CASE), "http://")

    fun toWsUrl(rawUrl: String): String {
        val trimmed = rawUrl.trim()
        if (trimmed.isEmpty()) return ""
        val wsSchemeUrl = trimmed
            .replaceFirst(Regex("^https://", RegexOption.IGNORE_CASE), "wss://")
            .replaceFirst(Regex("^http://", RegexOption.IGNORE_CASE), "ws://")
        val schemeIdx = wsSchemeUrl.indexOf("://")
        val pathStart = if (schemeIdx >= 0) wsSchemeUrl.indexOf('/', schemeIdx + 3) else -1
        if (pathStart < 0) return wsSchemeUrl
        val prefix = wsSchemeUrl.substring(0, pathStart)
        val rawPath = wsSchemeUrl.substring(pathStart).trimEnd('/')
        val cleanPath = when {
            rawPath.equals("/ui", ignoreCase = true) -> ""
            rawPath.endsWith("/ui", ignoreCase = true) -> rawPath.dropLast(3)
            else -> rawPath
        }
        return prefix + cleanPath
    }

    fun canonicalHostKey(url: String): String {
        val ws = toWsUrl(url)
        return runCatching { ServerUrlResolver.canonicalHostBaseUrl(ws).lowercase() }
            .getOrDefault(ws.lowercase())
    }

    suspend fun fetchMergedHealthData(
        snap: RedstartUiState,
        checkUpdates: Boolean,
    ): Pair<List<FleetHostHealthUi>, List<FleetPeerUi>> {
        val hosts = if (snap.url.isNotBlank()) {
            FleetApiClient.fetchFleetHealth(snap.url, snap.token, checkUpdates = checkUpdates).orEmpty()
        } else {
            emptyList()
        }
        val peers = if (snap.url.isNotBlank()) {
            FleetApiClient.fetchFleetPeers(snap.url, snap.token).orEmpty()
        } else {
            emptyList()
        }
        return mergeSavedHostsIntoHealth(snap, hosts, checkUpdates) to peers
    }

    suspend fun dispatchPermission(
        snap: RedstartUiState,
        entry: FleetAttentionItemUi,
        requestIdJson: String,
        optionId: String?,
        cancelled: Boolean,
    ): Boolean {
        val directHost = findSavedHost(snap, entry.hostId, entry.hostWsUrl, entry.hostWebUrl)
        return if (directHost != null && !entry.isSelf) {
            AttentionInboxApi.respondPermission(
                wsUrl = directHost.baseUrl,
                token = directHost.token,
                agentId = entry.item.agentId,
                sessionId = entry.item.sessionId,
                requestIdJson = requestIdJson,
                optionId = optionId,
                cancelled = cancelled,
            ) != AttentionActionOutcome.FAILED
        } else {
            FleetApiClient.respondFleetPermission(
                wsUrl = snap.url,
                token = snap.token,
                payload = FleetPermissionPayload(
                    hostId = entry.hostId,
                    agentId = entry.item.agentId,
                    sessionId = entry.item.sessionId,
                    requestIdJson = requestIdJson,
                    optionId = optionId,
                    cancelled = cancelled,
                ),
            ).isSuccess
        }
    }

    suspend fun dispatchElicitation(
        snap: RedstartUiState,
        entry: FleetAttentionItemUi,
        requestIdJson: String,
        action: String,
    ): Boolean {
        val directHost = findSavedHost(snap, entry.hostId, entry.hostWsUrl, entry.hostWebUrl)
        return if (directHost != null && !entry.isSelf) {
            AttentionInboxApi.respondElicitation(
                wsUrl = directHost.baseUrl,
                token = directHost.token,
                agentId = entry.item.agentId,
                sessionId = entry.item.sessionId,
                requestIdJson = requestIdJson,
                action = action,
            ) != AttentionActionOutcome.FAILED
        } else {
            FleetApiClient.respondFleetElicitation(
                wsUrl = snap.url,
                token = snap.token,
                hostId = entry.hostId,
                agentId = entry.item.agentId,
                sessionId = entry.item.sessionId,
                requestIdJson = requestIdJson,
                action = action,
            ).isSuccess
        }
    }

    suspend fun dispatchMarkRead(snap: RedstartUiState, entry: FleetAttentionItemUi) {
        val directHost = findSavedHost(snap, entry.hostId, entry.hostWsUrl, entry.hostWebUrl)
        if (directHost != null && !entry.isSelf) {
            AttentionInboxApi.markSessionRead(directHost.baseUrl, directHost.token, entry.item.sessionId)
        } else {
            FleetApiClient.markFleetRead(snap.url, snap.token, entry.hostId, entry.item.sessionId)
        }
    }

    fun formatDrivingAlert(entry: FleetAttentionItemUi): String {
        val hint = when (entry.item.kind) {
            AttentionKind.PERMISSION -> "needs approval"
            AttentionKind.ELICITATION -> "needs your input"
            AttentionKind.UNREAD_TURN -> "finished a turn"
        }
        return "On ${entry.hostName}, ${entry.item.agentLabel} $hint."
    }

    fun applySyncedPrefsToState(
        prefs: Map<String, String>,
        state: MutableStateFlow<RedstartUiState>,
        store: SharedPreferences,
        onTtsConfigChanged: (voiceName: String?, rate: Float) -> Unit,
    ) {
        if (prefs.isEmpty()) return
        val edit = store.edit()
        var ttsChanged = false
        state.update { cur ->
            var updated = cur
            prefs["theme"]?.let { t ->
                val pref = when (t.lowercase()) {
                    "light" -> ThemePreference.LIGHT
                    "dark" -> ThemePreference.DARK
                    "system" -> ThemePreference.SYSTEM
                    else -> null
                }
                if (pref != null) {
                    edit.putString("theme_preference", pref.name)
                    updated = updated.copy(themePreference = pref)
                }
            }
            prefs["enter_to_send"]?.toBooleanStrictOrNull()?.let { v ->
                edit.putBoolean("enter_to_send", v)
                updated = updated.copy(enterToSendEnabled = v)
            }
            prefs["voice_replies"]?.toBooleanStrictOrNull()?.let { v ->
                edit.putBoolean("voice_replies_enabled", v)
                updated = updated.copy(voiceRepliesEnabled = v)
            }
            prefs["concise_mode"]?.toBooleanStrictOrNull()?.let { v ->
                edit.putBoolean("concise_mode_enabled", v)
                updated = updated.copy(conciseModeEnabled = v)
            }
            prefs["ptt_auto_send"]?.toBooleanStrictOrNull()?.let { v ->
                edit.putBoolean("ptt_auto_send", v)
                updated = updated.copy(pttAutoSendEnabled = v)
            }
            prefs["tts_voice"]?.takeIf { it.isNotBlank() }?.let { v ->
                edit.putString("tts_voice_name", v)
                ttsChanged = true
                updated = updated.copy(selectedVoiceName = v)
            }
            prefs["tts_rate"]?.toFloatOrNull()?.takeIf { it in 0.5f..2.0f }?.let { r ->
                edit.putFloat("tts_speech_rate", r)
                ttsChanged = true
                updated = updated.copy(speechRate = r)
            }
            updated
        }
        edit.apply()
        if (ttsChanged) {
            val cur = state.value
            onTtsConfigChanged(cur.selectedVoiceName, cur.speechRate)
        }
    }
}
