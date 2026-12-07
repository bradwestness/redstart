package cc.westness.redstart

import android.app.Application
import android.content.Context
import android.net.Uri
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import cc.westness.redstart.ui.theme.ThemePreference
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.net.URI
import uniffi.redstart_core.AgentCapabilitiesInfo
import uniffi.redstart_core.ConfigOptionInfo
import uniffi.redstart_core.ConnectionState
import uniffi.redstart_core.McpServerConfig
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.PlanStep
import uniffi.redstart_core.PromptImageAttachment
import uniffi.redstart_core.PromptResourceAttachment
import uniffi.redstart_core.RedstartClient
import uniffi.redstart_core.RedstartEvent
import uniffi.redstart_core.RedstartEventListener
import uniffi.redstart_core.RedstartException
import uniffi.redstart_core.SessionInfo
import uniffi.redstart_core.SlashCommandInfo
import uniffi.redstart_core.evaluateInitializeCompatibility
import uniffi.redstart_core.parsePairingUri

class RedstartViewModel(application: Application) : AndroidViewModel(application) {
    private val prefs = application.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE)
    private val voice = VoiceController(application)
    private val audioRecorder = AudioClipRecorder(application)
    private val lanDiscovery = LanDiscovery(application)
    private val vpnMonitor = TailscaleVpnMonitor(application)
    private val mediaButton: MediaButtonController = MediaButtonController(application) { keyCode ->
        voiceCoordinator.handleMediaButtonKey(keyCode, mediaButton)
    }
    private val searchIndex = SessionSearchIndex(application)
    private val _state = MutableStateFlow(loadInitialState())
    val state: StateFlow<RedstartUiState> = _state.asStateFlow()

    private val clientHolder = ClientConnectionHolder()
    private val client: RedstartClient?
        get() = clientHolder.current
    private val pendingConnectActions = PendingConnectActionCoordinator()
    private val cancelledPendingQueueIds =
        java.util.Collections.newSetFromMap(java.util.concurrent.ConcurrentHashMap<String, Boolean>())
    private val nextLocalId = java.util.concurrent.atomic.AtomicLong(1L)
    private val connectionEpoch = java.util.concurrent.atomic.AtomicLong(0L)
    private val connectSetupLock = Any()
    @Volatile
    private var connectJob: Job? = null
    private val reconnectCoordinator = AutoReconnectCoordinator()
    @Volatile
    private var selectSessionJob: Job? = null
    private val silentSnapshotGate = SilentSnapshotGate()
    private val selectSessionGen = java.util.concurrent.atomic.AtomicLong(0L)
    private val turnGeneration = java.util.concurrent.atomic.AtomicLong(0L)
    private val workspaceInspector = WorkspaceInspectorCoordinator(viewModelScope, _state, prefs, connectionEpoch::get)
    private val voiceCoordinator = VoiceSessionCoordinator(
        application = application,
        scope = viewModelScope,
        state = _state,
        voice = voice,
        audioRecorder = audioRecorder,
        callbacks = VoiceSessionCallbacks(
            currentEpoch = connectionEpoch::get,
            currentSelectGen = selectSessionGen::get,
            currentTurnGen = turnGeneration::get,
            onSendPrompt = ::sendPrompt,
            onUpdateDraft = ::updateComposerDraft,
            onCancelActiveTurn = { cancelActiveTurn() },
            onResolvePermission = { reqId, opt, ans -> respondToPermission(reqId, opt, ans) },
            onResolveElicitation = { reqId, act, content -> respondToElicitation(reqId, act, content) },
        ),
    )
    private var searchJob: Job? = null
    private val bgIndexer = BackgroundSessionIndexer(viewModelScope, searchIndex)
    @Volatile
    private var suppressErrorDialog = false
    private val replayBuffer = ReplayBufferCoordinator()
    @Volatile
    private var pendingPromptAfterConnect: QueuedPrompt? = null
    internal val serverSelfUpdate = ServerSelfUpdateCoordinator(viewModelScope, { _state.value }, { fn -> _state.update(fn) }) { s -> connect(s.url, s.cwd, s.token, s.hostName, preferredSessionId = s.sessionId, isAutoReconnect = true) }
    private val promptQueueStore = PromptQueueStore()
    private val draftsBySession = java.util.concurrent.ConcurrentHashMap<String, SessionDraft>()
    @Volatile
    private var lastServiceStatus: String? = null
    @Volatile
    private var turnStartedAtMs: Long = 0L
    @Volatile
    private var turnStartUsedTokens: ULong? = null
    private val turnToolCallIds = mutableSetOf<String>()
    private val notifiedQuestionToolIds = java.util.Collections.newSetFromMap(java.util.concurrent.ConcurrentHashMap<String, Boolean>())
    private val turnThoughtChars = java.util.concurrent.atomic.AtomicInteger(0)
    private val turnOutputChars = java.util.concurrent.atomic.AtomicInteger(0)
    private val thoughtStartedAtMs = java.util.concurrent.atomic.AtomicLong(0L)
    @Volatile private var activePromptJob: Job? = null
    private val activePromptOwner = java.util.concurrent.atomic.AtomicReference<ActivePromptOwner?>(null)

    private fun hasActiveLocalPromptFor(sessionId: String?): Boolean =
        sessionId != null && activePromptJob?.let { !it.isCompleted && !it.isCancelled } == true && activePromptOwner.get()?.sessionId == sessionId

    init {
        RedstartNotifications.ensureChannels(application)
        TurnActionBridge.registerNotificationHandlers(
            owner = this,
            onCancelTurn = { settle -> cancelActiveTurn(settle) },
            onPermissionDecision = { reqId, optId, settle -> respondToPermissionById(reqId, optId, settle) },
            onQuickReply = ::handleNotificationQuickReply,
            isTurnGenerating = { val s = _state.value; s.isConnected && s.isGenerating },
        )
        val initial = _state.value
        voice.configureTts(
            voiceName = initial.selectedVoiceName,
            rate = initial.speechRate,
            pitch = initial.speechPitch,
        )
        voice.onSpeechDrained = { voiceCoordinator.onSpeechDrained() }
        viewModelScope.launch {
            voice.state.collect { v ->
                if (!v.isListening && !v.isSpeaking) mediaButton.updateState(isActive = false)
                _state.update {
                    it.copy(
                        isListening = v.isListening,
                        isPttLatched = if (!v.isListening && !it.isRecordingAudioClip) false else it.isPttLatched,
                        partialTranscript = v.partialTranscript,
                        voiceRmsDb = v.rmsDb,
                        isSpeaking = v.isSpeaking,
                        availableVoices = v.availableVoices,
                    )
                }
                voiceCoordinator.syncDrivingModeState()
            }
        }
        viewModelScope.launch {
            lanDiscovery.hosts.collect { hosts ->
                _state.update { it.copy(discoveredHosts = hosts) }
            }
        }
        viewModelScope.launch {
            var prevVpnActive = vpnMonitor.isVpnCurrentlyActive()
            _state.update { it.copy(isVpnActive = prevVpnActive) }
            vpnMonitor.vpnActive.collect { active ->
                _state.update {
                    it.copy(
                        isVpnActive = active,
                        needsTailscaleReminder = if (active) false else it.needsTailscaleReminder,
                    )
                }
                if (active && !prevVpnActive) {
                    val cur = _state.value
                    if (SessionLifecycleReducers.shouldAutoReconnect(cur, connectInFlight = false, connectJobActive = connectJob?.isActive == true)) {
                        reconnectCoordinator.cancel(resetAttempts = true)
                        connect(
                            url = cur.url,
                            cwd = cur.cwd,
                            token = cur.token,
                            hostName = cur.hostName,
                            preferredSessionId = cur.sessionId,
                            isAutoReconnect = true,
                        )
                    }
                }
                prevVpnActive = active
            }
        }
        val saved = _state.value
        val savedUrl = saved.url
        if (savedUrl.isNotBlank()) {
            val needsVpnNow = TailscaleDetector.isTailscaleUrl(savedUrl) && !vpnMonitor.isVpnCurrentlyActive()
            if (needsVpnNow) {
                _state.update {
                    it.copy(
                        connectionState = "Waiting for Tailscale",
                        needsTailscaleReminder = true,
                    )
                }
            }
            connect(
                url = savedUrl,
                cwd = saved.cwd,
                token = saved.token,
                hostName = saved.hostName,
                preferredSessionId = saved.sessionId,
                isAutoReconnect = needsVpnNow,
            )
        } else {
            lanDiscovery.start()
            _state.update { it.copy(showConnectionEditor = true) }
        }
    }

    private fun loadInitialState(): RedstartUiState =
        RedstartPrefsStore.loadInitialUiState(prefs) { mediaButton.setEnabled(it) }

    fun selectVoice(voiceName: String?) {
        prefs.edit().apply { if (voiceName.isNullOrBlank()) remove("tts_voice_name") else putString("tts_voice_name", voiceName) }.apply()
        _state.update { it.copy(selectedVoiceName = voiceName) }
        voice.setVoice(voiceName, preview = true)
    }

    fun setSpeechRate(rate: Float) {
        val c = rate.coerceIn(0.75f, 1.75f); prefs.edit().putFloat("tts_speech_rate", c).apply(); _state.update { it.copy(speechRate = c) }; voice.setSpeechRate(c)
    }

    fun setSpeechPitch(pitch: Float) {
        val c = pitch.coerceIn(0.80f, 1.25f); prefs.edit().putFloat("tts_speech_pitch", c).apply(); _state.update { it.copy(speechPitch = c) }; voice.setSpeechPitch(c)
    }

    fun previewVoice() = voice.previewVoice()

    fun toggleVoiceReplies() {
        val next = !_state.value.voiceRepliesEnabled
        prefs.edit().putBoolean("voice_replies_enabled", next).apply { if (!next) putBoolean("hands_free_loop", false) }.apply()
        if (!next) voice.stopSpeaking()
        _state.update { SessionLifecycleReducers.applyToggleVoiceReplies(it, next) }
    }

    fun setHandsFreeEnabled(enabled: Boolean) {
        prefs.edit().putBoolean("hands_free_loop", enabled).apply { if (enabled) putBoolean("voice_replies_enabled", true) }.apply()
        if (!enabled) voice.cancelListening()
        _state.update { it.copy(handsFreeEnabled = enabled, voiceRepliesEnabled = enabled || it.voiceRepliesEnabled) }
    }

    private inline fun updateBoolPref(key: String, enabled: Boolean, crossinline updater: (RedstartUiState) -> RedstartUiState) {
        prefs.edit().putBoolean(key, enabled).apply()
        _state.update { updater(it) }
    }

    fun setRawAudioPromptsEnabled(enabled: Boolean) = updateBoolPref("raw_audio_prompts", enabled) { it.copy(rawAudioPromptsEnabled = enabled) }
    fun setVolumeKeyPttEnabled(enabled: Boolean) = updateBoolPref("volume_key_ptt_enabled", enabled) { it.copy(volumeKeyPttEnabled = enabled) }
    fun setMediaButtonEnabled(enabled: Boolean) { updateBoolPref("media_button_enabled", enabled) { it.copy(mediaButtonEnabled = enabled) }; mediaButton.setEnabled(enabled) }
    fun setPttAutoSendEnabled(enabled: Boolean) = updateBoolPref("ptt_auto_send", enabled) { it.copy(pttAutoSendEnabled = enabled) }
    fun setEnterToSendEnabled(enabled: Boolean) = updateBoolPref("enter_to_send", enabled) { it.copy(enterToSendEnabled = enabled) }
    fun setConciseModeEnabled(enabled: Boolean) = updateBoolPref("concise_mode_enabled", enabled) { it.copy(conciseModeEnabled = enabled) }

    private fun currentSystemPromptAppend(): String? =
        if (_state.value.conciseModeEnabled) ElicitationStateReducers.CONCISE_MODE_SYSTEM_PROMPT else null

    fun dismissAuthPrompt() { _state.update { it.copy(pendingAuthPrompt = null) } }

    private fun runAuthOp(successMsg: String, failPrefix: String, op: suspend (RedstartClient) -> Unit) {
        val activeClient = client ?: return
        val myEpoch = connectionEpoch.get()
        viewModelScope.launch(Dispatchers.IO) {
            val err = try { op(activeClient); null } catch (e: CancellationException) { throw e } catch (e: Throwable) { e }
            if (myEpoch == connectionEpoch.get()) {
                val msg = if (err == null) successMsg else "$failPrefix: ${formatError(err)}"
                _state.update { SessionLifecycleReducers.applyAuthResult(it, err == null, msg) }
            }
        }
    }

    fun authenticateAgent(methodId: String) = runAuthOp("Authenticated ($methodId)", "Auth failed") { it.authenticate(methodId) }
    fun logoutAgent() = runAuthOp("Signed out of agent", "Sign out failed") { it.logout() }

    fun compactCurrentSession() {
        val activeClient = client ?: return
        val s = _state.value
        val sid = s.sessionId ?: return
        if (s.isGenerating || s.activeTurns.containsKey(sid) || activePromptJob?.isActive == true) {
            _state.update { it.copy(bannerMessage = "Wait for the current turn to finish before compacting.", bannerSessionId = null) }
            return
        }
        val myEpoch = connectionEpoch.get()
        _state.update { it.copy(isGenerating = true, activityLabel = "Compacting context…") }
        viewModelScope.launch(Dispatchers.IO) {
            val errMsg = try {
                activeClient.compactSession(sid); null
            } catch (e: CancellationException) { throw e } catch (e: Throwable) { "Compaction failed: ${formatError(e)}" }
            if (myEpoch == connectionEpoch.get()) {
                _state.update { SessionLifecycleReducers.applyCompactionFinished(it, sid, errMsg) }
                stopTurnServiceIfIdle()
                syncActiveTurns()
            }
        }
    }

    fun setBusySendMode(mode: BusySendMode) {
        prefs.edit().putString("busy_send_mode", mode.wireValue).apply()
        _state.update { it.copy(busySendMode = mode) }
        val snap = _state.value
        val url = snap.url.trim()
        if (url.isNotEmpty()) {
            val tok = snap.token
            viewModelScope.launch(Dispatchers.IO) {
                runCatching { WorkspaceClient.saveClientState(url, tok, busySendMode = mode.wireValue) }
            }
        }
    }

    private fun applyRemoteBusySendMode(raw: String?) {
        if (raw.isNullOrBlank()) return
        val mode = BusySendMode.fromWire(raw)
        prefs.edit().putString("busy_send_mode", mode.wireValue).apply()
        _state.update { it.copy(busySendMode = mode) }
    }

    fun toggleSpeakTurn(itemId: String, body: String) = voiceCoordinator.toggleSpeakTurn(itemId, body)

    fun stopSpeaking() = voiceCoordinator.stopSpeaking()

    private fun stopActiveVoice() = voiceCoordinator.stopActiveVoice()

    fun startPushToTalk(
        draftPrefix: String = "",
        allowRawAudio: Boolean = true,
        continuousUntilStopped: Boolean = true,
        onSent: () -> Unit = {},
    ) = voiceCoordinator.startPushToTalk(draftPrefix, allowRawAudio, continuousUntilStopped, onSent)

    fun latchPushToTalk() = voiceCoordinator.latchPushToTalk()

    fun stopPushToTalk() = voiceCoordinator.stopPushToTalk()
    fun cancelPushToTalk() = voiceCoordinator.cancelPushToTalk()
    fun enterDrivingMode(): Boolean = voiceCoordinator.enterDrivingMode()
    fun exitDrivingMode() = voiceCoordinator.exitDrivingMode()
    fun toggleDrivingModePause() = voiceCoordinator.toggleDrivingModePause()
    fun onDrivingModeTap(allowCancelTurn: Boolean) = voiceCoordinator.onDrivingModeTap(allowCancelTurn)

    override fun onCleared() {
        connectionEpoch.incrementAndGet()
        turnGeneration.incrementAndGet()
        selectSessionGen.incrementAndGet()
        val activeClient = clientHolder.markCleared()
        activePromptJob?.cancel(CancellationException("Session closed"))
        activePromptOwner.set(null)
        reconnectCoordinator.release()
        connectJob?.cancel()
        selectSessionJob?.cancel()
        silentSnapshotGate.cancelAndReset()
        workspaceInspector.cancelAll()
        searchJob?.cancel()
        cancelIdleBackgroundIndexing()
        if (TurnActionBridge.unregisterHandlers(this)) {
            stopTurnService()
        }
        if (activeClient != null) {
            kotlinx.coroutines.CoroutineScope(Dispatchers.IO).launch {
                runCatching { activeClient.disconnect() }
            }
        }
        voiceCoordinator.release()
        runCatching { searchIndex.close() }
        vpnMonitor.release()
        lanDiscovery.release()
        mediaButton.release()
        voice.release()
        super.onCleared()
    }

    private fun parsedAdditionalDirs(raw: String = _state.value.additionalDirs): List<String> =
        RedstartPrefsStore.parseAdditionalDirs(raw)

    private fun parsedMcpServers(raw: String = _state.value.mcpServersRaw): List<McpServerConfig> =
        RedstartPrefsStore.parseMcpServers(raw)

    fun updateMcpServers(raw: String) {
        prefs.edit().putString("mcp_servers", raw).apply()
        _state.update { it.copy(mcpServersRaw = raw) }
    }

    fun removePendingResource(uri: String) {
        _state.update { it.copy(pendingResources = it.pendingResources.filterNot { r -> r.uri == uri }) }
    }

    private fun extractHost(rawUrl: String): String? =
        ServerUrlResolver.normalizedOrigin(rawUrl)?.host

    private fun resolveTokenForUrl(targetUrl: String): String? {
        val snap = _state.value
        if (ServerUrlResolver.canReuseTokenFor(snap.url, targetUrl)) {
            return snap.token
        }
        return snap.savedHosts.firstOrNull {
            ServerUrlResolver.canReuseTokenFor(it.url, targetUrl)
        }?.token
    }

    fun connectFromSettings(url: String, cwd: String) {
        val trimmedUrl = url.trim()
        if (trimmedUrl.isEmpty()) return
        val snap = _state.value
        val targetHost = extractHost(trimmedUrl)
        val curHost = extractHost(snap.url)
        val sameHost = targetHost != null && curHost != null && targetHost == curHost
        val nextHostName = if (sameHost) {
            snap.hostName
        } else {
            snap.savedHosts.firstOrNull { extractHost(it.url) == targetHost }?.name
                ?: targetHost?.substringBefore('.')?.ifBlank { "Redstart" }
                ?: "Redstart"
        }
        connect(
            url = trimmedUrl,
            cwd = cwd,
            token = resolveTokenForUrl(trimmedUrl),
            hostName = nextHostName,
            preferredSessionId = if (sameHost) snap.sessionId else null,
        )
    }

    fun connectToDiscoveredHost(host: DiscoveredLanHost) {
        lanDiscovery.stop()
        val resolvedToken = if (ServerUrlResolver.normalizedOrigin(host.url)?.scheme == "wss") {
            resolveTokenForUrl(host.url)
        } else {
            null
        }
        connect(
            url = host.url,
            cwd = host.cwd ?: _state.value.cwd,
            // Never forward another server's bearer token to a LAN mDNS-discovered host.
            token = resolvedToken,
            hostName = host.name,
            preferredSessionId = null,
        )
    }

    fun updateAdditionalDirs(raw: String) {
        prefs.edit().putString("additional_dirs", raw).apply()
        _state.update { it.copy(additionalDirs = raw) }
    }

    fun attachImageUri(uri: Uri, deleteCaptureAfterEncode: Boolean = false) {
        val targetSid = _state.value.sessionId
        viewModelScope.launch(Dispatchers.IO) {
            val encoded = try {
                ImageAttachmentEncoder.encodeFromUri(getApplication(), uri)
            } finally {
                if (deleteCaptureAfterEncode) {
                    DeviceCaptureHelpers.deleteCaptureUri(getApplication(), uri)
                }
            }
            if (encoded == null) {
                _state.update { it.copy(bannerMessage = "Could not load selected image", bannerSessionId = null) }
            } else if (_state.value.sessionId == targetSid) {
                _state.update { it.copy(pendingImages = it.pendingImages + encoded) }
            } else if (targetSid != null) {
                val prev = draftFor(targetSid)
                draftsBySession[targetSid] = prev.copy(images = prev.images + encoded)
            }
        }
    }

    fun removePendingImage(id: String) {
        _state.update { it.copy(pendingImages = it.pendingImages.filterNot { img -> img.id == id }) }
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
            _state.update { current ->
                if (current.pendingResources.any { it.uri == resource.uri }) current
                else current.copy(pendingResources = current.pendingResources + resource)
            }
        } else {
            _state.update { it.copy(sharedDraftText = trimmed) }
        }
    }

    fun consumeSharedDraftText() {
        _state.update { it.copy(sharedDraftText = null) }
    }

    fun appendDraftText(snippet: String) {
        val clean = snippet.trim()
        if (clean.isEmpty()) return
        _state.update { current ->
            val existing = current.sharedDraftText?.trim().orEmpty()
            val merged = if (existing.isEmpty()) clean else "$existing\n$clean"
            current.copy(sharedDraftText = merged)
        }
    }

    fun showTransientBanner(message: String) {
        _state.update { it.copy(bannerMessage = message, bannerSessionId = null) }
    }

    fun handleTriggerUri(rawUri: String) {
        val payload = DeviceCaptureHelpers.parseTriggerUri(rawUri) ?: return
        // Require explicit user confirmation before executing any deep-link / NFC trigger
        // to prevent drive-by prompt injection from webpages or rogue NFC tags.
        _state.update { it.copy(pendingTriggerConfirmation = payload) }
    }

    fun dismissPendingTrigger() {
        _state.update { it.copy(pendingTriggerConfirmation = null) }
    }

    fun confirmPendingTrigger() {
        val payload = _state.value.pendingTriggerConfirmation ?: return
        _state.update { it.copy(pendingTriggerConfirmation = null) }

        val targetAgent = payload.agent?.let { wanted ->
            _state.value.availableAgents.firstOrNull { it.id.equals(wanted, ignoreCase = true) }
        }
        if (targetAgent != null && !targetAgent.id.equals(_state.value.activeAgentId, ignoreCase = true)) {
            selectAgent(targetAgent)
            // After switching agents the new session connects asynchronously; stage prompt in composer.
            payload.prompt?.let { appendDraftText(it) }
            _state.update { it.copy(bannerMessage = "Switched to ${targetAgent.label}; prompt staged", bannerSessionId = null) }
            return
        }

        val targetCwd = payload.cwd?.takeIf { it != _state.value.cwd }
        if (targetCwd != null) {
            if (!ensureConnectedOrDefer(PendingPostConnectAction.StartNewSession(targetCwd), targetCwd, null)) {
                payload.prompt?.let { appendDraftText(it) }
                return
            }
            val activeClient = client ?: run {
                payload.prompt?.let { appendDraftText(it) }
                return
            }
            val snap = _state.value
            cancelIdleBackgroundIndexing()
            selectSessionJob?.cancel()
            silentSnapshotGate.cancelAndReset()
            val myGen = selectSessionGen.incrementAndGet()
            val myEpoch = connectionEpoch.get()
            discardReplayBuffer()
            selectSessionJob = viewModelScope.launch(Dispatchers.IO) {
                val newId = runCatching {
                    activeClient.newSessionWithSystemPrompt(targetCwd, parsedAdditionalDirs(), parsedMcpServers(), currentSystemPromptAppend())
                }.onFailure { if (it is CancellationException) throw it }.getOrNull()
                if (!isSelectionCurrent(myGen, myEpoch)) return@launch
                if (newId != null) {
                    val sessions = runCatching { activeClient.listSessionsParsed() }
                        .onFailure { if (it is CancellationException) throw it }
                        .getOrDefault(_state.value.sessions)
                    var committed = false
                    _state.update { cur ->
                        if (!isSelectionCurrent(myGen, myEpoch)) {
                            committed = false
                            cur
                        } else {
                            committed = true
                            SessionHistoryReconciler.resetForFreshSession(cur, newId, targetCwd, sessions)
                        }
                    }
                    if (!committed) return@launch
                    persistConnection(snap.url, snap.hostName, targetCwd, snap.token, newId, myEpoch, snap.activeAgentId)
                    payload.prompt?.let { text ->
                        withContext(Dispatchers.Main) {
                            if (!isSelectionCurrent(myGen, myEpoch)) return@withContext
                            if (payload.autoSend) sendPrompt(text) else appendDraftText(text)
                        }
                    }
                } else {
                    _state.update { cur -> if (isSelectionCurrent(myGen, myEpoch)) cur.copy(isLoadingSession = false) else cur }
                    payload.prompt?.let { appendDraftText(it) }
                }
            }
            return
        }

        payload.prompt?.let { text ->
            val cur = _state.value
            if (payload.autoSend && cur.isConnected && !pendingConnectActions.isConnectInFlight() && cur.sessionId != null) {
                sendPrompt(text)
            } else {
                appendDraftText(text)
            }
        }
    }

    fun handleExternalPairingUri(raw: String) {
        val parsed = parsePairingUri(raw) ?: return
        val nextName = parsed.name?.takeIf { it.isNotBlank() } ?: "Redstart"
        val nextCwd = parsed.cwd?.takeIf { it.isNotBlank() } ?: _state.value.cwd
        _state.update {
            it.copy(
                pendingPairingConfirmation = PairingConfirmationRequest(
                    url = parsed.url,
                    name = nextName,
                    cwd = nextCwd,
                    token = parsed.token,
                ),
            )
        }
    }

    fun dismissPendingPairing() {
        _state.update { it.copy(pendingPairingConfirmation = null) }
    }

    fun confirmPendingPairing() {
        val req = _state.value.pendingPairingConfirmation ?: return
        _state.update { it.copy(pendingPairingConfirmation = null) }
        connect(
            url = req.url,
            cwd = req.cwd,
            token = req.token,
            hostName = req.name,
            preferredSessionId = null,
        )
    }

    fun requestQuickVoice() {
        _state.update { it.copy(pendingQuickVoice = true) }
    }

    fun consumeQuickVoice() {
        _state.update { it.copy(pendingQuickVoice = false) }
    }

    fun consumePhoneUrl() = _state.update { it.copy(pendingPhoneUrl = null) }
    fun consumePhoneClipboard() = _state.update { it.copy(pendingPhoneClipboard = null) }
    fun consumePhoneFile() = _state.update { it.copy(pendingPhoneFile = null) }

    private fun activeSessionTitle(): String {
        val s = _state.value
        return s.sessions
            .firstOrNull { it.id == s.sessionId }
            ?.title
            ?.takeIf { it.isNotBlank() }
            ?: s.hostName
    }

    private fun startTurnService(status: String, allowFromNotificationAction: Boolean = false) {
        if (RedstartTurnService.startOrUpdate(getApplication(), activeSessionTitle(), status, allowFromNotificationAction = allowFromNotificationAction)) {
            lastServiceStatus = status
        }
    }

    private fun updateTurnServiceStatus(status: String) {
        if (lastServiceStatus == status && RedstartTurnService.isActive()) return
        if (RedstartTurnService.updateIfRunning(getApplication(), activeSessionTitle(), status)) {
            lastServiceStatus = status
        }
    }

    private fun stopTurnService() { lastServiceStatus = null; RedstartTurnService.stop(getApplication()) }

    private fun stopTurnServiceIf(shouldStop: () -> Boolean) {
        if (RedstartTurnService.stopIf(getApplication(), shouldStop)) lastServiceStatus = null
    }

    private fun stopTurnServiceIfIdle() = stopTurnServiceIf {
        val s = _state.value; !s.isConnected || (!s.isGenerating && !NotificationQuickReply.hasActiveBackgroundReplies())
    }

    fun reconnectNow() {
        val s = _state.value
        if (s.url.isBlank()) return
        reconnectCoordinator.cancel(resetAttempts = true)
        connect(
            url = s.url,
            cwd = s.cwd,
            token = s.token,
            hostName = s.hostName,
            preferredSessionId = s.sessionId,
            isAutoReconnect = false,
        )
    }

    fun onAppForegrounded() {
        val vpnNow = vpnMonitor.isVpnCurrentlyActive()
        _state.update {
            it.copy(
                isVpnActive = vpnNow,
                needsTailscaleReminder = if (vpnNow) false else it.needsTailscaleReminder,
            )
        }
        voiceCoordinator.onAppLifecycleChanged(paused = false)
        val s = _state.value
        if (s.showConnectionEditor) lanDiscovery.start()
        stopTurnServiceIf { val cur = _state.value; !cur.isGenerating && !NotificationQuickReply.hasActiveBackgroundReplies() }
        s.sessionId?.let { activeSid ->
            RedstartNotifications.clearSessionNotification(getApplication(), activeSid)
            _state.update { SessionHistoryReconciler.clearSessionAttention(it, activeSid) }
        }
        if (SessionLifecycleReducers.shouldAutoReconnect(s, pendingConnectActions.isConnectInFlight(), connectJob?.isActive == true)) {
            reconnectCoordinator.cancel(resetAttempts = true)
            connect(
                url = s.url,
                cwd = s.cwd,
                token = s.token,
                hostName = s.hostName,
                preferredSessionId = s.sessionId,
                isAutoReconnect = true,
            )
        } else if (s.url.isNotBlank() && s.isConnected && !pendingConnectActions.isConnectInFlight()) {
            syncActiveTurns()
            refreshCurrentSessionSnapshotSilently()
            voiceCoordinator.resumeDrivingModeListeningIfEligible()
        }
    }

    fun syncActiveTurns() {
        val s = _state.value
        val reqUrl = s.url.trim()
        if (reqUrl.isEmpty()) return
        val myEpoch = connectionEpoch.get()
        viewModelScope.launch(Dispatchers.IO) {
            val turns = WorkspaceClient.fetchActiveTurns(reqUrl, s.token) ?: return@launch
            if (myEpoch != connectionEpoch.get() || _state.value.url.trim() != reqUrl) return@launch
            val turnMap = turns.associateBy { it.sessionId }
            var shouldCatchUp = false
            var wasGenerating = false
            _state.update { cur ->
                wasGenerating = cur.isGenerating
                val res = SessionForegroundSync.applyActiveTurnsResult(cur, turnMap, hasActiveLocalPromptFor(cur.sessionId))
                shouldCatchUp = res.shouldSilentCatchUp
                res.state
            }
            voiceCoordinator.onSyncedActiveTurnState(wasGenerating, _state.value.isGenerating)
            stopTurnServiceIfIdle()
            if (shouldCatchUp) refreshCurrentSessionSnapshotSilently()
        }
    }

    private fun refreshCurrentSessionSnapshotSilently() {
        val s = _state.value
        val reqUrl = s.url.trim()
        val sid = s.sessionId?.trim().orEmpty()
        if (reqUrl.isEmpty() || sid.isEmpty() || s.isLoadingSession) return
        val myEpoch = connectionEpoch.get()
        silentSnapshotGate.trigger { onFinally ->
            viewModelScope.launch(Dispatchers.IO) {
                try {
                    val preFetchPending = SessionForegroundSync.unresolvedInteractiveKeys(_state.value.items)
                    val snap = SessionHostApi.fetchSnapshot(reqUrl, s.token, sid, s.activeAgentId) ?: return@launch
                    if (myEpoch != connectionEpoch.get() || _state.value.sessionId != sid) return@launch
                    var wasGenerating = false
                    _state.update { cur ->
                        wasGenerating = cur.isGenerating
                        SessionForegroundSync.applySilentSnapshot(cur, snap, hasActiveLocalPromptFor(cur.sessionId), preFetchPending)
                    }
                    voiceCoordinator.onSyncedActiveTurnState(wasGenerating, _state.value.isGenerating)
                    stopTurnServiceIfIdle()
                    searchIndex.indexSession(sid, _state.value.items)
                } finally {
                    if (onFinally()) refreshCurrentSessionSnapshotSilently()
                }
            }
        }
    }

    fun onAppPausing() {
        voiceCoordinator.onAppLifecycleChanged(paused = true, backgrounded = false)
        val s = _state.value
        if (s.isConnected && (s.isGenerating || NotificationQuickReply.hasActiveBackgroundReplies())) {
            val status = if (s.isGenerating) (s.activityLabel ?: "Thinking…") else "Thinking…"
            if (RedstartTurnService.startOrUpdate(getApplication(), activeSessionTitle(), status, showStopAction = s.isGenerating)) lastServiceStatus = status
        }
    }

    fun onAppBackgrounded() {
        lanDiscovery.stop()
        voiceCoordinator.onAppLifecycleChanged(paused = true, backgrounded = true)
        stopTurnServiceIfIdle()
    }

    private fun ensureConnectedOrDefer(
        action: PendingPostConnectAction,
        connectCwd: String = _state.value.cwd,
        preferredSessionId: String? = _state.value.sessionId,
    ): Boolean {
        val cur = _state.value
        val canRunNow = client != null && cur.isConnected
        return when (pendingConnectActions.deferOrRunIfConnected(canRunNow, action)) {
            PostConnectDispatch.RUN_NOW -> true
            PostConnectDispatch.DEFERRED_TO_CONNECT -> false
            PostConnectDispatch.START_CONNECT -> {
                if (cur.url.isNotBlank()) {
                    reconnectCoordinator.cancel(resetAttempts = true)
                    connect(
                        url = cur.url,
                        cwd = connectCwd,
                        token = cur.token,
                        hostName = cur.hostName,
                        preferredSessionId = preferredSessionId,
                        isAutoReconnect = false,
                    )
                }
                false
            }
        }
    }

    fun selectSessionById(sessionId: String, prefillDraft: String? = null) {
        if (sessionId.isBlank()) return
        if (!prefillDraft.isNullOrBlank()) {
            NotificationQuickReply.stageFallbackDraft(draftsBySession, _state, sessionId, prefillDraft)
        }
        RedstartNotifications.clearSessionNotification(getApplication(), sessionId)
        _state.update { SessionHistoryReconciler.clearSessionAttention(it, sessionId) }
        val cur = _state.value
        if (!ensureConnectedOrDefer(PendingPostConnectAction.SelectSession(sessionId), cur.cwd, sessionId)) {
            return
        }
        if (cur.sessionId == sessionId) return
        val existing = cur.sessions.firstOrNull { it.id == sessionId }
        if (existing != null) {
            selectSession(existing)
        } else {
            selectSession(SessionInfo(id = sessionId, title = null, cwd = cur.cwd))
        }
    }

    private fun sessionTitleFor(sessionId: String): String {
        val found = _state.value.sessions.firstOrNull { it.id == sessionId }?.title?.takeIf { it.isNotBlank() }
        return found ?: _state.value.hostName.ifBlank { "Redstart" }
    }

    private fun scheduleAutoReconnect() {
        reconnectCoordinator.schedule(
            scope = viewModelScope,
            canSchedule = { _state.value.url.isNotBlank() && _state.value.serverHandshake?.isHardIncompatible() != true },
            canFire = {
                val cur = _state.value
                !cur.isConnected && cur.url.isNotBlank() && cur.serverHandshake?.isHardIncompatible() != true && connectJob?.isActive != true
            },
            onTrigger = {
                val cur = _state.value
                connect(
                    url = cur.url,
                    cwd = cur.cwd,
                    token = cur.token,
                    hostName = cur.hostName,
                    preferredSessionId = cur.sessionId,
                    isAutoReconnect = true,
                )
            },
        )
    }

    private fun persistConnection(
        url: String,
        hostName: String,
        cwd: String,
        token: String?,
        sessionId: String?,
        expectedEpoch: Long,
        activeAgentId: String? = null,
        syncRemoteState: Boolean = true,
    ) {
        val resolvedAgentId = activeAgentId ?: ServerUrlResolver.inferAgentIdFromUrl(url)
        val persisted = synchronized(connectSetupLock) {
            if (expectedEpoch != connectionEpoch.get() || clientHolder.isCleared) return
            val nextHosts = upsertHostProfile(
                HostProfile(name = hostName, url = url, cwd = cwd, token = token),
            )
            val nextCwds = recordRecentCwd(cwd)
            prefs.edit().apply {
                putString("url", url)
                putString("host_name", hostName)
                putString("cwd", cwd)
                TokenCipher.writeEncrypted(this, "token", token)
                putString("session_id", sessionId)
                if (resolvedAgentId != null && !sessionId.isNullOrBlank()) {
                    putString("session_id_$resolvedAgentId", sessionId)
                }
            }.apply()
            nextHosts to nextCwds
        }
        val (nextHosts, nextCwds) = persisted
        _state.update {
            if (expectedEpoch == connectionEpoch.get()) it.copy(savedHosts = nextHosts, recentCwds = nextCwds) else it
        }
        if (syncRemoteState && url.isNotBlank() && !sessionId.isNullOrBlank()) {
            viewModelScope.launch(Dispatchers.IO) {
                if (expectedEpoch != connectionEpoch.get()) return@launch
                WorkspaceClient.saveClientState(
                    wsUrl = url,
                    token = token,
                    activeAgentId = resolvedAgentId,
                    activeSessionId = sessionId,
                    activeCwd = cwd,
                )
            }
        }
    }

    private fun saveHostProfiles(hosts: List<HostProfile>) = saveHostProfilesToPrefs(prefs, hosts)

    private fun upsertHostProfile(profile: HostProfile): List<HostProfile> {
        val current = _state.value.savedHosts.filterNot {
            it.url.equals(profile.url, ignoreCase = true)
        }
        val updated = (listOf(profile) + current).take(10)
        saveHostProfiles(updated)
        return updated
    }

    private fun recordRecentCwd(cwd: String): List<String> =
        RedstartPrefsStore.recordRecentCwd(prefs, _state.value.recentCwds, cwd)

    fun selectHostProfile(profile: HostProfile) {
        connect(
            url = profile.url,
            cwd = profile.cwd,
            token = profile.token,
            hostName = profile.name,
            preferredSessionId = null,
        )
    }

    fun removeHostProfile(url: String) {
        val updated = _state.value.savedHosts.filterNot { it.url.equals(url, ignoreCase = true) }
        saveHostProfiles(updated)
        _state.update { it.copy(savedHosts = updated) }
    }

    fun setSessionFilter(filter: SessionFilter) {
        _state.update { it.copy(sessionFilter = filter) }
    }

    fun updateSessionSearch(query: String) {
        _state.update { it.copy(sessionSearchQuery = query) }
        searchJob?.cancel()
        if (query.trim().length < 2) {
            _state.update { it.copy(searchSnippets = emptyMap()) }
            return
        }
        searchJob = viewModelScope.launch(Dispatchers.IO) {
            delay(120)
            if (!isActive || _state.value.sessionSearchQuery != query) return@launch
            val localHits = searchIndex.search(query)
            val s = _state.value
            val serverHits = if (s.url.isNotBlank()) {
                WorkspaceClient.searchServerSessions(s.url, s.token, query).orEmpty()
            } else {
                emptyMap()
            }
            if (!isActive || _state.value.sessionSearchQuery != query) return@launch
            _state.update { it.copy(searchSnippets = serverHits + localHits) }
        }
    }

    fun togglePinSession(session: SessionInfo) {
        val current = _state.value.pinnedSessionIds
        val nextPinned = session.id !in current
        val updated = if (nextPinned) current + session.id else current - session.id
        prefs.edit().putStringSet("pinned_session_ids", updated).apply()
        _state.update { it.copy(pinnedSessionIds = updated) }
        val s = _state.value
        if (s.url.isNotBlank()) {
            viewModelScope.launch(Dispatchers.IO) {
                WorkspaceClient.upsertSessionMeta(s.url, s.token, session.id, pinned = nextPinned)
            }
        }
    }

    fun setThemePreference(preference: ThemePreference) {
        prefs.edit().putString("theme_preference", preference.name).apply()
        _state.update { it.copy(themePreference = preference) }
    }

    fun toggleConnectionEditor() {
        val next = !_state.value.showConnectionEditor
        if (next) {
            lanDiscovery.start()
        } else {
            lanDiscovery.stop()
        }
        _state.update { it.copy(showConnectionEditor = next) }
    }

    fun dismissBanner() = _state.update { it.copy(bannerMessage = null, bannerSessionId = null) }
    fun dismissCompatibilityBanner() = _state.update(SessionLifecycleReducers::dismissCompatibilityBanner)
    fun dismissErrorDialog() = _state.update { it.copy(errorDialogMessage = null) }

    fun applyPairingPayload(raw: String) {
        val parsed = parsePairingUri(raw)
        if (parsed == null) {
            // Fall back to treating a raw ws:// or wss:// QR code as a direct endpoint URL.
            // Never forward an existing server's bearer token to a different host.
            val trimmed = raw.trim()
            if (trimmed.startsWith("wss://") || trimmed.startsWith("ws://")) {
                connect(
                    url = trimmed,
                    cwd = _state.value.cwd,
                    token = resolveTokenForUrl(trimmed),
                    hostName = extractHost(trimmed)?.substringBefore('.')?.ifBlank { "Redstart" } ?: "Redstart",
                    preferredSessionId = null,
                )
            } else {
                _state.update { it.copy(bannerMessage = "Unrecognized QR code payload") }
            }
            return
        }

        val nextName = parsed.name?.takeIf { it.isNotBlank() } ?: "Redstart"
        val nextCwd = parsed.cwd?.takeIf { it.isNotBlank() } ?: _state.value.cwd
        connect(
            url = parsed.url,
            cwd = nextCwd,
            token = parsed.token,
            hostName = nextName,
            preferredSessionId = null,
        )
    }

    fun connect(
        url: String,
        cwd: String,
        token: String? = _state.value.token,
        hostName: String = _state.value.hostName,
        preferredSessionId: String? = null,
        isAutoReconnect: Boolean = false,
    ) {
        val trimmedUrl = url.trim()
        if (trimmedUrl.isEmpty()) return

        val reqToken = token?.takeIf { it.isNotBlank() }
        if (!isAutoReconnect) {
            stopActiveVoice()
            lanDiscovery.stop()
        }
        val launchedConnect = synchronized(connectSetupLock) {
            val prevUrl = _state.value.url.trim()
            val switchingTarget = !isAutoReconnect && prevUrl.isNotEmpty() && prevUrl != trimmedUrl
            val switchingHost = switchingTarget &&
                ServerUrlResolver.normalizedOrigin(prevUrl) != ServerUrlResolver.normalizedOrigin(trimmedUrl)
            cancelIdleBackgroundIndexing()
            reconnectCoordinator.cancel()
            val previousConnectJob = connectJob
            previousConnectJob?.cancel()
            selectSessionJob?.cancel()
            silentSnapshotGate.cancelAndReset()
            val mySelectGen = selectSessionGen.incrementAndGet()
            discardReplayBuffer()
            turnGeneration.incrementAndGet()
            activePromptOwner.set(null)
            activePromptJob?.cancel(CancellationException("Connection interrupted"))
            if (switchingTarget) stopTurnService()
            if (switchingHost) {
                serverSelfUpdate.cancelForHostSwitch()
                pendingPromptAfterConnect = null
                promptQueueStore.clear()
                draftsBySession.clear()
                cancelledPendingQueueIds.clear()
            }
            val epoch = connectionEpoch.incrementAndGet()
            pendingConnectActions.markConnectStarted(epoch, clearPending = switchingTarget)
            suppressErrorDialog = isAutoReconnect
            _state.update {
                SessionLifecycleReducers.applyConnectStart(
                    current = it,
                    trimmedUrl = trimmedUrl,
                    cwd = cwd,
                    token = reqToken,
                    hostName = hostName,
                    isAutoReconnect = isAutoReconnect,
                    switchingTarget = switchingTarget,
                    switchingHost = switchingHost,
                )
            }
            viewModelScope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
                try {
                    previousConnectJob?.cancelAndJoin()
                    if (epoch != connectionEpoch.get() || clientHolder.isCleared) return@launch
                    disconnectNonCancellable(clientHolder.takeForDisconnectIfCurrent(epoch, connectionEpoch::get))
                    if (epoch != connectionEpoch.get() || clientHolder.isCleared) return@launch

                    val listener = object : RedstartEventListener {
                        override fun onEvent(event: RedstartEvent) = handleEvent(epoch, event)
                    }
                    val nextClient = runCatching { RedstartClient(trimmedUrl, reqToken, listener) }.getOrElse { err ->
                        handleConnectFailure(err, epoch, null, trimmedUrl, isAutoReconnect)
                        return@launch
                    }
                    if (!clientHolder.installIfCurrent(epoch, connectionEpoch::get, nextClient)) {
                        disconnectNonCancellable(nextClient)
                        return@launch
                    }
                    runCatching {
                        nextClient.connect()
                        if (epoch != connectionEpoch.get()) throw CancellationException()
                        val initJson = nextClient.initialize()
                        if (epoch != connectionEpoch.get()) throw CancellationException()
                        if (resolveInitializeHandshake(epoch, initJson)?.isHardIncompatible() == true) {
                            abortConnectForHardIncompatibility(epoch, nextClient, trimmedUrl, isAutoReconnect)
                            return@launch
                        }
                        val remoteState = if (!isAutoReconnect) {
                            runCatching { WorkspaceClient.fetchClientState(trimmedUrl, reqToken) }.getOrNull()
                        } else {
                            null
                        }
                        if (epoch != connectionEpoch.get()) throw CancellationException()
                        val currentAgentId = ServerUrlResolver.inferAgentIdFromUrl(trimmedUrl) ?: _state.value.activeAgentId
                        val sessions = runCatching { nextClient.listSessionsParsed() }
                            .onFailure { if (it is CancellationException) throw it }
                            .getOrDefault(emptyList())
                        checkConnectStillActive(epoch, mySelectGen)
                        applyRemoteBusySendMode(remoteState?.busySendMode)
                        val pendingAction = pendingConnectActions.takePendingBeforeSessionOpen(epoch)
                        val wantNewSession = pendingAction is PendingPostConnectAction.StartNewSession
                        val pendingNewCwd = (pendingAction as? PendingPostConnectAction.StartNewSession)?.cwd?.takeIf { it.isNotBlank() }
                        val pendingTargetSid = (pendingAction as? PendingPostConnectAction.SelectSession)?.sessionId
                        val remotePreferred = remoteState?.let { rs ->
                            (currentAgentId?.let { rs.lastSessionsByAgent[it] }
                                ?: rs.activeSessionId.takeIf { rs.activeAgentId == null || rs.activeAgentId == currentAgentId })
                                ?.takeIf { sid -> sessions.any { it.id == sid } }
                        }
                        val targetSessionId = when {
                            wantNewSession -> null
                            !pendingTargetSid.isNullOrBlank() -> pendingTargetSid
                            else -> remotePreferred ?: preferredSessionId
                        }
                        val targetSession = targetSessionId?.let { tid ->
                            sessions.firstOrNull { it.id == tid }
                                ?: pendingTargetSid?.let { SessionInfo(id = it, title = null, cwd = _state.value.cwd) }
                        }
                        val effectiveCwd = pendingNewCwd
                            ?: targetSession?.cwd?.takeIf { it.isNotBlank() }
                            ?: remoteState?.activeCwd?.takeIf { it.isNotBlank() }
                            ?: _state.value.cwd
                        checkConnectStillActive(epoch, mySelectGen)
                        if (effectiveCwd != _state.value.cwd) {
                            _state.update { if (isSelectionCurrent(mySelectGen, epoch)) it.copy(cwd = effectiveCwd) else it }
                        }
                        val extraDirs = parsedAdditionalDirs()
                        val mcpServers = parsedMcpServers()
                        val activeSession = if (targetSession != null) {
                            val tid = targetSession.id
                            beginConnectReplayForSession(tid, epoch, mySelectGen)
                            val openSnap = SessionHostApi.openSession(trimmedUrl, reqToken, tid, currentAgentId, effectiveCwd, mcpServers)
                            checkConnectStillActive(epoch, mySelectGen, tid)
                            if (openSnap != null && (openSnap.loadedFromAgent || openSnap.items.isNotEmpty())) {
                                if (!commitSnapshotFromReplay(tid, openSnap, mySelectGen, epoch)) {
                                    checkConnectStillActive(epoch, mySelectGen, tid)
                                    throw SessionSwitchSupersededException()
                                }
                                searchIndex.indexSession(tid, _state.value.items)
                                tid
                            } else {
                                val loadResult = runCatching { nextClient.loadSessionFull(tid, effectiveCwd, extraDirs, mcpServers) }
                                loadResult.exceptionOrNull()?.let { if (it is CancellationException) { discardReplayBuffer(tid); throw it } }
                                checkConnectStillActive(epoch, mySelectGen, tid)
                                val persistedHistory = WorkspaceClient.fetchSessionHistory(trimmedUrl, reqToken, tid)
                                checkConnectStillActive(epoch, mySelectGen, tid)
                                if (loadResult.isSuccess || !persistedHistory?.items.isNullOrEmpty()) {
                                    val reconciled = commitReconciledFromReplay(tid, loadResult.isSuccess, persistedHistory, mySelectGen, epoch)
                                    if (reconciled == null) {
                                        checkConnectStillActive(epoch, mySelectGen, tid)
                                        throw SessionSwitchSupersededException()
                                    }
                                    searchIndex.indexSession(tid, reconciled)
                                    tid
                                } else {
                                    discardReplayBuffer(tid)
                                    checkConnectStillActive(epoch, mySelectGen)
                                    val freshId = nextClient.newSessionWithSystemPrompt(effectiveCwd, extraDirs, mcpServers, currentSystemPromptAppend())
                                    checkConnectStillActive(epoch, mySelectGen)
                                    _state.update {
                                        if (!isSelectionCurrent(mySelectGen, epoch)) it
                                        else it.copy(
                                            sessionId = freshId, items = emptyList(), isLoadingSession = false,
                                            sessionRenderRevision = it.sessionRenderRevision + 1,
                                            bannerMessage = "Started a fresh session here", bannerSessionId = null,
                                        )
                                    }
                                    freshId
                                }
                            }
                        } else {
                            checkConnectStillActive(epoch, mySelectGen)
                            val freshId = nextClient.newSessionWithSystemPrompt(effectiveCwd, extraDirs, mcpServers, currentSystemPromptAppend())
                            checkConnectStillActive(epoch, mySelectGen)
                            _state.update {
                                if (!isSelectionCurrent(mySelectGen, epoch)) it
                                else it.clearUsage().copy(
                                    sessionId = freshId,
                                    items = emptyList(),
                                    sessionRenderRevision = it.sessionRenderRevision + 1,
                                    planSteps = emptyList(),
                                )
                            }
                            freshId
                        }
                        checkConnectStillActive(epoch, mySelectGen)
                        val updatedSessions = mergeSessionsPreservingActive(
                            remote = runCatching { nextClient.listSessionsParsed() }
                                .onFailure { if (it is CancellationException) throw it }
                                .getOrDefault(sessions),
                            existing = _state.value.sessions,
                            activeSessionId = activeSession,
                            activeCwd = _state.value.cwd,
                        )
                        checkConnectStillActive(epoch, mySelectGen)
                        if (!commitConnectSuccess(epoch, mySelectGen, nextClient, activeSession, updatedSessions)) {
                            return@launch
                        }
                        RedstartNotifications.clearSessionNotification(getApplication(), activeSession)
                        reconnectCoordinator.resetAttempts()
                        val lateAction = pendingConnectActions.finishConnectAndDrain(epoch)
                        persistConnection(
                            url = trimmedUrl,
                            hostName = hostName,
                            cwd = effectiveCwd,
                            token = reqToken,
                            sessionId = activeSession,
                            expectedEpoch = epoch,
                            activeAgentId = currentAgentId,
                            syncRemoteState = !isAutoReconnect,
                        )
                        refreshAvailableAgents()
                        refreshWorkspace()
                        syncActiveTurns()
                        refreshQueueForSession(activeSession)
                        scheduleIdleBackgroundIndexing()
                        if (lateAction != null) {
                            dispatchPendingPostConnectAction(lateAction, activeSession)
                        } else {
                            val queued = pendingPromptAfterConnect
                            if (queued != null && queued.targetUrl == trimmedUrl &&
                                (queued.targetSessionId == null || queued.targetSessionId == activeSession)
                            ) {
                                pendingPromptAfterConnect = null
                                withContext(Dispatchers.Main) {
                                    if (epoch == connectionEpoch.get()) {
                                        if (_state.value.serverHandshake?.isHardIncompatible() == true) {
                                            _state.update { it.copy(composerDraft = it.composerDraft.ifBlank { queued.text }) }
                                        } else {
                                            sendPrompt(queued.text, queued.audioClip)
                                        }
                                    }
                                }
                            }
                        }
                    }.onFailure { err ->
                        handleConnectFailure(err, epoch, nextClient, trimmedUrl, isAutoReconnect)
                    }
                } finally {
                    pendingConnectActions.finishConnectWithoutDrain(epoch)
                }
            }.also { connectJob = it }
        }
        launchedConnect.start()
    }

    private fun beginConnectReplayForSession(tid: String, epoch: Long, mySelectGen: Long) {
        val prev = _state.value
        val nextDraft = if (prev.sessionId != null && prev.sessionId != tid) { saveCurrentDraft(prev); draftFor(tid) } else null
        val began = replayBuffer.beginIfCurrent(
            targetSessionId = tid,
            state = _state,
            isStillCurrent = { isSelectionCurrent(mySelectGen, epoch) },
        ) {
            it.clearUsage().copy(
                sessionId = tid, isLoadingSession = true,
                items = if (it.sessionId == tid) it.items else emptyList(),
                planSteps = if (it.sessionId == tid) it.planSteps else emptyList(),
                composerDraft = nextDraft?.text ?: it.composerDraft,
                pendingImages = nextDraft?.images ?: it.pendingImages,
                pendingResources = nextDraft?.resources ?: it.pendingResources,
            )
        }
        if (!began) { checkConnectStillActive(epoch, mySelectGen); throw SessionSwitchSupersededException() }
    }

    private suspend fun commitConnectSuccess(
        epoch: Long, mySelectGen: Long, nextClient: RedstartClient, activeSession: String, updatedSessions: List<SessionInfo>,
    ): Boolean {
        val restoredDraft = draftFor(activeSession)
        var committed = false
        _state.update { cur ->
            if (!isSelectionCurrent(mySelectGen, epoch) || !clientHolder.isEpochLive(epoch, connectionEpoch::get)) {
                committed = false
                cur
            } else {
                committed = true
                SessionLifecycleReducers.applyConnectSuccess(cur, activeSession, updatedSessions, restoredDraft)
            }
        }
        if (committed) { voiceCoordinator.resumeDrivingModeListeningIfEligible(); return true }
        if (epoch != connectionEpoch.get() || clientHolder.isCleared) {
            clientHolder.clearIfSame(nextClient)
            disconnectNonCancellable(nextClient)
        } else if (clientHolder.isEpochDisconnected(epoch)) {
            teardownDisconnectedConnectClient(epoch, nextClient)
        } else {
            throw SessionSwitchSupersededException()
        }
        return false
    }

    private fun checkConnectStillActive(epoch: Long, mySelectGen: Long, replaySid: String? = null) {
        if (epoch != connectionEpoch.get()) {
            if (replaySid != null) discardReplayBuffer(replaySid)
            throw CancellationException()
        }
        if (mySelectGen != selectSessionGen.get()) {
            if (replaySid != null) discardReplayBuffer(replaySid)
            throw SessionSwitchSupersededException()
        }
    }

    private fun resolveInitializeHandshake(epoch: Long, initJson: String): uniffi.redstart_core.ServerHandshakeEventInfo? {
        val parsed = runCatching { evaluateInitializeCompatibility(initJson) }.getOrNull() ?: return _state.value.serverHandshake
        if (parsed != _state.value.serverHandshake) handleServerHandshakeEvent(epoch, parsed)
        return parsed
    }

    private suspend fun abortConnectForHardIncompatibility(epoch: Long, nextClient: RedstartClient, trimmedUrl: String, isAutoReconnect: Boolean = false) {
        val nextEpoch = epoch + 1
        val claimed = connectionEpoch.compareAndSet(epoch, nextEpoch)
        pendingConnectActions.finishConnectWithoutDrain(epoch)
        clientHolder.clearIfSame(nextClient)
        if (claimed) {
            reconnectCoordinator.cancel(resetAttempts = true)
            val queued = pendingPromptAfterConnect?.takeIf { it.targetUrl == trimmedUrl }?.also { pendingPromptAfterConnect = null }
            voiceCoordinator.exitDrivingMode(); voiceCoordinator.stopActiveVoice(); stopTurnService()
            _state.update { if (connectionEpoch.get() == nextEpoch) SessionLifecycleReducers.applyHardIncompatibleConnect(it, queued?.text, isAutoReconnect) else it }
        }
        disconnectNonCancellable(nextClient)
    }

    private suspend fun teardownDisconnectedConnectClient(epoch: Long, nextClient: RedstartClient) {
        pendingConnectActions.finishConnectWithoutDrain(epoch)
        clientHolder.clearIfSame(nextClient)
        disconnectNonCancellable(nextClient)
        _state.update { cur ->
            if (epoch != connectionEpoch.get()) cur
            else cur.copy(isConnected = false, isLoadingSession = false, isGenerating = false, activityLabel = null)
        }
        stopTurnServiceIfIdle()
        scheduleAutoReconnect()
    }

    private suspend fun dispatchPendingPostConnectAction(action: PendingPostConnectAction, currentSessionId: String?) {
        withContext(Dispatchers.Main) {
            when (action) {
                is PendingPostConnectAction.SelectSession -> {
                    if (action.sessionId != currentSessionId) selectSessionById(action.sessionId)
                }
                is PendingPostConnectAction.StartNewSession -> {
                    startNewSessionInCwd(action.cwd ?: _state.value.cwd)
                }
                is PendingPostConnectAction.ForkSession -> {
                    forkSession(action.session)
                }
            }
        }
    }

    private suspend fun handleConnectSuperseded(epoch: Long, nextClient: RedstartClient) {
        var committed = false
        _state.update { cur ->
            if (!clientHolder.isEpochLive(epoch, connectionEpoch::get)) {
                committed = false
                cur
            } else {
                committed = true
                cur.copy(isConnected = true, needsTailscaleReminder = false, errorDialogMessage = null)
            }
        }
        if (!committed) {
            if (epoch != connectionEpoch.get() || clientHolder.isCleared) {
                clientHolder.clearIfSame(nextClient)
                disconnectNonCancellable(nextClient)
            } else {
                teardownDisconnectedConnectClient(epoch, nextClient)
            }
            return
        }
        reconnectCoordinator.resetAttempts()
        val lateAction = pendingConnectActions.finishConnectAndDrain(epoch)
        refreshAvailableAgents()
        syncActiveTurns()
        if (lateAction != null) dispatchPendingPostConnectAction(lateAction, _state.value.sessionId)
    }

    private suspend fun handleConnectFailure(
        err: Throwable,
        epoch: Long,
        nextClient: RedstartClient?,
        trimmedUrl: String,
        isAutoReconnect: Boolean,
    ) {
        if (err is SessionSwitchSupersededException) {
            nextClient?.let { handleConnectSuperseded(epoch, it) }
            return
        }
        nextClient?.let {
            clientHolder.clearIfSame(it)
            disconnectNonCancellable(it)
        }
        if (err is CancellationException) throw err
        if (epoch != connectionEpoch.get()) return
        val errText = err.message ?: err.toString()
        val vpnNow = vpnMonitor.isVpnCurrentlyActive()
        val missingTailscale = !vpnNow &&
            (TailscaleDetector.isTailscaleUrl(trimmedUrl) || TailscaleDetector.isLikelyUnreachableError(errText))
        val staged = pendingPromptAfterConnect?.takeIf { (!isAutoReconnect || missingTailscale) && it.targetUrl == trimmedUrl }
        if (staged != null) pendingPromptAfterConnect = null
        val restoredDraftText = staged?.text
        _state.update {
            SessionLifecycleReducers.applyConnectError(
                current = it,
                vpnActive = vpnNow,
                missingTailscale = missingTailscale,
                isAutoReconnect = isAutoReconnect,
                errorText = errText,
                restoredDraftText = restoredDraftText,
            )
        }
        stopTurnServiceIfIdle()
        if (isAutoReconnect && !missingTailscale) {
            scheduleAutoReconnect()
        }
    }

    private fun cancelIdleBackgroundIndexing() = bgIndexer.cancel()

    private fun scheduleIdleBackgroundIndexing() = bgIndexer.schedule(
        clientProvider = { client },
        stateProvider = { _state.value },
        additionalDirsProvider = ::parsedAdditionalDirs,
        mcpServersProvider = ::parsedMcpServers,
    )

    fun refreshWorkspace() = workspaceInspector.refreshWorkspace()

    fun searchWorkspaceFiles(query: String) = workspaceInspector.searchWorkspaceFiles(query)

    fun openGitHistory(path: String? = null) = workspaceInspector.openGitHistory(path)

    suspend fun browseDirectories(path: String): DirectoryListUi? = workspaceInspector.browseDirectories(path)

    fun openCommitDiff(hash: String) = workspaceInspector.openCommitDiff(hash)

    fun openGitDiff(path: String) = workspaceInspector.openGitDiff(path)

    fun openWorkspaceFile(path: String) = workspaceInspector.openWorkspaceFile(path)

    fun closeFilePreview() = workspaceInspector.closeFilePreview()

    fun attachWorkspaceFileToPrompt(relPath: String) = workspaceInspector.attachWorkspaceFileToPrompt(relPath)

    fun refreshSchedules() = workspaceInspector.refreshSchedules()

    fun saveSchedule(
        id: String?,
        name: String,
        prompt: String,
        cronExpr: String,
        agentId: String?,
        cwd: String,
        reuseSession: Boolean,
        enabled: Boolean,
    ) = workspaceInspector.saveSchedule(
        SaveScheduleRequest(id, name, prompt, cronExpr, agentId, cwd, reuseSession, enabled),
    )

    fun deleteSchedule(id: String) = workspaceInspector.deleteSchedule(id)

    fun runScheduleNow(id: String) = workspaceInspector.runScheduleNow(id)

    fun refreshSessions() {
        refreshAvailableAgents()
        val activeClient = client ?: return
        val myEpoch = connectionEpoch.get()
        val s = _state.value
        viewModelScope.launch(Dispatchers.IO) {
            val catalog = SessionHostApi.fetchCatalog(s.url, s.token, s.activeAgentId)
            if (myEpoch != connectionEpoch.get()) return@launch
            if (catalog != null) {
                _state.update { cur ->
                    val merged = mergeSessionsPreservingActive(catalog.sessions, cur.sessions, cur.sessionId, cur.cwd)
                    SessionHostApi.applyCatalogToState(cur, catalog, merged)
                }
                return@launch
            }
            val list = runCatching { activeClient.listSessionsParsed() }.getOrNull() ?: return@launch
            if (myEpoch != connectionEpoch.get()) return@launch
            _state.update { cur -> cur.copy(sessions = mergeSessionsPreservingActive(list, cur.sessions, cur.sessionId, cur.cwd)) }
        }
    }

    fun refreshAvailableAgents() {
        val snap = _state.value
        val currentUrl = snap.url.trim()
        if (currentUrl.isEmpty()) return
        val token = snap.token
        val myEpoch = connectionEpoch.get()
        viewModelScope.launch(Dispatchers.IO) {
            val discovered = ServerAgentsApi.fetchServerAgents(currentUrl, token) ?: return@launch
            if (myEpoch != connectionEpoch.get() || _state.value.url.trim() != currentUrl) return@launch
            val inferredId = ServerUrlResolver.inferAgentIdFromUrl(currentUrl) ?: discovered.first
            _state.update {
                it.copy(
                    availableAgents = discovered.second,
                    activeAgentId = inferredId,
                )
            }
        }
    }

    fun updateComposerDraft(text: String) {
        _state.update { it.copy(composerDraft = text) }
    }

    private fun saveCurrentDraft(state: RedstartUiState) {
        val sid = state.sessionId ?: return
        if (state.composerDraft.isEmpty() && state.pendingImages.isEmpty() && state.pendingResources.isEmpty()) {
            draftsBySession.remove(sid)
        } else {
            draftsBySession[sid] = SessionDraft(
                text = state.composerDraft,
                images = state.pendingImages,
                resources = state.pendingResources,
            )
        }
    }

    private fun draftFor(sessionId: String?): SessionDraft {
        if (sessionId.isNullOrBlank()) return SessionDraft("", emptyList(), emptyList())
        return draftsBySession[sessionId] ?: SessionDraft("", emptyList(), emptyList())
    }

    fun selectAgent(agent: ServerAgentInfo) {
        val s = _state.value
        if (s.url.isBlank()) return
        stopActiveVoice()
        saveCurrentDraft(s)
        val nextUrl = ServerUrlResolver.buildAgentWsUrl(s.url, agent.wsPath)
        val savedForAgent = prefs.getString("session_id_${agent.id}", null)
        // Remember current agent's session before switching
        s.activeAgentId?.let { curId ->
            s.sessionId?.let { sid ->
                prefs.edit().putString("session_id_$curId", sid).apply()
            }
        }
        val restoredDraft = draftFor(savedForAgent)
        _state.update {
            it.clearUsage().copy(
                activeAgentId = agent.id,
                items = emptyList(),
                planSteps = emptyList(),
                configOptions = emptyList(),
                slashCommands = emptyList(),
                sessionId = null,
                composerDraft = restoredDraft.text,
                pendingImages = restoredDraft.images,
                pendingResources = restoredDraft.resources,
                queuedPrompts = promptQueueStore.forSession(savedForAgent),
                authSupportsLogout = false,
                authMethods = emptyList(),
                pendingAuthPrompt = null,
            )
        }
        connect(
            url = nextUrl,
            cwd = s.cwd,
            token = s.token,
            hostName = s.hostName,
            preferredSessionId = savedForAgent,
            isAutoReconnect = false,
        )
    }

    fun selectSession(session: SessionInfo) {
        val previousState = _state.value
        val targetCwd = session.cwd ?: previousState.cwd
        if (previousState.isConnected && !pendingConnectActions.isConnectInFlight() &&
            previousState.sessionId == session.id &&
            (previousState.isLoadingSession || previousState.items.isNotEmpty())
        ) {
            RedstartNotifications.clearSessionNotification(getApplication(), session.id)
            _state.update { SessionHistoryReconciler.clearSessionAttention(it, session.id) }
            return
        }
        if (!ensureConnectedOrDefer(PendingPostConnectAction.SelectSession(session.id), targetCwd, session.id)) {
            return
        }
        val activeClient = client ?: return
        saveCurrentDraft(previousState)
        val nextDraft = draftFor(session.id)
        pendingConnectActions.clearPending()
        val myGen = selectSessionGen.incrementAndGet()
        val myEpoch = connectionEpoch.get()
        selectSessionJob?.cancel()
        silentSnapshotGate.cancelAndReset()

        cancelIdleBackgroundIndexing()
        stopActiveVoice()
        stopTurnServiceIf { !NotificationQuickReply.hasActiveBackgroundReplies() }
        RedstartNotifications.clearSessionNotification(getApplication(), session.id)
        beginReplayBuffer(session.id)
        _state.update {
            SessionHistoryReconciler.clearSessionAttention(it, session.id).clearUsage().copy(
                sessionId = session.id,
                cwd = targetCwd,
                items = emptyList(),
                isLoadingSession = true,
                planSteps = emptyList(),
                isGenerating = false,
                activityLabel = "Loading session…",
                composerDraft = nextDraft.text,
                pendingImages = nextDraft.images,
                pendingResources = nextDraft.resources,
                queuedPrompts = promptQueueStore.forSession(session.id),
            )
        }

        selectSessionJob = viewModelScope.launch(Dispatchers.IO) {
            loadSessionSnapshotOrFallback(activeClient, session.id, targetCwd, previousState, myGen, myEpoch)
        }
    }

    private fun isSelectionCurrent(myGen: Long, myEpoch: Long): Boolean =
        myGen == selectSessionGen.get() && myEpoch == connectionEpoch.get()

    @Suppress("LongParameterList")
    private suspend fun loadSessionSnapshotOrFallback(
        activeClient: RedstartClient,
        sessionId: String,
        targetCwd: String,
        previousState: RedstartUiState,
        myGen: Long,
        myEpoch: Long,
    ) {
        val snapshot = SessionHostApi.openSession(
            previousState.url,
            previousState.token,
            sessionId,
            previousState.activeAgentId,
            targetCwd,
            parsedMcpServers(),
        )
        if (!isSelectionCurrent(myGen, myEpoch)) return
        if (snapshot != null && (snapshot.loadedFromAgent || snapshot.items.isNotEmpty())) {
            if (!commitSnapshotFromReplay(sessionId, snapshot, myGen, myEpoch)) return
            searchIndex.indexSession(sessionId, _state.value.items)
            persistConnection(previousState.url, previousState.hostName, targetCwd, previousState.token, sessionId, myEpoch, previousState.activeAgentId)
            refreshWorkspace()
            refreshQueueForSession(sessionId)
            syncActiveTurns()
            stopTurnServiceIfIdle()
            return
        }
        val loadResult = try {
            Result.success(activeClient.loadSessionFull(sessionId, targetCwd, parsedAdditionalDirs(), parsedMcpServers()))
        } catch (ce: CancellationException) {
            discardReplayBuffer(sessionId)
            throw ce
        } catch (t: Throwable) {
            Result.failure(t)
        }
        if (!isSelectionCurrent(myGen, myEpoch)) return
        val persistedHistory = previousState.url.takeIf { it.isNotBlank() }?.let {
            WorkspaceClient.fetchSessionHistory(it, previousState.token, sessionId)
        }
        if (!isSelectionCurrent(myGen, myEpoch)) return
        completeSessionSelection(sessionId, targetCwd, previousState, loadResult, persistedHistory, myGen, myEpoch)
    }

    @Suppress("LongParameterList")
    private fun completeSessionSelection(
        sessionId: String,
        targetCwd: String,
        previousState: RedstartUiState,
        loadResult: Result<String>,
        persistedHistory: SessionHistoryUi?,
        myGen: Long,
        myEpoch: Long,
    ) {
        if (loadResult.isSuccess || !persistedHistory?.items.isNullOrEmpty()) {
            val reconciled = commitReconciledFromReplay(sessionId, loadResult.isSuccess, persistedHistory, myGen, myEpoch)
                ?: return
            searchIndex.indexSession(sessionId, reconciled)
            persistConnection(previousState.url, previousState.hostName, targetCwd, previousState.token, sessionId, myEpoch, previousState.activeAgentId)
            refreshWorkspace()
            refreshQueueForSession(sessionId)
            syncActiveTurns()
            stopTurnServiceIfIdle()
        } else {
            val errMsg = loadResult.exceptionOrNull()?.let(::formatError) ?: "unknown error"
            replayBuffer.rollbackSelection(_state, sessionId, previousState, errMsg) {
                myGen == selectSessionGen.get() && myEpoch == connectionEpoch.get()
            }
        }
    }

    fun startNewSession() {
        startNewSessionInCwd(_state.value.cwd)
    }

    fun showBannerNotice(message: String) {
        _state.update { it.copy(bannerMessage = message, bannerSessionId = null) }
    }

    fun clearCurrentSession() {
        val s = _state.value
        if (s.isGenerating) cancelActiveTurn()
        val sid = s.sessionId
        if (sid != null && s.items.isNotEmpty()) {
            archiveSession(s.sessions.firstOrNull { it.id == sid } ?: SessionInfo(id = sid, title = null, cwd = s.cwd))
        }
        startNewSessionInCwd(s.cwd)
    }

    fun renameCurrentSession(newTitle: String) {
        val s = _state.value
        val sid = s.sessionId ?: return
        val clean = newTitle.trim().ifEmpty { return }
        _state.update { cur ->
            val updated = cur.sessions.map { if (it.id == sid) it.copy(title = clean) else it }
            cur.copy(sessions = updated)
        }
        if (s.url.isNotBlank()) {
            viewModelScope.launch(Dispatchers.IO) { WorkspaceClient.upsertSessionMeta(s.url, s.token, sid, title = clean) }
        }
    }

    fun startNewSessionInCwd(targetCwd: String) {
        val cur = _state.value
        val cleanTarget = targetCwd.trim().ifEmpty { null }
        val cleanCwd = cleanTarget ?: cur.cwd
        if (!ensureConnectedOrDefer(PendingPostConnectAction.StartNewSession(cleanTarget), cleanCwd, null)) {
            return
        }
        val activeClient = client ?: return
        stopActiveVoice()
        cancelIdleBackgroundIndexing()
        saveCurrentDraft(cur)
        selectSessionJob?.cancel()
        silentSnapshotGate.cancelAndReset()
        val myGen = selectSessionGen.incrementAndGet()
        val myEpoch = connectionEpoch.get()
        discardReplayBuffer()
        selectSessionJob = viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                val id = activeClient.newSessionWithSystemPrompt(cleanCwd, parsedAdditionalDirs(), parsedMcpServers(), currentSystemPromptAppend())
                if (!isSelectionCurrent(myGen, myEpoch)) return@launch
                val remoteSessions = runCatching { activeClient.listSessionsParsed() }
                    .onFailure { if (it is CancellationException) throw it }
                    .getOrDefault(_state.value.sessions)
                var committed = false
                _state.update { state ->
                    if (!isSelectionCurrent(myGen, myEpoch)) {
                        committed = false
                        state
                    } else {
                        committed = true
                        val sessions = mergeSessionsPreservingActive(remoteSessions, state.sessions, id, cleanCwd)
                        SessionHistoryReconciler.resetForFreshSession(state, id, cleanCwd, sessions)
                    }
                }
                if (!committed) return@launch
                stopTurnServiceIfIdle()
                persistConnection(cur.url, cur.hostName, cleanCwd, cur.token, id, myEpoch, cur.activeAgentId)
            }.onFailure { err ->
                if (err is CancellationException) throw err
                _state.update { state ->
                    if (!isSelectionCurrent(myGen, myEpoch)) state
                    else state.copy(isLoadingSession = false, bannerMessage = "Failed to create session: ${formatError(err)}", bannerSessionId = null)
                }
            }
        }
    }

    @Suppress("LongParameterList")
    private fun commitForkedSessionState(
        myGen: Long,
        myEpoch: Long,
        forkedId: String,
        targetCwd: String,
        remoteSessions: List<SessionInfo>,
        sameSession: Boolean,
    ): Boolean {
        var committed = false
        _state.update { state ->
            if (!isSelectionCurrent(myGen, myEpoch)) {
                committed = false
                state
            } else {
                committed = true
                val sessions = mergeSessionsPreservingActive(remoteSessions, state.sessions, forkedId, targetCwd)
                if (sameSession) {
                    state.copy(
                        sessionId = forkedId, cwd = targetCwd, sessions = sessions, isLoadingSession = false,
                        isGenerating = false, activityLabel = null, queuedPrompts = emptyList(),
                        bannerMessage = "Forked session", bannerSessionId = null,
                    )
                } else {
                    SessionHistoryReconciler.resetForFreshSession(state, forkedId, targetCwd, sessions, "Forked session")
                }
            }
        }
        return committed
    }

    fun forkSession(session: SessionInfo) {
        if (!ensureConnectedOrDefer(PendingPostConnectAction.ForkSession(session))) {
            return
        }
        val activeClient = client ?: return
        pendingConnectActions.clearPending()
        stopActiveVoice()
        cancelIdleBackgroundIndexing()
        val snap = _state.value
        val prevSid = snap.sessionId
        val targetCwd = session.cwd ?: snap.cwd
        selectSessionJob?.cancel()
        silentSnapshotGate.cancelAndReset()
        val myGen = selectSessionGen.incrementAndGet()
        val myEpoch = connectionEpoch.get()
        discardReplayBuffer()
        selectSessionJob = viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                val forkedId = activeClient.forkSession(session.id, targetCwd, parsedAdditionalDirs(), parsedMcpServers())
                if (!isSelectionCurrent(myGen, myEpoch)) return@launch
                val remoteSessions = runCatching { activeClient.listSessionsParsed() }
                    .onFailure { if (it is CancellationException) throw it }
                    .getOrDefault(_state.value.sessions)
                val sameSession = session.id == prevSid
                if (!commitForkedSessionState(myGen, myEpoch, forkedId, targetCwd, remoteSessions, sameSession)) return@launch
                stopTurnServiceIfIdle()
                persistConnection(snap.url, snap.hostName, targetCwd, snap.token, forkedId, myEpoch, snap.activeAgentId)
                if (!sameSession) {
                    withContext(Dispatchers.Main) {
                        if (isSelectionCurrent(myGen, myEpoch)) {
                            selectSession(SessionInfo(id = forkedId, title = session.title, cwd = targetCwd))
                        }
                    }
                }
            }.onFailure { err ->
                if (err is CancellationException) throw err
                _state.update { state ->
                    if (!isSelectionCurrent(myGen, myEpoch)) state
                    else state.copy(isLoadingSession = false, bannerMessage = "Couldn't fork session: ${formatError(err)}", bannerSessionId = null)
                }
            }
        }
    }

    fun archiveSession(session: SessionInfo) {
        val updated = _state.value.archivedSessionIds + session.id
        prefs.edit().putStringSet("archived_session_ids", updated).apply()
        _state.update { it.copy(archivedSessionIds = updated) }
        val s = _state.value
        if (s.url.isNotBlank()) {
            viewModelScope.launch(Dispatchers.IO) {
                WorkspaceClient.upsertSessionMeta(s.url, s.token, session.id, archived = true)
            }
        }
    }

    fun unarchiveSession(session: SessionInfo) {
        val updated = _state.value.archivedSessionIds - session.id
        prefs.edit().putStringSet("archived_session_ids", updated).apply()
        _state.update { it.copy(archivedSessionIds = updated) }
        val s = _state.value
        if (s.url.isNotBlank()) {
            viewModelScope.launch(Dispatchers.IO) {
                WorkspaceClient.upsertSessionMeta(s.url, s.token, session.id, archived = false)
            }
        }
    }

    fun closeSession(session: SessionInfo) {
        val activeClient = client ?: return
        val myEpoch = connectionEpoch.get()
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                activeClient.closeSession(session.id)
            }.onFailure { err ->
                if (err is CancellationException) throw err
                if (myEpoch == connectionEpoch.get()) {
                    _state.update { it.copy(bannerMessage = "Couldn't close session: ${formatError(err)}", bannerSessionId = null) }
                }
                return@launch
            }
            if (myEpoch != connectionEpoch.get()) return@launch
            draftsBySession.remove(session.id)
            val isStillActive = _state.value.sessionId == session.id
            _state.update { cur ->
                SessionHistoryReconciler.clearSessionAttention(cur, session.id)
                    .copy(sessions = cur.sessions.filterNot { it.id == session.id })
            }
            if (isStillActive) {
                withContext(Dispatchers.Main) {
                    if (myEpoch == connectionEpoch.get()) startNewSession()
                }
            }
        }
    }

    private fun refreshQueueForSession(sessionId: String?) {
        val sid = sessionId?.takeIf { it.isNotBlank() } ?: return
        val snap = _state.value
        val url = snap.url.trim().takeIf { it.isNotEmpty() } ?: return
        val tok = snap.token
        val mySeq = promptQueueStore.beginFetchSeq(sid)
        val myEpoch = connectionEpoch.get()
        viewModelScope.launch(Dispatchers.IO) {
            val remote = PromptQueueApi.fetchQueue(url, tok, sid) ?: return@launch
            if (myEpoch != connectionEpoch.get() || _state.value.url.trim() != url) return@launch
            val synced = promptQueueStore.replaceSessionIfSeqMatches(sid, mySeq, remote) ?: return@launch
            _state.update { cur -> if (cur.sessionId == sid) cur.copy(queuedPrompts = synced) else cur }
        }
    }

    private fun deleteRemoteQueuedPrompt(url: String, token: String?, sid: String, id: String, failBanner: String, resyncTurns: Boolean) {
        val myEpoch = connectionEpoch.get()
        viewModelScope.launch(Dispatchers.IO) {
            if (!PromptQueueApi.deleteQueuedPrompt(url, token, id) && myEpoch == connectionEpoch.get()) {
                refreshQueueForSession(sid)
                if (resyncTurns) syncActiveTurns()
                _state.update { it.copy(bannerMessage = failBanner, bannerSessionId = null) }
            }
        }
    }

    fun removeQueuedPrompt(id: String) {
        val s = _state.value
        val sid = s.sessionId ?: return
        val (_, remaining) = promptQueueStore.takeById(sid, id)
        _state.update { cur -> if (cur.sessionId == sid) cur.copy(queuedPrompts = remaining) else cur }
        if (id.startsWith("pending-")) {
            cancelledPendingQueueIds.add(id)
        } else if (s.url.isNotBlank()) {
            deleteRemoteQueuedPrompt(s.url, s.token, sid, id, "Couldn't remove queued prompt — synced with server", resyncTurns = false)
        }
    }

    fun editQueuedPrompt(id: String) {
        val s = _state.value
        val sid = s.sessionId ?: return
        val (item, remaining) = promptQueueStore.takeById(sid, id)
        if (item == null) return
        _state.update { cur ->
            if (cur.sessionId != sid) {
                cur
            } else {
                val merged = if (cur.composerDraft.isBlank()) item.text else "${item.text}\n${cur.composerDraft}"
                cur.copy(
                    composerDraft = merged, pendingImages = cur.pendingImages + item.images,
                    pendingResources = cur.pendingResources + item.resources, queuedPrompts = remaining,
                )
            }
        }
        if (id.startsWith("pending-")) {
            cancelledPendingQueueIds.add(id)
        } else if (s.url.isNotBlank()) {
            deleteRemoteQueuedPrompt(s.url, s.token, sid, id, "Queued prompt may have already started — synced with server", resyncTurns = true)
        }
    }

    fun sendQueuedPromptNow(id: String) {
        val s = _state.value
        if (s.serverHandshake?.isHardIncompatible() == true) return
        val sid = s.sessionId ?: return
        val (item, remaining) = promptQueueStore.takeById(sid, id)
        _state.update { cur -> if (cur.sessionId == sid) cur.copy(queuedPrompts = remaining) else cur }
        if (id.startsWith("pending-")) {
            cancelledPendingQueueIds.add(id)
            if (item != null && _state.value.sessionId == sid) {
                dispatchPromptInternal(item.text, item.audioClip, true, item.images, item.resources)
            }
            return
        }
        if (s.url.isNotBlank()) {
            val myEpoch = connectionEpoch.get()
            turnGeneration.incrementAndGet()
            activePromptOwner.set(null)
            activePromptJob?.cancel(SupersededPromptCancellationException())
            _state.update { cur -> if (cur.sessionId == sid) cur.copy(isGenerating = true, activityLabel = "Steering…") else cur }
            viewModelScope.launch(Dispatchers.IO) {
                if (!PromptQueueApi.sendQueuedPromptNow(s.url, s.token, id)) {
                    if (myEpoch != connectionEpoch.get()) return@launch
                    val mySeq = promptQueueStore.beginFetchSeq(sid)
                    val remoteQueue = PromptQueueApi.fetchQueue(s.url, s.token, sid)
                    if (myEpoch != connectionEpoch.get()) return@launch
                    val updatedQueue = if (remoteQueue != null) {
                        promptQueueStore.replaceSessionIfSeqMatches(sid, mySeq, remoteQueue)
                    } else {
                        item?.let { promptQueueStore.restoreItemIfAbsent(sid, it) }
                    }
                    _state.update { cur ->
                        SessionLifecycleReducers.applySendQueuedNowFailed(cur, sid, updatedQueue, syncedWithServer = remoteQueue != null)
                    }
                    syncActiveTurns()
                    stopTurnServiceIfIdle()
                }
            }
        }
    }

    private fun isReadyForPromptDispatch(state: RedstartUiState): Boolean =
        client != null && state.isConnected && state.sessionId != null && !pendingConnectActions.isConnectInFlight()

    @Suppress("LongParameterList")
    private fun tryEnqueueActivePrompt(
        trimmed: String, imagesToSend: List<PendingImageAttachment>, resourcesToSend: List<PromptResourceAttachment>,
        audioClip: RecordedAudioClip?, interrupt: Boolean, clearComposerDraft: Boolean = true, quickReply: ActiveQuickReplyContext? = null,
    ): Boolean {
        val s = _state.value
        val sid = s.sessionId ?: return false
        val isBusy = s.isGenerating || s.activeTurns.containsKey(sid)
        if (interrupt || !isBusy || !isReadyForPromptDispatch(s) || s.isLoadingSession) return false
        quickReply?.onClearNotification?.invoke()
        val (entry, nextQueue) = promptQueueStore.enqueue(sid, trimmed, imagesToSend, resourcesToSend, audioClip)
        if (clearComposerDraft) draftsBySession.remove(sid)
        _state.update { SessionLifecycleReducers.applyQueuedPrompt(it, sid, nextQueue, clearComposerDraft) }
        if (s.url.isNotBlank()) persistEnqueuedPromptAsync(s, sid, entry.id, trimmed, imagesToSend, resourcesToSend, audioClip, quickReply)
        else quickReply?.onDispatchSettled?.invoke()
        return true
    }

    @Suppress("LongParameterList")
    private fun persistEnqueuedPromptAsync(
        s: RedstartUiState, sid: String, entryId: String, trimmed: String,
        imagesToSend: List<PendingImageAttachment>, resourcesToSend: List<PromptResourceAttachment>,
        audioClip: RecordedAudioClip?, quickReply: ActiveQuickReplyContext?,
    ) {
        val myEpoch = connectionEpoch.get()
        val req = EnqueuePromptPayload(sid, s.activeAgentId, s.cwd, trimmed, imagesToSend, resourcesToSend, audioClip)
        val qrTracker = quickReply?.let { ActiveQuickReplyTracker(getApplication(), it) }
        val job = viewModelScope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            val createdId = PromptQueueApi.enqueuePrompt(s.url, s.token, req)
            val wasCancelledLocally = cancelledPendingQueueIds.remove(entryId)
            if (createdId == null && !wasCancelledLocally) qrTracker?.reportFailure(IllegalStateException("Couldn't queue follow-up")) else qrTracker?.markSucceeded()
            if (myEpoch != connectionEpoch.get()) return@launch
            when {
                wasCancelledLocally -> {
                    if (!createdId.isNullOrBlank()) PromptQueueApi.deleteQueuedPrompt(s.url, s.token, createdId)
                    refreshQueueForSession(sid)
                }
                createdId != null -> refreshQueueForSession(sid)
                else -> {
                    val (_, rem) = promptQueueStore.takeById(sid, entryId)
                    _state.update { SessionLifecycleReducers.applyEnqueuePromptFailed(it, sid, rem, trimmed, imagesToSend, resourcesToSend) }
                }
            }
        }
        qrTracker?.let { t -> job.invokeOnCompletion { t.onJobCompleted(it) } }
        job.start()
    }

    fun sendPrompt(text: String, audioClip: RecordedAudioClip? = null) { dispatchPromptInternal(text, audioClip, false, null, null) }

    private fun handleNotificationQuickReply(req: QuickReplyBroadcast): Boolean = NotificationQuickReply.dispatchFromViewModel(
        NotificationQuickReply.QuickReplyDispatchEnv(
            getApplication(), _state.value, viewModelScope,
            client?.let { c -> { sid, text, cwd -> c.sendPromptWithQueueModeAndCwd(sid, text, emptyList(), emptyList(), emptyList(), null, cwd) } },
            { reply, ctx -> dispatchPromptInternal(reply, null, false, emptyList(), emptyList(), clearComposerDraft = false, quickReply = ctx) },
            { sid -> _state.update { it.copy(sessionsAwaitingAttention = it.sessionsAwaitingAttention - sid) } },
            ::showBannerNotice, ::stopTurnServiceIfIdle,
        ),
        req,
    )

    private fun isStaleTurn(myTurnGen: Long, myEpoch: Long): Boolean =
        myTurnGen != turnGeneration.get() || myEpoch != connectionEpoch.get()

    @Suppress("LongParameterList")
    private fun dispatchPromptInternal(
        text: String, audioClip: RecordedAudioClip?, interruptOverride: Boolean,
        overrideImages: List<PendingImageAttachment>?, overrideResources: List<PromptResourceAttachment>?,
        clearComposerDraft: Boolean = true, quickReply: ActiveQuickReplyContext? = null,
    ): Boolean {
        val currentState = _state.value
        val interrupt = interruptOverride || currentState.busySendMode == BusySendMode.INTERRUPT
        val trimmed = text.trim()
        val imagesToSend = overrideImages ?: currentState.pendingImages
        val resourcesToSend = overrideResources ?: currentState.pendingResources
        if (!SessionLifecycleReducers.canDispatchPrompt(currentState, trimmed, imagesToSend, resourcesToSend, audioClip)) return false
        ElicitationReplyHelper.resolveComposerReply(currentState.items, trimmed, imagesToSend, resourcesToSend, audioClip)?.let { reply ->
            return handleComposerElicitationReply(currentState.sessionId, reply, clearComposerDraft, quickReply)
        }
        if (tryEnqueueActivePrompt(trimmed, imagesToSend, resourcesToSend, audioClip, interrupt, clearComposerDraft, quickReply)) return true

        val (activeClient, sessionId) = resolveReadyPromptTarget(currentState, text, audioClip, clearComposerDraft) ?: return false
        quickReply?.onClearNotification?.invoke()
        val wasGenerating = interrupt && (currentState.isGenerating || currentState.activeTurns.containsKey(sessionId))
        val myTurnGen = turnGeneration.incrementAndGet()
        if (wasGenerating) { activePromptOwner.set(null); activePromptJob?.cancel(SupersededPromptCancellationException()) }
        val owner = ActivePromptOwner(myTurnGen, sessionId).also { activePromptOwner.set(it) }
        val msgId = "u-${nextLocalId.getAndIncrement()}"
        val job = createPromptTurnJob(activeClient, owner, currentState.cwd, msgId, trimmed, imagesToSend, audioClip, resourcesToSend, wasGenerating, quickReply)
        activePromptJob = job
        prepareOptimisticPromptTurn(sessionId, msgId, trimmed, audioClip, imagesToSend, resourcesToSend, wasGenerating, clearComposerDraft)
        job.start()
        return true
    }

    private fun resolveReadyPromptTarget(
        state: RedstartUiState, text: String, audioClip: RecordedAudioClip?, clearComposerDraft: Boolean,
    ): Pair<RedstartClient, String>? {
        val activeClient = client
        val sessionId = state.sessionId
        if (!isReadyForPromptDispatch(state) || activeClient == null || sessionId == null) {
            if (clearComposerDraft) stagePromptForReconnect(state, text, audioClip)
            return null
        }
        if (state.isLoadingSession) {
            if (clearComposerDraft) showBannerNotice("Session is still loading — try sending again in a moment.")
            return null
        }
        return activeClient to sessionId
    }

    @Suppress("LongParameterList")
    private fun createPromptTurnJob(
        activeClient: RedstartClient, owner: ActivePromptOwner, sessionCwd: String, msgId: String, trimmed: String,
        imagesToSend: List<PendingImageAttachment>, audioClip: RecordedAudioClip?, resourcesToSend: List<PromptResourceAttachment>,
        wasGenerating: Boolean, quickReply: ActiveQuickReplyContext? = null,
    ): Job {
        val myEpoch = connectionEpoch.get(); val myTurnGen = owner.turnGen; val sessionId = owner.sessionId
        val qrTracker = quickReply?.let { ActiveQuickReplyTracker(getApplication(), it) }
        val job = viewModelScope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            val queueMode = if (wasGenerating) "steer" else null
            val outcome = executePromptWithRetries(
                activeClient, sessionId, sessionCwd, trimmed, imagesToSend, audioClip, resourcesToSend, myTurnGen, myEpoch, queueMode,
            )
            if (outcome.error != null) qrTracker?.reportFailure(outcome.error) else qrTracker?.markSucceeded()
            if (isStaleTurn(myTurnGen, myEpoch) || outcome.acceptedAsync) return@launch
            val succeeded = handlePromptErrorIfAny(outcome.error, sessionId, msgId, trimmed, imagesToSend, resourcesToSend, myTurnGen, myEpoch)
            finalizePromptTurn(activeClient, owner, succeeded, outcome.stopReason, myEpoch)
        }
        qrTracker?.let { t -> job.invokeOnCompletion { t.onJobCompleted(it) } }
        return job
    }

    private fun stagePromptForReconnect(currentState: RedstartUiState, text: String, audioClip: RecordedAudioClip?) {
        if (currentState.url.isBlank()) return
        pendingPromptAfterConnect = QueuedPrompt(text, audioClip, currentState.url.trim(), currentState.sessionId)
        _state.update { it.copy(composerDraft = "", bannerMessage = "Resuming session…", bannerSessionId = null) }
        if (!pendingConnectActions.isConnectInFlight() && connectJob?.isActive != true) {
            reconnectCoordinator.cancel(resetAttempts = true)
            connect(currentState.url, currentState.cwd, currentState.token, currentState.hostName, currentState.sessionId, false)
        }
    }

    private fun prepareOptimisticPromptTurn(
        sessionId: String,
        msgId: String,
        trimmed: String,
        audioClip: RecordedAudioClip?,
        imagesToSend: List<PendingImageAttachment>,
        resourcesToSend: List<PromptResourceAttachment>,
        wasGenerating: Boolean,
        clearComposerDraft: Boolean = true,
    ) {
        cancelIdleBackgroundIndexing()
        voiceCoordinator.onTurnStarted()
        lastServiceStatus = null
        turnStartedAtMs = System.currentTimeMillis()
        turnStartUsedTokens = _state.value.usedTokens
        synchronized(turnToolCallIds) { turnToolCallIds.clear() }
        turnThoughtChars.set(0)
        turnOutputChars.set(0)
        thoughtStartedAtMs.set(0L)
        val label = if (wasGenerating) "Steering…" else "Thinking…"
        val displayBody = SessionHistoryReconciler.buildPromptDisplayBody(trimmed, audioClip, imagesToSend, resourcesToSend)
        if (clearComposerDraft) draftsBySession.remove(sessionId)
        _state.update { SessionLifecycleReducers.applyOptimisticPromptTurn(it, label, msgId, displayBody, imagesToSend.size, clearComposerDraft) }
        startTurnService(label, allowFromNotificationAction = !clearComposerDraft)
        voiceCoordinator.syncDrivingModeState()
    }

    @Suppress("LongParameterList")
    private suspend fun executePromptWithRetries(
        activeClient: RedstartClient,
        sessionId: String,
        sessionCwd: String,
        trimmed: String,
        imagesToSend: List<PendingImageAttachment>,
        audioClip: RecordedAudioClip?,
        resourcesToSend: List<PromptResourceAttachment>,
        myTurnGen: Long,
        myEpoch: Long,
        queueMode: String? = null,
    ): PromptExecutionOutcome {
        val wireImages = imagesToSend.map { PromptImageAttachment(it.mimeType, it.dataBase64) }
        val wireAudio = listOfNotNull(audioClip?.attachment)
        val res = runCatching {
            activeClient.sendPromptWithQueueModeAndCwd(
                sessionId, trimmed, wireImages, wireAudio, resourcesToSend, queueMode, sessionCwd.takeIf { it.isNotBlank() },
            )
        }
        return resolvePromptExecutionOutcome(res, isStaleTurn(myTurnGen, myEpoch))
    }

    @Suppress("LongParameterList")
    private fun handlePromptErrorIfAny(
        lastError: Throwable?,
        sessionId: String,
        msgId: String,
        trimmed: String,
        imagesToSend: List<PendingImageAttachment>,
        resourcesToSend: List<PromptResourceAttachment>,
        myTurnGen: Long,
        myEpoch: Long,
    ): Boolean {
        if (lastError == null) return true
        if (isStaleTurn(myTurnGen, myEpoch)) return false
        if (SessionHistoryReconciler.isTransientBusyError(lastError.message)) {
            _state.update { cur ->
                if (cur.sessionId != sessionId || isStaleTurn(myTurnGen, myEpoch)) cur
                else cur.copy(
                    items = cur.items.filterNot { it.id == msgId },
                    composerDraft = cur.composerDraft.ifBlank { trimmed },
                    pendingImages = cur.pendingImages.ifEmpty { imagesToSend },
                    pendingResources = cur.pendingResources.ifEmpty { resourcesToSend },
                    bannerMessage = "Previous turn is still wrapping up — try sending again in a moment.",
                    bannerSessionId = null,
                )
            }
        } else {
            val errId = "e-${nextLocalId.getAndIncrement()}"
            _state.update { cur ->
                if (cur.sessionId != sessionId || isStaleTurn(myTurnGen, myEpoch)) cur
                else cur.copy(items = cur.items + TimelineItem.Chat(id = errId, sender = "Error", body = lastError.message ?: "Prompt failed"))
            }
        }
        return false
    }

    private fun snapshotCompletedTurnStats(): Pair<TurnStats, Long?> {
        val stats = SessionHistoryReconciler.buildTurnStats(
            elapsedMs = System.currentTimeMillis() - turnStartedAtMs,
            startTok = turnStartUsedTokens,
            endTok = _state.value.usedTokens,
            thoughtChars = turnThoughtChars.get(),
            outputChars = turnOutputChars.get(),
            toolCalls = synchronized(turnToolCallIds) { turnToolCallIds.size },
        )
        val startedThought = thoughtStartedAtMs.getAndSet(0L)
        val thoughtMs = if (startedThought > 0L) (System.currentTimeMillis() - startedThought).coerceAtLeast(100L) else null
        return stats to thoughtMs
    }

    private suspend fun finalizePromptTurn(
        activeClient: RedstartClient,
        owner: ActivePromptOwner,
        succeeded: Boolean,
        stopReason: String?,
        myEpoch: Long,
    ) {
        val myTurnGen = owner.turnGen
        val sessionId = owner.sessionId
        if (isStaleTurn(myTurnGen, myEpoch)) return
        activePromptOwner.compareAndSet(owner, null)
        val completedNormally = succeeded && !isNonRelistenStopReason(stopReason)
        val (stats, thoughtMs) = snapshotCompletedTurnStats()
        var wasStillActive = false
        var applied = false
        _state.update { cur ->
            when {
                isStaleTurn(myTurnGen, myEpoch) -> {
                    wasStillActive = false
                    applied = false
                    cur
                }
                cur.sessionId == sessionId -> {
                    wasStillActive = true
                    applied = true
                    SessionHistoryReconciler.applyCompletedStats(cur, stats, thoughtMs)
                }
                else -> {
                    wasStillActive = false
                    applied = true
                    if (completedNormally) cur.copy(sessionsAwaitingAttention = cur.sessionsAwaitingAttention + sessionId) else cur
                }
            }
        }
        if (!applied || isStaleTurn(myTurnGen, myEpoch)) return
        if (wasStillActive) {
            voiceCoordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = completedNormally)
        }
        stopTurnServiceIfIdle()
        if (completedNormally) RedstartNotifications.notifyCompletedTurnFromTimeline(getApplication(), sessionTitleFor(sessionId), _state.value.items, sessionId, wasStillActive)
        refreshAfterTurnFinished(activeClient, sessionId, succeeded, myEpoch)
    }

    private suspend fun refreshAfterTurnFinished(
        activeClient: RedstartClient,
        sessionId: String,
        succeeded: Boolean,
        myEpoch: Long,
    ) {
        val refreshed = runCatching { activeClient.listSessionsParsed() }.getOrDefault(emptyList())
        if (myEpoch == connectionEpoch.get() && refreshed.isNotEmpty()) {
            _state.update { cur -> cur.copy(sessions = mergeSessionsPreservingActive(refreshed, cur.sessions, cur.sessionId, cur.cwd)) }
        }
        if (succeeded && _state.value.sessionId == sessionId) refreshQueueForSession(sessionId)
    }

    fun setConfigOption(configId: String, value: String) {
        val activeClient = client ?: return
        val sessionId = _state.value.sessionId ?: return
        val myEpoch = connectionEpoch.get()
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                activeClient.setConfigOption(sessionId, configId, value)
            }.onSuccess {
                if (myEpoch != connectionEpoch.get()) return@launch
                _state.update { cur ->
                    if (cur.sessionId != sessionId) cur
                    else cur.copy(configOptions = AgentDialectHelpers.applyConfigOptionValue(cur.configOptions, configId, value))
                }
            }.onFailure { err ->
                if (err is CancellationException) throw err
                if (myEpoch == connectionEpoch.get()) {
                    _state.update { it.copy(bannerMessage = "Failed to update setting: ${err.message}") }
                }
            }
        }
    }

    fun cancelActiveTurn(onSettled: (() -> Unit)? = null) {
        voiceCoordinator.stopSpeaking()
        val activeClient = client
        val sessionId = _state.value.sessionId
        if (activeClient == null || sessionId == null) {
            stopTurnServiceIf { !NotificationQuickReply.hasActiveBackgroundReplies() }
            onSettled?.invoke()
            return
        }
        if (onSettled == null) stopTurnServiceIf { !NotificationQuickReply.hasActiveBackgroundReplies() }
        val myEpoch = connectionEpoch.get(); val myTurnGen = turnGeneration.get()
        val job = viewModelScope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            runCatching { activeClient.cancelTurn(sessionId) }.onFailure { if (it is CancellationException) throw it }
            if (isStaleTurn(myTurnGen, myEpoch)) return@launch
            _state.update { cur ->
                if (isStaleTurn(myTurnGen, myEpoch)) cur
                else if (cur.sessionId != sessionId) cur.copy(activeTurns = cur.activeTurns - sessionId)
                else cur.copy(
                    isGenerating = false, activityLabel = null, activeTurns = cur.activeTurns - sessionId,
                    planSteps = SessionHistoryReconciler.finalizePlanSteps(cur.planSteps, "cancelled"),
                )
            }
            voiceCoordinator.syncDrivingModeState()
            stopTurnServiceIfIdle()
        }
        if (onSettled != null) job.invokeOnCompletion { stopTurnServiceIfIdle(); onSettled() }
        job.start()
    }

    private fun sameSessionContext(epoch: Long, selectGen: Long, sessionId: String?): Boolean =
        epoch == connectionEpoch.get() && selectGen == selectSessionGen.get() && _state.value.sessionId == sessionId

    private fun launchInteractiveResponse(
        rpc: suspend () -> Unit,
        onSettled: (() -> Unit)? = null,
        onFailure: ((Throwable) -> Unit)? = null,
        revert: (RedstartUiState, Throwable) -> RedstartUiState,
    ) {
        val myEpoch = connectionEpoch.get(); val mySelectGen = selectSessionGen.get(); val targetSid = _state.value.sessionId
        val settled = java.util.concurrent.atomic.AtomicBoolean(false)
        val job = viewModelScope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            runCatching { rpc() }.onSuccess { settled.set(true) }.onFailure { err ->
                if (err is CancellationException) throw err
                settled.set(true); onFailure?.invoke(err)
                var reverted = false
                _state.update { cur ->
                    val same = myEpoch == connectionEpoch.get() && mySelectGen == selectSessionGen.get() && cur.sessionId == targetSid
                    reverted = same
                    if (same) revert(cur, err) else cur
                }
                if (reverted && sameSessionContext(myEpoch, mySelectGen, targetSid)) {
                    voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, resetInteractiveAnnouncement = true)
                }
            }
        }
        if (onSettled != null || onFailure != null) job.invokeOnCompletion { c -> if (c is CancellationException && !settled.get()) onFailure?.invoke(c); onSettled?.invoke() }
        job.start()
    }

    fun respondToElicitation(
        requestIdJson: String, action: String, contentJson: String?,
        onSettled: (() -> Unit)? = null, onFailure: ((Throwable) -> Unit)? = null,
    ) {
        val activeClient = client ?: run { onFailure?.invoke(IllegalStateException("Not connected")); onSettled?.invoke(); return }
        _state.update { ElicitationStateReducers.resolveElicitation(it, requestIdJson, action) }
        voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
        launchInteractiveResponse({ activeClient.respondElicitation(requestIdJson, action, contentJson) }, onSettled, onFailure) { cur, err ->
            ElicitationStateReducers.revertElicitationResolution(cur, requestIdJson, "Failed sending response: ${formatError(err)}")
        }
    }

    private fun submitPermissionResponse(requestId: ULong, rpc: suspend () -> Unit) =
        launchInteractiveResponse(rpc) { cur, err ->
            ElicitationStateReducers.revertPermissionResolution(cur, requestId, "Failed sending permission response: ${formatError(err)}")
        }

    fun respondToPermission(
        requestId: ULong, option: PermissionOption?, answers: Map<String, String> = emptyMap(),
        onSettled: (() -> Unit)? = null, onFailure: ((Throwable) -> Unit)? = null,
    ) {
        RedstartNotifications.dismissPermissionNotification(getApplication(), requestId)
        val activeClient = client ?: run { onFailure?.invoke(IllegalStateException("Not connected")); onSettled?.invoke(); return }
        _state.update { ElicitationStateReducers.resolvePermission(it, requestId, option, answers) }
        voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
        launchInteractiveResponse(
            rpc = {
                if (answers.isNotEmpty()) activeClient.respondPermissionWithAnswers(requestId, option?.optionId, answers)
                else activeClient.respondPermission(requestId, option?.optionId)
            },
            onSettled = onSettled,
            onFailure = onFailure,
        ) { cur, err -> ElicitationStateReducers.revertPermissionResolution(cur, requestId, "Failed sending permission response: ${formatError(err)}") }
    }

    fun respondToPermissionById(requestId: ULong, optionId: String?, onSettled: (() -> Unit)? = null) {
        val existing = _state.value.items.filterIsInstance<TimelineItem.Permission>().firstOrNull { it.requestId == requestId }
        val matchedOption = optionId?.let { id -> existing?.options?.firstOrNull { it.optionId == id } }
        if (matchedOption != null || optionId == null) { respondToPermission(requestId, matchedOption, onSettled = onSettled); return }
        RedstartNotifications.dismissPermissionNotification(getApplication(), requestId)
        val activeClient = client ?: run { onSettled?.invoke(); return }
        _state.update { ElicitationStateReducers.markPermissionApproved(it, requestId) }
        voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
        launchInteractiveResponse({ activeClient.respondPermission(requestId, optionId) }, onSettled) { cur, err ->
            ElicitationStateReducers.revertPermissionResolution(cur, requestId, "Failed sending permission response: ${formatError(err)}")
        }
    }

    private fun beginReplayBuffer(sessionId: String? = null) = replayBuffer.begin(sessionId)

    private fun commitSnapshotFromReplay(
        sessionId: String,
        snapshot: SessionSnapshotUi,
        myGen: Long,
        myEpoch: Long,
    ): Boolean = replayBuffer.commitSnapshot(_state, sessionId, snapshot) {
        myGen == selectSessionGen.get() && myEpoch == connectionEpoch.get()
    }

    private fun commitReconciledFromReplay(
        sessionId: String,
        useReplay: Boolean,
        persistedHistory: SessionHistoryUi?,
        myGen: Long,
        myEpoch: Long,
    ): List<TimelineItem>? = replayBuffer.commitReconciled(_state, sessionId, useReplay, persistedHistory) {
        myGen == selectSessionGen.get() && myEpoch == connectionEpoch.get()
    }

    private fun discardReplayBuffer(onlyIfSessionId: String? = null) = replayBuffer.discard(onlyIfSessionId)

    private fun mutateTimeline(
        eventSessionId: String = "",
        clearsBufferedTurnFinished: Boolean = false,
        mutator: (MutableList<TimelineItem>) -> Unit,
        uiUpdater: (RedstartUiState, List<TimelineItem>) -> RedstartUiState = { cur, list -> cur.copy(items = list) },
    ) {
        val shouldNotifyTurnActivity = clearsBufferedTurnFinished && !replayBuffer.isBuffering
        val wasGenerating = _state.value.isGenerating
        replayBuffer.mutateTimeline(_state, eventSessionId, clearsBufferedTurnFinished, mutator, uiUpdater)
        if (shouldNotifyTurnActivity) voiceCoordinator.onIncomingTurnActivity(wasGenerating)
    }

    private fun matchesActiveSession(eventSessionId: String): Boolean {
        val current = _state.value.sessionId ?: return false
        return eventSessionId.isBlank() || current == eventSessionId
    }

    private fun handleServerHandshakeEvent(epoch: Long, handshake: uniffi.redstart_core.ServerHandshakeEventInfo) {
        var hardIncompatible = false
        _state.update {
            if (!clientHolder.isEpochCurrent(epoch, connectionEpoch::get)) it
            else { hardIncompatible = handshake.isHardIncompatible(); SessionLifecycleReducers.applyServerHandshake(it, handshake) }
        }
        if (hardIncompatible) { reconnectCoordinator.cancel(resetAttempts = true); voiceCoordinator.exitDrivingMode(); voiceCoordinator.stopActiveVoice() }
    }

    private fun handleEvent(epoch: Long, event: RedstartEvent) {
        if (epoch != connectionEpoch.get()) return
        when (event) {
            is RedstartEvent.ConnectionChanged -> {
                val (label, connected, errMsg) = when (val s = event.state) {
                    ConnectionState.Disconnected -> Triple("Disconnected", false, null)
                    ConnectionState.Connecting -> Triple("Connecting…", false, null)
                    ConnectionState.Connected -> Triple("Connected", true, null)
                    is ConnectionState.Error -> Triple("Connection failed", false, s.message)
                }
                if (connected) {
                    clientHolder.clearEpochDisconnected(epoch)
                } else if (event.state is ConnectionState.Disconnected || event.state is ConnectionState.Error) {
                    clientHolder.markEpochDisconnected(epoch)
                }
                _state.update {
                    if (epoch != connectionEpoch.get()) {
                        it
                    } else {
                        SessionLifecycleReducers.applyConnectionChanged(
                            current = it,
                            label = label,
                            connected = connected,
                            errMsg = errMsg,
                            connectInFlight = pendingConnectActions.isConnectInFlight(),
                            suppressErrorDialog = suppressErrorDialog,
                        )
                    }
                }
                if (!connected) {
                    voiceCoordinator.cancelPushToTalk()
                    stopTurnService()
                }
                if (event.state is ConnectionState.Disconnected && epoch == connectionEpoch.get()) {
                    scheduleAutoReconnect()
                }
            }
            is RedstartEvent.AgentInitialized -> {
                _state.update {
                    if (!clientHolder.isEpochLive(epoch, connectionEpoch::get)) {
                        it
                    } else {
                        it.copy(
                            connectionState = "${event.name} ${event.version}",
                            isConnected = if (pendingConnectActions.isConnectInFlight()) it.isConnected else true,
                        )
                    }
                }
            }
            is RedstartEvent.ServerHandshakeUpdated -> handleServerHandshakeEvent(epoch, event.handshake)
            is RedstartEvent.AgentCapabilitiesUpdated -> _state.update {
                if (!clientHolder.isEpochLive(epoch, connectionEpoch::get)) it else it.copy(agentCapabilities = event.capabilities)
            }
            is RedstartEvent.UserTextDelta -> {
                if (bgIndexer.captureChunk(event.sessionId, "You", event.text)) return
                if (!matchesActiveSession(event.sessionId)) return
                if (!replayBuffer.isBuffering) voiceCoordinator.clearTurnSpeechSuppression()
                val newId = "u-${nextLocalId.getAndIncrement()}"
                mutateTimeline(
                    eventSessionId = event.sessionId,
                    mutator = { list ->
                        val last = list.lastOrNull()
                        if (last is TimelineItem.Chat && last.sender == "You") {
                            list[list.lastIndex] = last.copy(body = last.body + event.text)
                        } else {
                            replayBuffer.clearBufferedPlanIfBuffering()
                            list.add(TimelineItem.Chat(id = newId, sender = "You", body = event.text))
                        }
                    },
                )
            }
            is RedstartEvent.TextDelta -> {
                if (bgIndexer.captureChunk(event.sessionId, "Agent", event.text)) return
                if (!matchesActiveSession(event.sessionId)) return
                val isGen = _state.value.isGenerating
                if (isGen) {
                    turnOutputChars.addAndGet(event.text.length)
                    updateTurnServiceStatus("Responding…")
                }
                val startedThought = thoughtStartedAtMs.getAndSet(0L)
                val finishedThoughtMs = if (startedThought > 0L) {
                    (System.currentTimeMillis() - startedThought).coerceAtLeast(100L)
                } else {
                    null
                }
                val newId = "a-${nextLocalId.getAndIncrement()}"
                mutateTimeline(
                    eventSessionId = event.sessionId,
                    clearsBufferedTurnFinished = true,
                    mutator = { list ->
                        val last = list.lastOrNull()
                        if (last is TimelineItem.Chat && last.sender == "Agent") {
                            list[list.lastIndex] = last.copy(
                                body = last.body + event.text,
                                thoughtDurationMs = last.thoughtDurationMs ?: finishedThoughtMs,
                            )
                        } else {
                            list.add(
                                TimelineItem.Chat(
                                    id = newId,
                                    sender = "Agent",
                                    body = event.text,
                                ),
                            )
                        }
                    },
                    uiUpdater = { current, list ->
                        current.copy(
                            items = list,
                            isGenerating = true,
                            activityLabel = "Responding…",
                        )
                    },
                )
                if (!replayBuffer.isBuffering && matchesActiveSession(event.sessionId)) voiceCoordinator.appendResponseChunk(event.text)
            }
            is RedstartEvent.ThoughtDelta -> {
                if (!matchesActiveSession(event.sessionId)) return
                if (_state.value.isGenerating) {
                    turnThoughtChars.addAndGet(event.text.length)
                    thoughtStartedAtMs.compareAndSet(0L, System.currentTimeMillis())
                }
                val newId = "a-${nextLocalId.getAndIncrement()}"
                mutateTimeline(
                    eventSessionId = event.sessionId,
                    clearsBufferedTurnFinished = true,
                    mutator = { list ->
                        val last = list.lastOrNull()
                        if (last is TimelineItem.Chat && last.sender == "Agent") {
                            list[list.lastIndex] = last.copy(thought = last.thought + event.text)
                        } else {
                            list.add(
                                TimelineItem.Chat(
                                    id = newId,
                                    sender = "Agent",
                                    body = "",
                                    thought = event.text,
                                ),
                            )
                        }
                    },
                    uiUpdater = { current, list ->
                        current.copy(
                            items = list,
                            isGenerating = true,
                            activityLabel = "Thinking…",
                        )
                    },
                )
            }
            is RedstartEvent.ToolCall -> {
                val isActive = matchesActiveSession(event.sessionId)
                val effectiveStatusHint = event.status.ifBlank { "in_progress" }
                val effectiveTitleHint = event.title.ifBlank { "Tool call" }
                val isQuestionTool = isAskQuestionToolTitle(effectiveTitleHint)
                val isAwaitingQuestion = isQuestionTool &&
                    (effectiveStatusHint == "in_progress" || effectiveStatusHint == "pending")
                if (isAwaitingQuestion && !replayBuffer.isBuffering && !bgIndexer.isIndexing(event.sessionId)) {
                    if (notifiedQuestionToolIds.add(event.toolCallId)) {
                        val parsedQuestion = parseAskQuestionDetail(event.detail)?.firstOrNull()?.question
                        val preview = parsedQuestion ?: "Agent is waiting for your answer."
                        val titleForSession = sessionTitleFor(event.sessionId)
                        RedstartNotifications.notifyAwaitingResponse(getApplication(), event.sessionId, titleForSession, preview, true, isActive, allowQuickReply = isActive)
                        if (!isActive) {
                            _state.update { ElicitationStateReducers.applyBackgroundAttention(it, event.sessionId, titleForSession, "needs your answer", "", showBgBanner()) }
                        } else if (_state.value.isGenerating) {
                            updateTurnServiceStatus("Waiting for your answer…")
                        }
                    }
                }
                if (!isActive) return
                val extractedPlan = extractPlanStepsFromTool(effectiveTitleHint, event.detail)
                if (extractedPlan != null) {
                    if (!replayBuffer.bufferPlanIfReplaying(extractedPlan)) {
                        val wasGenerating = _state.value.isGenerating
                        _state.update {
                            it.copy(
                                planSteps = extractedPlan,
                                isGenerating = true,
                                activityLabel = "Working…",
                            )
                        }
                        voiceCoordinator.onIncomingTurnActivity(wasGenerating)
                    }
                    if (isChecklistToolTitle(effectiveTitleHint)) {
                        return
                    }
                }
                val isGen = _state.value.isGenerating
                if (isGen) {
                    synchronized(turnToolCallIds) { turnToolCallIds.add(event.toolCallId) }
                }
                val existingTool = _state.value.items.filterIsInstance<TimelineItem.Tool>().firstOrNull { it.toolCallId == event.toolCallId }
                val nextToolActivity = AgentDialectHelpers.resolveToolCallActivity(existingTool?.title, event.title, event.status)
                if (isGen && !isQuestionTool && nextToolActivity != null && nextToolActivity.startsWith("Running ")) {
                    updateTurnServiceStatus(nextToolActivity)
                }
                mutateTimeline(
                    eventSessionId = event.sessionId,
                    clearsBufferedTurnFinished = true,
                    mutator = { ElicitationStateReducers.upsertToolCallItem(it, event) },
                    uiUpdater = { current, list ->
                        current.copy(items = list, isGenerating = true, activityLabel = nextToolActivity ?: current.activityLabel)
                    },
                )
            }
            is RedstartEvent.PlanUpdate -> {
                if (!matchesActiveSession(event.sessionId)) return
                if (!replayBuffer.bufferPlanIfReplaying(event.steps)) {
                    _state.update { it.copy(planSteps = event.steps) }
                }
            }
            is RedstartEvent.AvailableCommands -> {
                if (bgIndexer.activeSessionId != null) return
                _state.update { it.copy(slashCommands = ElicitationStateReducers.normalizeSlashCommands(event.commands)) }
            }
            is RedstartEvent.ConfigOptionsUpdated -> {
                if (bgIndexer.activeSessionId != null) return
                _state.update { it.copy(configOptions = event.options) }
            }
            is RedstartEvent.UsageUpdated -> {
                if (bgIndexer.activeSessionId != null) return
                _state.update { SessionLifecycleReducers.applyUsageEvent(it, event) }
            }
            is RedstartEvent.SessionInfoUpdated -> {
                _state.update { cur ->
                    cur.copy(sessions = AgentDialectHelpers.applySessionTitleUpdate(cur.sessions, event.sessionId, event.title, cur.cwd))
                }
            }
            is RedstartEvent.CurrentModeUpdated -> {
                if (bgIndexer.activeSessionId != null || !matchesActiveSession(event.sessionId)) return
                _state.update { cur ->
                    cur.copy(configOptions = AgentDialectHelpers.applyConfigOptionValue(cur.configOptions, "mode", event.modeId))
                }
            }
            is RedstartEvent.TurnFinished -> {
                if (bgIndexer.isIndexing(event.sessionId)) return
                if (!matchesActiveSession(event.sessionId)) {
                    if (!replayBuffer.isBuffering && event.sessionId.isNotBlank()) {
                        val titleForSession = sessionTitleFor(event.sessionId)
                        val showBanner = TurnActionBridge.isAppInForeground && showBgBanner()
                        _state.update { ElicitationStateReducers.applyBackgroundAttention(it, event.sessionId, titleForSession, "is waiting for your response", "", showBanner) }
                        RedstartNotifications.notifyAwaitingResponse(
                            context = getApplication(),
                            sessionId = event.sessionId,
                            sessionTitle = titleForSession,
                            messagePreview = "Agent finished and is waiting for your response.",
                            isQuestion = false,
                            isActiveSession = false,
                        )
                    }
                    syncActiveTurns()
                    return
                }
                val sid = event.sessionId.ifBlank { _state.value.sessionId.orEmpty() }
                val bufferedTurnFinish = replayBuffer.recordTurnFinishedIfBuffering(sid, event.stopReason)
                if (!bufferedTurnFinish) {
                    val snapshot = _state.value.items
                    if (sid.isNotBlank()) {
                        viewModelScope.launch(Dispatchers.IO) { searchIndex.indexSession(sid, snapshot) }
                    }
                    _state.update { current -> SessionHistoryReconciler.applyTurnFinished(current, event.stopReason) }
                }
                voiceCoordinator.flushResponseSpeechAndMaybeRelisten(
                    allowAutoRelisten = !bufferedTurnFinish && !isNonRelistenStopReason(event.stopReason),
                )
                refreshWorkspace()
                refreshSessions()
                syncActiveTurns()
                if (sid.isNotBlank()) refreshQueueForSession(sid)
                stopTurnServiceIfIdle()
            }
            is RedstartEvent.PermissionRequest -> {
                if (bgIndexer.isIndexing(event.sessionId)) return
                val isActive = event.sessionId.isBlank() || matchesActiveSession(event.sessionId)
                val approveOption = ElicitationStateReducers.selectQuickApproveOption(event.options)
                val titleForSession = event.sessionId.takeIf { it.isNotBlank() }?.let(::sessionTitleFor)
                RedstartNotifications.notifyPermissionRequest(
                    context = getApplication(),
                    requestId = event.requestId,
                    title = event.title,
                    approveOptionId = approveOption?.optionId,
                    approveLabel = approveOption?.name?.take(18) ?: "Approve",
                    sessionId = event.sessionId.takeIf { it.isNotBlank() },
                    sessionTitle = titleForSession,
                    isActiveSession = isActive,
                )
                if (!isActive && event.sessionId.isNotBlank()) {
                    _state.update { ElicitationStateReducers.applyBackgroundAttention(it, event.sessionId, titleForSession ?: "Session", "needs approval", event.title, showBgBanner()) }
                    return
                }
                if (_state.value.isGenerating) {
                    updateTurnServiceStatus("Waiting for approval…")
                }
                val permItem = TimelineItem.Permission(
                    id = "p-${event.requestId}-${nextLocalId.getAndIncrement()}",
                    requestId = event.requestId,
                    title = event.title,
                    options = event.options,
                    questions = event.questions,
                )
                mutateTimeline(
                    eventSessionId = event.sessionId,
                    clearsBufferedTurnFinished = true,
                    mutator = { list -> ElicitationStateReducers.upsertPermissionItem(list, permItem) },
                    uiUpdater = { current, list ->
                        current.copy(isGenerating = true, activityLabel = "Waiting for input…", hapticEventSeq = current.hapticEventSeq + 1, items = list)
                    },
                )
                voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true)
            }
            is RedstartEvent.ElicitationRequest -> handleElicitationRequest(event)
            is RedstartEvent.ElicitationCompleted -> {
                if (bgIndexer.isIndexing(event.sessionId) || !matchesActiveSession(event.sessionId)) return
                replayBuffer.recordElicitationCompleted(_state, event.sessionId, event.elicitationId)
                voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
            }
            is RedstartEvent.PromptQueueUpdated -> handlePushQueueUpdate(event)
            is RedstartEvent.SessionCompacted -> {
                if (bgIndexer.isIndexing(event.sessionId) || !matchesActiveSession(event.sessionId)) return
                val cmpId = "cmp-${nextLocalId.getAndIncrement()}"
                mutateTimeline(eventSessionId = event.sessionId, mutator = { ElicitationStateReducers.appendCompactionDivider(it, cmpId, event.summary, event.freedTokens) }, uiUpdater = { cur, list -> cur.copy(items = list) })
            }
            is RedstartEvent.SubagentUpdated -> {
                if (bgIndexer.isIndexing(event.sessionId) || !matchesActiveSession(event.sessionId)) return
                val saId = "sa-${event.subagentId}-${nextLocalId.getAndIncrement()}"
                mutateTimeline(eventSessionId = event.sessionId, mutator = { ElicitationStateReducers.upsertSubagentItem(it, saId, event) }, uiUpdater = { cur, list -> cur.copy(items = list) })
            }
            is RedstartEvent.AuthCapabilitiesUpdated -> _state.update { it.copy(authSupportsLogout = event.supportsLogout, authMethods = event.methods) }
            is RedstartEvent.AuthRequired -> {
                if (bgIndexer.activeSessionId != null) return
                _state.update { it.copy(pendingAuthPrompt = PendingAuthPrompt(event.message, event.methods.ifEmpty { it.authMethods }), hapticEventSeq = it.hapticEventSeq + 1) }
                if (!TurnActionBridge.isAppInForeground) {
                    RedstartNotifications.notifyTurnCompleted(getApplication(), "Authentication required", event.message)
                }
            }
            is RedstartEvent.ProtocolError -> {
                if (bgIndexer.activeSessionId != null) return
                val peId = "pe-${nextLocalId.getAndIncrement()}"
                _state.update { current ->
                    current.copy(
                        items = current.items + TimelineItem.Chat(
                            id = peId,
                            sender = "Protocol",
                            body = event.message,
                        ),
                    )
                }
            }
            is RedstartEvent.RawNotification -> {
                handleRawPhoneAction(event.json)
            }
        }
    }

    private fun handleRawPhoneAction(rawJson: String) {
        val obj = runCatching { JSONObject(rawJson) }.getOrNull() ?: return
        ElicitationReplyHelper.parseInteractiveResolved(obj)?.let { (sid, kind, reqIdJson) ->
            if (kind == "permission") {
                reqIdJson.trim('"').toULongOrNull()?.let {
                    RedstartNotifications.dismissPermissionNotification(getApplication(), it)
                }
            }
            if (sid.isBlank() || matchesActiveSession(sid)) {
                replayBuffer.recordInteractiveResolved(_state, sid, kind, reqIdJson)
                voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, clearSpeechSuppression = true)
            }
            return
        }
        if (obj.optString("method") != "redstart/phone_action") return
        val params = obj.optJSONObject("params") ?: return
        when (params.optString("action")) {
            "notify" -> {
                val title = params.optString("title", "Redstart")
                val body = params.optString("body", "")
                val sid = params.optString("sessionId").takeIf { it.isNotBlank() }
                val isActive = sid != null && matchesActiveSession(sid)
                val fg = TurnActionBridge.isAppInForeground
                _state.update { SessionForegroundSync.applyNotifyBanner(it, title, body, sid, isActive, fg, !showBgBanner()) }
                when {
                    sid != null -> {
                        RedstartNotifications.notifyAwaitingResponse(getApplication(), sid, title, body, false, isActive)
                        refreshSessions()
                        refreshSchedules()
                    }
                    fg -> RedstartHaptics.vibrateAttention(getApplication())
                    else -> RedstartNotifications.notifyTurnCompleted(getApplication(), title, body)
                }
            }
            "turn_finished" -> onRemoteTurnFinished(params)
            "active_turns_changed" -> {
                syncActiveTurns()
                val targetSid = params.optString("sessionId")
                val hasLocal = hasActiveLocalPromptFor(targetSid)
                if (targetSid.isNotBlank() && targetSid == _state.value.sessionId && !hasLocal) refreshCurrentSessionSnapshotSilently()
            }
            "refresh_sessions" -> {
                refreshSessions()
                syncActiveTurns()
            }
            "refresh_schedules" -> refreshSchedules()
            "refresh_queue" -> refreshQueueForSession(params.optString("sessionId").ifBlank { _state.value.sessionId })
            "queued_dispatched" -> onQueuedPromptDispatched(params)
            "steer_failed" -> {
                _state.update { SessionLifecycleReducers.applySteerFailed(it, params.optString("sessionId"), params.optString("error", "Prompt could not be delivered.")) }
                stopTurnServiceIfIdle()
                syncActiveTurns()
            }
            "refresh_state" -> viewModelScope.launch(Dispatchers.IO) {
                val s = _state.value
                if (s.url.isNotBlank()) {
                    applyRemoteBusySendMode(
                        runCatching { WorkspaceClient.fetchClientState(s.url, s.token) }.getOrNull()?.busySendMode,
                    )
                }
            }
            else -> applyPhoneBridgeEvent(params)
        }
    }

    private fun applyPhoneBridgeEvent(params: JSONObject) {
        val ev = parsePhoneBridgeEvent(params) ?: return
        if (ev is PhoneBridgeEvent.Speak) {
            voiceCoordinator.speakPhoneAnnouncement(ev.text)
        }
        _state.update { applyPhoneBridgeEventToState(it, ev) }
    }

    private fun onRemoteTurnFinished(params: JSONObject) {
        val sid = params.optString("sessionId")
        val reason = params.optString("stopReason").takeIf { it.isNotBlank() }
        if (sid.isNotBlank() && sid == _state.value.sessionId) {
            val buffered = replayBuffer.recordTurnFinishedIfBuffering(sid, reason)
            if (!buffered) {
                _state.update { SessionHistoryReconciler.applyTurnFinished(it, reason) }
                refreshCurrentSessionSnapshotSilently()
            }
            voiceCoordinator.flushResponseSpeechAndMaybeRelisten(
                allowAutoRelisten = !buffered && !isNonRelistenStopReason(reason),
            )
            stopTurnServiceIfIdle()
            refreshWorkspace()
            refreshQueueForSession(sid)
        } else if (sid.isNotBlank()) {
            _state.update { it.copy(sessionsAwaitingAttention = it.sessionsAwaitingAttention + sid) }
        }
        syncActiveTurns()
        refreshSessions()
    }

    private fun onQueuedPromptDispatched(params: JSONObject) {
        val sid = params.optString("sessionId")
        if (sid.isBlank() || sid != _state.value.sessionId) return
        voiceCoordinator.clearTurnSpeechSuppression()
        val body = params.optString("text").ifBlank { params.optString("displayLabel") }
        if (body.isNotBlank()) {
            val msgId = "u-${nextLocalId.getAndIncrement()}"
            mutateTimeline(
                eventSessionId = sid,
                clearsBufferedTurnFinished = true,
                mutator = { ElicitationStateReducers.dedupeAndAppendQueuedPrompt(it, msgId, body) },
                uiUpdater = { cur, list -> cur.copy(isGenerating = true, activityLabel = "Thinking…", planSteps = emptyList(), items = list) },
            )
        }
        refreshQueueForSession(sid)
    }

    private fun handleElicitationRequest(event: RedstartEvent.ElicitationRequest) {
        if (bgIndexer.isIndexing(event.sessionId)) return
        val isActive = event.sessionId.isBlank() || matchesActiveSession(event.sessionId)
        val sid = event.sessionId.ifBlank { _state.value.sessionId.orEmpty() }
        val title = sid.takeIf { it.isNotBlank() }?.let(::sessionTitleFor) ?: "Redstart"
        if (sid.isNotBlank()) RedstartNotifications.notifyAwaitingResponse(getApplication(), sid, title, event.message, true, isActive, allowQuickReply = isActive)
        if (!isActive && event.sessionId.isNotBlank()) {
            _state.update { ElicitationStateReducers.applyBackgroundAttention(it, event.sessionId, title, "needs input", event.message, showBgBanner()) }
            return
        }
        if (_state.value.isGenerating) updateTurnServiceStatus("Waiting for input…")
        val item = ElicitationStateReducers.buildElicitationItem("el-${event.requestIdJson}-${nextLocalId.getAndIncrement()}", event)
        mutateTimeline(
            eventSessionId = event.sessionId,
            clearsBufferedTurnFinished = true,
            mutator = { ElicitationStateReducers.upsertElicitationItem(it, item) },
            uiUpdater = { cur, list -> cur.copy(isGenerating = true, activityLabel = "Waiting for input…", hapticEventSeq = cur.hapticEventSeq + 1, items = list) },
        )
        voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true)
    }

    private fun handlePushQueueUpdate(event: RedstartEvent.PromptQueueUpdated) {
        if (event.sessionId.isBlank()) return
        val replaced = promptQueueStore.replaceSession(event.sessionId, ElicitationStateReducers.mapQueuedSnapshots(event.items))
        _state.update { cur -> if (cur.sessionId == event.sessionId) cur.copy(queuedPrompts = replaced) else cur }
    }

    private fun handleComposerElicitationReply(
        sessionId: String?, reply: ComposerQuestionReply, clearComposerDraft: Boolean = true, quickReply: ActiveQuickReplyContext? = null,
    ): Boolean {
        if (reply is ComposerQuestionReply.Blocked) {
            if (clearComposerDraft) showBannerNotice("Agent is waiting for the input card above — submit or decline it first.")
            return false
        }
        if (client == null || !_state.value.isConnected) {
            if (clearComposerDraft) showBannerNotice("Not connected — reconnect before sending response.")
            return false
        }
        quickReply?.onClearNotification?.invoke()
        if (clearComposerDraft) {
            sessionId?.let { draftsBySession.remove(it) }
            _state.update { it.copy(composerDraft = "") }
        }
        val qrTracker = quickReply?.let { ActiveQuickReplyTracker(getApplication(), it) }
        val onFail: ((Throwable) -> Unit)? = qrTracker?.let { t -> { err -> t.reportFailure(err) } }
        val onDone: (() -> Unit)? = qrTracker?.let { t -> { t.onJobCompleted(null) } }
        when (reply) {
            is ComposerQuestionReply.ElicitationAnswer -> respondToElicitation(reply.requestIdJson, "accept", reply.contentJson, onDone, onFail)
            is ComposerQuestionReply.PermissionAnswer -> respondToPermission(reply.requestId, reply.option, reply.answers, onDone, onFail)
            ComposerQuestionReply.Blocked -> Unit
        }
        return true
    }

    internal fun isLanDiscoveringForTest(): Boolean = lanDiscovery.isDiscoveringForTest()

    private fun showBgBanner(): Boolean = !RedstartNotifications.areAlertNotificationsEnabled(getApplication())

    private fun formatError(err: Throwable): String = formatRedstartError(err)
}
