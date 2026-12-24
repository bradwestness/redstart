package cc.westness.redstart

import android.net.Uri
import cc.westness.redstart.ui.theme.ChatFontPreference
import cc.westness.redstart.ui.theme.ChatTextSizePreference
import cc.westness.redstart.ui.theme.ThemePreference
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.redstart_core.PromptResourceAttachment
import uniffi.redstart_core.RedstartClient

/**
 * Owns user preferences, agent authentication ops, attachment/draft ingestion,
 * deep-link/NFC trigger confirmation, and QR/external pairing confirmation.
 */
internal class SettingsAndTriggerCoordinator(
    private val rt: ViewModelRuntime,
) {
    fun selectVoice(voiceName: String?) {
        val norm = voiceName?.trim()?.ifEmpty { null }
        rt.prefs.edit().apply { if (norm == null) remove("tts_voice_name") else putString("tts_voice_name", norm) }.apply()
        rt.state.update { it.copy(selectedVoiceName = norm) }
        rt.voice.setVoice(norm, preview = true)
        FleetMergeHelpers.pushSyncedPrefAsync(rt.scope, rt.state, "tts_voice", norm.orEmpty())
    }

    fun setSpeechRate(rate: Float) {
        val c = rate.coerceIn(0.75f, 1.75f)
        rt.prefs.edit().putFloat("tts_speech_rate", c).apply()
        rt.state.update { it.copy(speechRate = c) }
        rt.voice.setSpeechRate(c)
        FleetMergeHelpers.pushSyncedPrefAsync(rt.scope, rt.state, "tts_rate", c.toString(), debounceMs = 250L)
    }

    fun setSpeechPitch(pitch: Float) {
        val c = pitch.coerceIn(0.80f, 1.25f)
        rt.prefs.edit().putFloat("tts_speech_pitch", c).apply()
        rt.state.update { it.copy(speechPitch = c) }
        rt.voice.setSpeechPitch(c)
    }

    fun toggleVoiceReplies() {
        val next = !rt.state.value.voiceRepliesEnabled
        rt.prefs.edit().putBoolean("voice_replies_enabled", next).apply { if (!next) putBoolean("hands_free_loop", false) }.apply()
        if (!next) rt.voice.stopSpeaking()
        rt.state.update { SessionLifecycleReducers.applyToggleVoiceReplies(it, next) }
        FleetMergeHelpers.pushSyncedPrefAsync(rt.scope, rt.state, "voice_replies", next.toString())
    }

    fun setHandsFreeEnabled(enabled: Boolean) {
        rt.prefs.edit().putBoolean("hands_free_loop", enabled).apply { if (enabled) putBoolean("voice_replies_enabled", true) }.apply()
        if (!enabled) rt.voice.cancelListening()
        if (enabled) FleetMergeHelpers.pushSyncedPrefAsync(rt.scope, rt.state, "voice_replies", "true")
        rt.state.update { it.copy(handsFreeEnabled = enabled, voiceRepliesEnabled = enabled || it.voiceRepliesEnabled) }
    }

    fun updateBoolPref(
        key: String,
        enabled: Boolean,
        syncKey: String? = null,
        updater: (RedstartUiState) -> RedstartUiState,
    ) {
        rt.prefs.edit().putBoolean(key, enabled).apply()
        rt.state.update { updater(it) }
        syncKey?.let { FleetMergeHelpers.pushSyncedPrefAsync(rt.scope, rt.state, it, enabled.toString()) }
    }

    fun runAuthOp(successMsg: String, failPrefix: String, op: suspend (RedstartClient) -> Unit) {
        val activeClient = rt.client ?: return
        val myEpoch = rt.connectionEpoch.get()
        rt.scope.launch(Dispatchers.IO) {
            val err = try {
                op(activeClient)
                null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                e
            }
            if (myEpoch == rt.connectionEpoch.get()) {
                val msg = if (err == null) successMsg else "$failPrefix: ${formatRedstartError(err)}"
                rt.state.update { SessionLifecycleReducers.applyAuthResult(it, err == null, msg) }
            }
        }
    }

    fun setBusySendMode(mode: BusySendMode) {
        rt.prefs.edit().putString("busy_send_mode", mode.wireValue).apply()
        rt.hostManager.updateActiveHost { it.copy(busySendMode = mode.wireValue) }
        rt.state.update { it.copy(busySendMode = mode) }
        val snap = rt.state.value
        val url = snap.url.trim()
        if (url.isNotEmpty()) {
            val tok = snap.token
            rt.scope.launch(Dispatchers.IO) { runCatching { WorkspaceClient.saveClientState(url, tok, busySendMode = mode.wireValue) } }
            FleetMergeHelpers.pushSyncedPrefAsync(rt.scope, rt.state, "busy_send_mode", mode.wireValue)
        }
    }

    fun setAutoArchiveDays(days: Int) {
        val norm = normalizeAutoArchiveDays(days.toString())
        rt.prefs.edit().putString("auto_archive_days", norm.toString()).apply()
        rt.state.update { it.copy(autoArchiveDays = norm) }
        FleetMergeHelpers.pushSyncedPrefAsync(rt.scope, rt.state, "auto_archive_days", norm.toString())
            ?.invokeOnCompletion { rt.refreshSessionsAndWorktrees() }
    }

    fun setUnifiedMenuTab(tab: UnifiedFilterTab) {
        rt.prefs.edit().putString("unified_menu_tab", tab.wireValue).apply()
        rt.state.update { it.copy(unifiedMenuTab = tab) }
    }

    fun setThemePreference(preference: ThemePreference) {
        rt.prefs.edit().putString("theme_preference", preference.name).apply()
        rt.state.update { it.copy(themePreference = preference) }
        FleetMergeHelpers.pushSyncedPrefAsync(rt.scope, rt.state, "theme", preference.name.lowercase())
    }

    fun setChatFontPreference(preference: ChatFontPreference) {
        rt.prefs.edit().putString("chat_font_preference", preference.name).apply()
        rt.state.update { it.copy(chatFontPreference = preference) }
    }

    fun setChatTextSizePreference(preference: ChatTextSizePreference) {
        rt.prefs.edit().putString("chat_text_size_preference", preference.name).apply()
        rt.state.update { it.copy(chatTextSizePreference = preference) }
    }

    fun attachImageUri(uri: Uri, deleteCaptureAfterEncode: Boolean = false) {
        val targetHostId = rt.state.value.activeHostId
        val targetSid = rt.state.value.sessionId
        rt.scope.launch(Dispatchers.IO) {
            val encoded = try {
                ImageAttachmentEncoder.encodeFromUri(rt.application, uri)
            } finally {
                if (deleteCaptureAfterEncode) DeviceCaptureHelpers.deleteCaptureUri(rt.application, uri)
            }
            if (encoded == null) {
                rt.state.update { it.withBanner("Could not load selected image") }
            } else if (rt.state.value.activeHostId == targetHostId && rt.state.value.sessionId == targetSid) {
                rt.state.update { it.copy(pendingImages = it.pendingImages + encoded) }
            } else if (targetSid != null) {
                rt.draftStore.appendImage(targetHostId, targetSid, encoded)
            }
        }
    }

    fun applySharedText(text: String) {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return
        if ((trimmed.startsWith("https://") || trimmed.startsWith("http://")) && !trimmed.contains(" ")) {
            val resource = PromptResourceAttachment(
                uri = trimmed,
                name = trimmed.removePrefix("https://").removePrefix("http://").take(36),
                mimeType = "text/html",
                text = null,
            )
            rt.state.update { current ->
                if (current.pendingResources.any { it.uri == resource.uri }) current
                else current.copy(pendingResources = current.pendingResources + resource)
            }
        } else {
            rt.state.update { it.copy(sharedDraftText = trimmed) }
        }
    }

    fun appendDraftText(snippet: String) {
        val clean = snippet.trim()
        if (clean.isEmpty()) return
        rt.state.update { current ->
            val existing = current.sharedDraftText?.trim().orEmpty()
            val merged = if (existing.isEmpty()) clean else "$existing\n$clean"
            current.copy(sharedDraftText = merged)
        }
    }

    fun handleTriggerUri(rawUri: String) {
        val payload = DeviceCaptureHelpers.parseTriggerUri(rawUri) ?: return
        rt.state.update { it.copy(pendingTriggerConfirmation = payload) }
    }

    private fun trySwitchHostForTrigger(payload: RedstartTriggerPayload): Boolean {
        val wantedHost = payload.host?.trim()?.takeIf { it.isNotEmpty() } ?: return false
        val targetHost = HostProfileStore.resolveHostByQuery(rt.state.value.savedHosts, wantedHost)
        if (targetHost == null) {
            rt.state.update { it.withBanner("No saved host matching \"$wantedHost\"") }
            return true
        }
        if (targetHost.id == rt.state.value.activeHostId) return false
        val targetUrl = ServerUrlResolver.wsUrlForHostAndAgent(targetHost.baseUrl, payload.agent ?: targetHost.lastAgentId)
        rt.bus.connectInternal(
            HostConnectParams(
                url = targetUrl,
                cwd = payload.cwd ?: targetHost.defaultCwd,
                token = targetHost.token,
                hostName = targetHost.name,
                preferredSessionId = null,
                targetHostId = targetHost.id,
                serverHostId = targetHost.serverHostId,
            ),
        )
        payload.prompt?.let(::appendDraftText)
        rt.state.update { it.withBanner("Switched to ${targetHost.name}; prompt staged") }
        return true
    }

    fun confirmPendingTrigger() {
        val payload = rt.state.value.pendingTriggerConfirmation ?: return
        rt.state.update { it.copy(pendingTriggerConfirmation = null) }
        if (trySwitchHostForTrigger(payload)) return
        val targetAgent = payload.agent?.let { wanted ->
            rt.state.value.availableAgents.firstOrNull { it.id.equals(wanted, ignoreCase = true) }
        }
        if (targetAgent != null && !targetAgent.id.equals(rt.state.value.activeAgentId, ignoreCase = true)) {
            rt.bus.selectAgent(targetAgent)
            payload.prompt?.let(::appendDraftText)
            rt.state.update { it.withBanner("Switched to ${targetAgent.label}; prompt staged") }
            return
        }
        val targetCwd = payload.cwd?.takeIf { it != rt.state.value.cwd }
        if (targetCwd != null) {
            launchNewTriggerSessionInCwd(payload, targetCwd)
            return
        }
        payload.prompt?.let { text ->
            val cur = rt.state.value
            if (payload.autoSend && cur.isConnected && !rt.pendingConnectActions.isConnectInFlight() && cur.sessionId != null) {
                rt.bus.sendPrompt(text)
            } else {
                appendDraftText(text)
            }
        }
    }

    private fun launchNewTriggerSessionInCwd(payload: RedstartTriggerPayload, targetCwd: String) {
        if (!rt.bus.ensureConnectedOrDefer(PendingPostConnectAction.StartNewSession(targetCwd), targetCwd, null)) {
            payload.prompt?.let(::appendDraftText)
            return
        }
        val activeClient = rt.client ?: run {
            payload.prompt?.let(::appendDraftText)
            return
        }
        val snap = rt.state.value
        rt.bgIndexer.cancel()
        rt.selectSessionJob?.cancel()
        rt.silentSnapshotGate.cancelAndReset()
        val myGen = rt.selectSessionGen.incrementAndGet()
        val myEpoch = rt.connectionEpoch.get()
        rt.replayBuffer.discard()
        rt.selectSessionJob = rt.scope.launch(Dispatchers.IO) {
            val newId = runCatching {
                activeClient.newSessionWithSystemPrompt(targetCwd, rt.parsedAdditionalDirs(), rt.parsedMcpServers(), rt.currentSystemPromptAppend())
            }.onFailure { if (it is CancellationException) throw it }.getOrNull()
            if (!rt.isSelectionCurrent(myGen, myEpoch)) return@launch
            if (newId != null) {
                commitTriggerSessionAndPrompt(snap, payload, targetCwd, newId, myGen, myEpoch)
            } else {
                rt.state.update { cur -> if (rt.isSelectionCurrent(myGen, myEpoch)) cur.copy(isLoadingSession = false) else cur }
                payload.prompt?.let(::appendDraftText)
            }
        }
    }

    private suspend fun commitTriggerSessionAndPrompt(
        snap: RedstartUiState,
        payload: RedstartTriggerPayload,
        targetCwd: String,
        newId: String,
        myGen: Long,
        myEpoch: Long,
    ) {
        var committed = false
        rt.state.update { cur ->
            if (!rt.isSelectionCurrent(myGen, myEpoch)) {
                committed = false
                cur
            } else {
                committed = true
                val preserved = mergeSessionsPreservingActive(cur.sessions, cur.sessions, newId, targetCwd)
                val next = SessionHistoryReconciler.resetForFreshSession(cur, newId, targetCwd, preserved)
                rt.cachedConfigOptions(myEpoch, newId)?.let { next.copy(configOptions = it) } ?: next
            }
        }
        if (!committed) return
        rt.bus.persistConnection(snap.url, snap.hostName, targetCwd, snap.token, newId, myEpoch, snap.activeAgentId)
        rt.refreshSessionsAndWorktrees(expectedEpoch = myEpoch)
        payload.prompt?.let { text ->
            withContext(Dispatchers.Main) {
                if (!rt.isSelectionCurrent(myGen, myEpoch)) return@withContext
                if (payload.autoSend) rt.bus.sendPrompt(text) else appendDraftText(text)
            }
        }
    }

    fun handleExternalPairingUri(raw: String) {
        val req = rt.hostManager.buildExternalPairingRequest(raw) ?: return
        rt.state.update { it.copy(pendingPairingConfirmation = req) }
    }

    fun confirmPendingPairing() {
        val req = rt.state.value.pendingPairingConfirmation ?: return
        rt.state.update { it.copy(pendingPairingConfirmation = null) }
        rt.hostManager.resolveConfirmPairingConnect(req)?.let(rt.bus::connectInternal)
    }

    fun applyPairingPayload(raw: String) {
        val target = rt.hostManager.resolvePairingPayloadConnect(raw)
        if (target == null) rt.state.update { it.withBanner("Unrecognized QR code payload") }
        else rt.bus.connectInternal(target)
    }

    fun saveHostProfile(input: HostEditInput, connectAfter: Boolean = false): Boolean {
        var detachedClient: RedstartClient? = null
        val editResult = synchronized(rt.connectSetupLock) {
            rt.hostManager.saveHostEditWithResult(input, clearSearchAsync = false) {
                detachedClient = rt.teardownActiveHostEpochLocked("Host URL changed")
            }
        } ?: return false
        val saved = editResult.profile
        val shouldConnect = connectAfter || rt.state.value.url.isBlank() || rt.state.value.activeHostId == saved.id
        if (editResult.urlChangedTarget) {
            rt.draftStore.evictHost(saved.id)
            RedstartNotifications.clearHostNotifications(rt.application, saved.id)
        }
        rt.state.update { it.copy(editingHostId = null) }
        if (shouldConnect) {
            rt.bus.closeHostManager()
            rt.bus.connectInternal(
                HostConnectParams(
                    url = saved.url,
                    cwd = saved.defaultCwd,
                    token = saved.token,
                    hostName = saved.name,
                    preferredSessionId = saved.lastSessionId,
                    targetHostId = saved.id,
                    serverHostId = saved.serverHostId,
                ),
                false,
                editResult.wasActiveHost && editResult.urlChangedTarget,
                saved.id.takeIf { editResult.urlChangedTarget },
                detachedClient,
            )
        } else {
            rt.cleanupTracker.launchDetached(detachedClient, saved.id.takeIf { editResult.urlChangedTarget })
        }
        return true
    }

    fun deleteHostProfile(hostId: String) {
        rt.draftStore.evictHost(hostId)
        var wasActive = false
        var fallback: SavedHostProfile? = null
        var detachedClient: RedstartClient? = null
        synchronized(rt.connectSetupLock) {
            wasActive = rt.state.value.activeHostId == hostId
            if (wasActive) detachedClient = rt.teardownActiveHostEpochLocked("Host deleted")
            val (_, nextFallback) = rt.hostManager.deleteHost(hostId, deferActiveHostIdUpdate = wasActive)
            fallback = nextFallback
            if (wasActive && nextFallback == null) rt.state.update(rt.hostManager::applyLastHostDeleted)
        }
        RedstartNotifications.clearHostNotifications(rt.application, hostId)
        rt.cleanupTracker.launchDetached(detachedClient, null)
        if (!wasActive) return
        rt.voiceCoordinator.exitHandsFreeMode()
        rt.voiceCoordinator.stopActiveVoice()
        val nextHost = fallback
        if (nextHost != null) {
            rt.bus.connectInternal(
                HostConnectParams(
                    url = nextHost.url,
                    cwd = nextHost.defaultCwd,
                    token = nextHost.token,
                    hostName = nextHost.name,
                    preferredSessionId = nextHost.lastSessionId,
                    targetHostId = nextHost.id,
                    serverHostId = nextHost.serverHostId,
                ),
                false,
                true,
                null,
                null,
            )
        } else {
            rt.lanDiscovery.start()
        }
    }

    fun updateSessionSearch(query: String) {
        rt.state.update { it.copy(sessionSearchQuery = query) }
        rt.searchJob?.cancel()
        if (query.trim().length < 2) {
            rt.state.update { it.copy(searchSnippets = emptyMap()) }
            return
        }
        val myEpoch = rt.connectionEpoch.get()
        val snap = rt.state.value
        val reqHostId = snap.activeHostId
        val reqUrl = snap.url.trim()
        val reqToken = snap.token
        rt.searchJob = rt.scope.launch(Dispatchers.IO) {
            delay(120)
            val stale = !isActive || myEpoch != rt.connectionEpoch.get() ||
                rt.state.value.sessionSearchQuery != query || rt.state.value.activeHostId != reqHostId
            if (stale) return@launch
            val localHits = rt.searchIndex.search(query, hostId = reqHostId)
            val serverHits = if (reqUrl.isNotBlank()) WorkspaceClient.searchServerSessions(reqUrl, reqToken, query).orEmpty() else emptyMap()
            if (!isActive) return@launch
            rt.state.update { cur ->
                if (myEpoch != rt.connectionEpoch.get() || cur.activeHostId != reqHostId || cur.sessionSearchQuery != query) cur
                else cur.copy(searchSnippets = serverHits + localHits)
            }
        }
    }
}
