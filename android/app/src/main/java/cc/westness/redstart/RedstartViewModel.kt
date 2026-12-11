package cc.westness.redstart

import android.app.Application
import android.content.Context
import android.net.Uri
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import cc.westness.redstart.ui.theme.ThemePreference
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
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

class RedstartViewModel(application: Application) : AndroidViewModel(application) {
    private val prefs = application.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE)
    private val voice = VoiceController(application)
    private val audioRecorder = AudioClipRecorder(application)
    private val lanDiscovery = LanDiscovery(application)
    private val vpnMonitor = TailscaleVpnMonitor(application)
    private val mediaButton: MediaButtonController = MediaButtonController(application) { keyCode ->
        voiceCoordinator.handleMediaButtonKey(keyCode, mediaButton)
    }
    private val initialUiState = loadInitialState()
    private val searchIndex = SessionSearchIndex(
        context = application,
        legacyMigrationHostId = HostProfileStore.legacySearchHostId(prefs) ?: initialUiState.activeHostId,
        onSchemaV3Ready = { HostProfileStore.clearLegacySearchHostId(prefs) },
    )
    private val _state = MutableStateFlow(initialUiState)
    val state: StateFlow<RedstartUiState> = _state.asStateFlow()

    private val clientHolder = ClientConnectionHolder()
    private val client: RedstartClient?
        get() = clientHolder.current
    private val pendingConnectActions = PendingConnectActionCoordinator()
    private val cleanupTracker = DetachedCleanupTracker(searchIndex)
    private val cancelledPendingQueueIds =
        java.util.Collections.newSetFromMap(java.util.concurrent.ConcurrentHashMap<String, Boolean>())
    private val nextLocalId = java.util.concurrent.atomic.AtomicLong(1L)
    private val connectionEpoch = java.util.concurrent.atomic.AtomicLong(0L)
    private val epochHostIds = java.util.concurrent.ConcurrentHashMap<Long, String>()
    private val connectSetupLock = Any()
    @Volatile
    private var connectJob: Job? = null
    private val reconnectCoordinator = AutoReconnectCoordinator()
    @Volatile private var selectSessionJob: Job? = null
    private val silentSnapshotGate = SilentSnapshotGate()
    private val selectSessionGen = java.util.concurrent.atomic.AtomicLong(0L)
    private val turnGeneration = java.util.concurrent.atomic.AtomicLong(0L)
    private val hostManager = HostManagerCoordinator(prefs, viewModelScope, _state, searchIndex, connectionEpoch::get)
    private val workspaceInspector = WorkspaceInspectorCoordinator(viewModelScope, _state, connectionEpoch::get, hostManager::updateHostMeta)
    internal val attentionCoordinator = AttentionInboxCoordinator(
        scope = viewModelScope, state = _state, connectionEpoch = connectionEpoch,
        onJumpToAgentSession = ::selectAgentAndSession,
        onActionError = { msg -> _state.update { it.withBanner(msg) } },
    )
    private val voiceCoordinator: VoiceSessionCoordinator = VoiceSessionCoordinator(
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
            onDrivingModeExited = { fleet.setDrivingModeFleetAlertsActive(false) },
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
    internal val fleet: FleetCoordinator = FleetCoordinator(viewModelScope, _state, searchIndex, { hid, sid, draft -> selectHostAndSession(hid, sid, draft) }, ::selectHostProfile, ::selectAgentAndSession, { map -> FleetMergeHelpers.applySyncedPrefsToState(map, _state, prefs, { v, r -> voice.configureTts(v, r, _state.value.speechPitch) }) { mode -> hostManager.updateActiveHost { it.copy(busySendMode = mode.wireValue) } } }, { msg -> if (_state.value.isDrivingMode) voiceCoordinator.speakPhoneAnnouncement(msg) }, onSelectHostAndAgentSession = ::selectHostAndSession, onReconnectAfterSelfUpdate = { s -> connect(s.url, s.cwd, s.token, s.hostName, preferredSessionId = s.sessionId, isAutoReconnect = true) })
    internal val inlineReview: InlineDiffReviewCoordinator = InlineDiffReviewCoordinator(_state, ::sendPrompt)
    internal val worktrees: WorktreeCoordinator = WorktreeCoordinator(viewModelScope, _state, ::startNewSessionInCwdForWorktree, ::refreshWorkspace, connectionEpoch::get)
    internal val gitActions: GitActionsCoordinator = GitActionsCoordinator.fromState(viewModelScope, _state, connectionEpoch::get, onRefresh = { epoch -> workspaceInspector.refreshWorkspace(expectedEpoch = epoch); worktrees.refreshAll(expectedEpoch = epoch) })
    private val promptQueueStore = PromptQueueStore()
    private val draftStore = SessionDraftStore()
    private val sessionRefresher = SessionRefreshCoordinator(
        scope = viewModelScope,
        state = _state,
        clientProvider = { client },
        listSessionsFromClient = { it.listSessionsParsed() },
        promptQueueStore = promptQueueStore,
        searchIndex = searchIndex,
        silentSnapshotGate = silentSnapshotGate,
        callbacks = SessionRefreshCallbacks(
            currentEpoch = connectionEpoch::get,
            hasActiveLocalPromptFor = ::hasActiveLocalPromptFor,
            onTurnStateSynced = { was, now -> voiceCoordinator.onSyncedActiveTurnState(was, now); stopTurnServiceIfIdle() },
        ),
    )
    @Volatile private var turnStartedAtMs: Long = 0L
    @Volatile private var turnStartUsedTokens: ULong? = null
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
            activeHostIdProvider = { _state.value.activeHostId },
            activeAgentIdProvider = { _state.value.activeAgentId },
            onCancelTurnForHost = { hostId, settle -> cancelActiveTurn(settle, expectedHostId = hostId) },
            onPermissionDecisionForHost = { hostId, reqId, optId, settle ->
                respondToPermissionById(reqId, optId, settle, expectedHostId = hostId)
            },
            onPermissionDecisionForTarget = { hostId, agentId, reqId, optId, settle ->
                respondToPermissionById(reqId, optId, settle, expectedHostId = hostId, expectedAgentId = agentId)
            },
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
        val norm = voiceName?.trim()?.ifEmpty { null }
        prefs.edit().apply { if (norm == null) remove("tts_voice_name") else putString("tts_voice_name", norm) }.apply()
        _state.update { it.copy(selectedVoiceName = norm) }; voice.setVoice(norm, preview = true); FleetMergeHelpers.pushSyncedPrefAsync(viewModelScope, _state, "tts_voice", norm.orEmpty())
    }

    fun setSpeechRate(rate: Float) {
        val c = rate.coerceIn(0.75f, 1.75f); prefs.edit().putFloat("tts_speech_rate", c).apply(); _state.update { it.copy(speechRate = c) }; voice.setSpeechRate(c); FleetMergeHelpers.pushSyncedPrefAsync(viewModelScope, _state, "tts_rate", c.toString(), debounceMs = 250L)
    }

    fun setSpeechPitch(pitch: Float) {
        val c = pitch.coerceIn(0.80f, 1.25f); prefs.edit().putFloat("tts_speech_pitch", c).apply(); _state.update { it.copy(speechPitch = c) }; voice.setSpeechPitch(c)
    }

    fun previewVoice() = voice.previewVoice()

    fun toggleVoiceReplies() {
        val next = !_state.value.voiceRepliesEnabled
        prefs.edit().putBoolean("voice_replies_enabled", next).apply { if (!next) putBoolean("hands_free_loop", false) }.apply()
        if (!next) voice.stopSpeaking()
        _state.update { SessionLifecycleReducers.applyToggleVoiceReplies(it, next) }; FleetMergeHelpers.pushSyncedPrefAsync(viewModelScope, _state, "voice_replies", next.toString())
    }

    fun setHandsFreeEnabled(enabled: Boolean) {
        prefs.edit().putBoolean("hands_free_loop", enabled).apply { if (enabled) putBoolean("voice_replies_enabled", true) }.apply()
        if (!enabled) voice.cancelListening(); if (enabled) FleetMergeHelpers.pushSyncedPrefAsync(viewModelScope, _state, "voice_replies", "true")
        _state.update { it.copy(handsFreeEnabled = enabled, voiceRepliesEnabled = enabled || it.voiceRepliesEnabled) }
    }

    private inline fun updateBoolPref(key: String, enabled: Boolean, syncKey: String? = null, crossinline updater: (RedstartUiState) -> RedstartUiState) {
        prefs.edit().putBoolean(key, enabled).apply(); _state.update { updater(it) }
        syncKey?.let { FleetMergeHelpers.pushSyncedPrefAsync(viewModelScope, _state, it, enabled.toString()) }
    }

    fun setRawAudioPromptsEnabled(enabled: Boolean) = updateBoolPref("raw_audio_prompts", enabled, "ptt_raw_audio") { it.copy(rawAudioPromptsEnabled = enabled) }
    fun setVolumeKeyPttEnabled(enabled: Boolean) = updateBoolPref("volume_key_ptt_enabled", enabled) { it.copy(volumeKeyPttEnabled = enabled) }
    fun setMediaButtonEnabled(enabled: Boolean) { updateBoolPref("media_button_enabled", enabled) { it.copy(mediaButtonEnabled = enabled) }; mediaButton.setEnabled(enabled) }
    fun setPttAutoSendEnabled(enabled: Boolean) = updateBoolPref("ptt_auto_send", enabled, "ptt_auto_send") { it.copy(pttAutoSendEnabled = enabled) }
    fun setEnterToSendEnabled(enabled: Boolean) = updateBoolPref("enter_to_send", enabled, "enter_to_send") { it.copy(enterToSendEnabled = enabled) }
    fun setConciseModeEnabled(enabled: Boolean) = updateBoolPref("concise_mode_enabled", enabled, "concise_mode") { it.copy(conciseModeEnabled = enabled) }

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
            _state.update { it.withBanner("Wait for the current turn to finish before compacting.") }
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
        hostManager.updateActiveHost { it.copy(busySendMode = mode.wireValue) }
        _state.update { it.copy(busySendMode = mode) }
        val snap = _state.value; val url = snap.url.trim()
        if (url.isNotEmpty()) {
            val tok = snap.token
            viewModelScope.launch(Dispatchers.IO) { runCatching { WorkspaceClient.saveClientState(url, tok, busySendMode = mode.wireValue) } }
            FleetMergeHelpers.pushSyncedPrefAsync(viewModelScope, _state, "busy_send_mode", mode.wireValue)
        }
    }

    fun setAutoArchiveDays(days: Int) {
        val norm = normalizeAutoArchiveDays(days.toString())
        prefs.edit().putString("auto_archive_days", norm.toString()).apply()
        _state.update { it.copy(autoArchiveDays = norm) }
        FleetMergeHelpers.pushSyncedPrefAsync(viewModelScope, _state, "auto_archive_days", norm.toString())
            ?.invokeOnCompletion { refreshSessions() }
    }

    fun setUnifiedMenuTab(tab: UnifiedFilterTab) {
        prefs.edit().putString("unified_menu_tab", tab.wireValue).apply()
        _state.update { it.copy(unifiedMenuTab = tab) }
    }

    private fun applyRemoteBusySendMode(
        raw: String?,
        expectedEpoch: Long? = null,
        expectedHostId: String? = null,
    ) {
        if (raw.isNullOrBlank()) return
        if (expectedEpoch != null && expectedEpoch != connectionEpoch.get()) return
        val mode = BusySendMode.fromWire(raw)
        if (!hostManager.updateActiveHost(expectedEpoch, expectedHostId) { it.copy(busySendMode = mode.wireValue) }) return
        _state.update { cur ->
            if ((expectedEpoch != null && expectedEpoch != connectionEpoch.get()) ||
                (expectedHostId != null && cur.activeHostId != expectedHostId)
            ) cur else cur.copy(busySendMode = mode)
        }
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

    fun stopPushToTalk() = voiceCoordinator.stopPushToTalk(); fun cancelPushToTalk() = voiceCoordinator.cancelPushToTalk()
    fun enterDrivingMode(): Boolean = voiceCoordinator.enterDrivingMode().also { if (it) fleet.setDrivingModeFleetAlertsActive(true) }
    fun exitDrivingMode() = voiceCoordinator.exitDrivingMode()
    fun toggleDrivingModePause() = voiceCoordinator.toggleDrivingModePause()
    fun onDrivingModeTap(allowCancelTurn: Boolean) = voiceCoordinator.onDrivingModeTap(allowCancelTurn)

    override fun onCleared() {
        val clearedEpoch = connectionEpoch.incrementAndGet()
        turnGeneration.incrementAndGet()
        selectSessionGen.incrementAndGet()
        pendingConnectActions.resetForTeardown(clearedEpoch)
        val activeClient = clientHolder.markCleared()
        activePromptJob?.cancel(CancellationException("Session closed"))
        activePromptOwner.set(null)
        reconnectCoordinator.release()
        connectJob?.cancel()
        selectSessionJob?.cancel()
        silentSnapshotGate.cancelAndReset()
        workspaceInspector.cancelAll(); gitActions.resetForHostChange()
        attentionCoordinator.clear(); fleet.clear()
        hostManager.cancelDiscovery()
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
        cleanupTracker.closeIndexAfterPending()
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
        hostManager.updateActiveHost { it.copy(mcpServersRaw = raw) }
        _state.update { it.copy(mcpServersRaw = raw) }
    }

    fun removePendingResource(uri: String) {
        _state.update { it.copy(pendingResources = it.pendingResources.filterNot { r -> r.uri == uri }) }
    }

    private fun connectParams(p: HostConnectParams) = connectInternal(p)

    fun connectFromSettings(url: String, cwd: String, name: String? = null, tokenOverride: String? = null) {
        hostManager.resolveSettingsConnect(url, cwd, name, tokenOverride)?.let(::connectParams)
    }

    fun connectToDiscoveredHost(host: DiscoveredLanHost) {
        lanDiscovery.stop()
        hostManager.resolveDiscoveredLanConnect(host)?.let(::connectParams)
    }

    fun updateAdditionalDirs(raw: String) {
        hostManager.updateActiveHost { it.copy(additionalDirs = raw) }
        _state.update { it.copy(additionalDirs = raw) }
    }

    fun attachImageUri(uri: Uri, deleteCaptureAfterEncode: Boolean = false) {
        val targetHostId = _state.value.activeHostId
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
                _state.update { it.withBanner("Could not load selected image") }
            } else if (_state.value.activeHostId == targetHostId && _state.value.sessionId == targetSid) {
                _state.update { it.copy(pendingImages = it.pendingImages + encoded) }
            } else if (targetSid != null) {
                draftStore.appendImage(targetHostId, targetSid, encoded)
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

    fun showTransientBanner(message: String) = _state.update { it.withBanner(message) }

    fun handleTriggerUri(rawUri: String) {
        val payload = DeviceCaptureHelpers.parseTriggerUri(rawUri) ?: return
        // Require explicit user confirmation before executing any deep-link / NFC trigger
        // to prevent drive-by prompt injection from webpages or rogue NFC tags.
        _state.update { it.copy(pendingTriggerConfirmation = payload) }
    }

    fun dismissPendingTrigger() {
        _state.update { it.copy(pendingTriggerConfirmation = null) }
    }

    private fun trySwitchHostForTrigger(payload: RedstartTriggerPayload): Boolean {
        val wantedHost = payload.host?.trim()?.takeIf { it.isNotEmpty() } ?: return false
        val targetHost = HostProfileStore.resolveHostByQuery(_state.value.savedHosts, wantedHost)
        if (targetHost == null) {
            showBannerNotice("No saved host matching \"$wantedHost\"")
            return true
        }
        if (targetHost.id == _state.value.activeHostId) return false
        val targetUrl = ServerUrlResolver.wsUrlForHostAndAgent(targetHost.baseUrl, payload.agent ?: targetHost.lastAgentId)
        connectParams(
            HostConnectParams(
                url = targetUrl, cwd = payload.cwd ?: targetHost.defaultCwd, token = targetHost.token,
                hostName = targetHost.name, preferredSessionId = null, targetHostId = targetHost.id, serverHostId = targetHost.serverHostId,
            ),
        )
        payload.prompt?.let { appendDraftText(it) }
        _state.update { it.withBanner("Switched to ${targetHost.name}; prompt staged") }
        return true
    }

    fun confirmPendingTrigger() {
        val payload = _state.value.pendingTriggerConfirmation ?: return
        _state.update { it.copy(pendingTriggerConfirmation = null) }
        if (trySwitchHostForTrigger(payload)) return

        val targetAgent = payload.agent?.let { wanted ->
            _state.value.availableAgents.firstOrNull { it.id.equals(wanted, ignoreCase = true) }
        }
        if (targetAgent != null && !targetAgent.id.equals(_state.value.activeAgentId, ignoreCase = true)) {
            selectAgent(targetAgent)
            // After switching agents the new session connects asynchronously; stage prompt in composer.
            payload.prompt?.let { appendDraftText(it) }
            _state.update { it.withBanner("Switched to ${targetAgent.label}; prompt staged") }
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
                    var committed = false
                    _state.update { cur ->
                        if (!isSelectionCurrent(myGen, myEpoch)) {
                            committed = false
                            cur
                        } else {
                            committed = true
                            val preserved = mergeSessionsPreservingActive(cur.sessions, cur.sessions, newId, targetCwd)
                            SessionHistoryReconciler.resetForFreshSession(cur, newId, targetCwd, preserved)
                        }
                    }
                    if (!committed) return@launch
                    persistConnection(snap.url, snap.hostName, targetCwd, snap.token, newId, myEpoch, snap.activeAgentId)
                    refreshSessions(expectedEpoch = myEpoch)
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
        val req = hostManager.buildExternalPairingRequest(raw) ?: return
        _state.update { it.copy(pendingPairingConfirmation = req) }
    }

    fun dismissPendingPairing() = _state.update { it.copy(pendingPairingConfirmation = null) }
    fun confirmPendingPairing() {
        val req = _state.value.pendingPairingConfirmation ?: return
        _state.update { it.copy(pendingPairingConfirmation = null) }
        hostManager.resolveConfirmPairingConnect(req)?.let(::connectParams)
    }
    fun requestQuickVoice() = _state.update { it.copy(pendingQuickVoice = true) }
    fun consumeQuickVoice() = _state.update { it.copy(pendingQuickVoice = false) }
    fun consumePhoneUrl() = _state.update { it.copy(pendingPhoneUrl = null) }
    fun consumePhoneClipboard() = _state.update { it.copy(pendingPhoneClipboard = null) }
    fun consumePhoneFile() = _state.update { it.copy(pendingPhoneFile = null) }
    fun consumeMcpReconnect() = _state.update(::dismissPendingMcpReconnectInState)
    fun dismissPendingHumanOp(opId: String) = _state.update { dismissPendingHumanOpInState(it, opId) }
    fun reconcilePendingHumanOps(url: String, ops: List<PendingHumanOpUi>, beforeIds: Set<String>) = _state.update { reconcilePendingHumanOpsInState(it, url, ops, beforeIds) }

    private fun activeSessionTitle(): String {
        val s = _state.value
        return s.sessions.firstOrNull { it.id == s.sessionId }?.title?.takeIf { it.isNotBlank() } ?: s.hostName
    }

    private fun startTurnService(status: String, allowFromNotificationAction: Boolean = false) {
        val s = _state.value
        if (!UnifiedPushManager.shouldStartTurnService(getApplication(), s, allowFromNotificationAction)) return
        if (RedstartTurnService.startOrUpdate(getApplication(), activeSessionTitle(), status, allowFromNotificationAction = allowFromNotificationAction, hostId = s.activeHostId.ifBlank { null })) {
            syncTurnServiceInteractiveStatus()
        }
    }

    private fun syncTurnServiceInteractiveStatus() {
        RedstartTurnService.updateIfRunning(getApplication()) {
            val cur = _state.value
            if (!cur.isGenerating) return@updateIfRunning null
            val title = cur.sessions.firstOrNull { it.id == cur.sessionId }?.title?.takeIf { it.isNotBlank() } ?: cur.hostName
            RedstartTurnService.NotificationState(
                title = title,
                status = NotificationLiveUpdates.resolveTurnStatusAfterInteractiveChange(cur.items, cur.activityLabel),
                hostId = cur.activeHostId.ifBlank { null },
            )
        }
    }
    private fun stopTurnService() = RedstartTurnService.stop(getApplication())

    private fun stopTurnServiceIf(shouldStop: () -> Boolean) = RedstartTurnService.stopIf(getApplication(), shouldStop)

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
            RedstartNotifications.clearSessionNotification(getApplication(), activeSid, s.activeHostId.ifBlank { null })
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
            if (!s.sessionId.isNullOrBlank()) attentionCoordinator.markRead(s.sessionId)
            else attentionCoordinator.refresh()
            refreshCurrentSessionSnapshotSilently()
            voiceCoordinator.resumeDrivingModeListeningIfEligible(); fleet.resumeDrivingModeFleetAlertsIfEligible()
        }
    }

    fun syncActiveTurns(expectedEpoch: Long? = null) = sessionRefresher.syncActiveTurns(expectedEpoch)

    private fun refreshCurrentSessionSnapshotSilently(expectedEpoch: Long? = null) =
        sessionRefresher.refreshCurrentSessionSnapshotSilently(expectedEpoch)

    fun onAppPausing() {
        voiceCoordinator.onAppLifecycleChanged(paused = true, backgrounded = false)
        val s = _state.value
        if (s.isConnected && (s.isGenerating || NotificationQuickReply.hasActiveBackgroundReplies()) && UnifiedPushManager.shouldStartTurnService(getApplication(), s)) {
            val status = if (s.isGenerating) NotificationLiveUpdates.resolveTurnStatusAfterInteractiveChange(s.items, s.activityLabel ?: "Thinking…") else "Thinking…"
            if (RedstartTurnService.startOrUpdate(getApplication(), activeSessionTitle(), status, showStopAction = s.isGenerating, hostId = s.activeHostId.ifBlank { null })) {
                syncTurnServiceInteractiveStatus()
            }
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

    fun selectHostAndSession(hostId: String?, sessionId: String, prefillDraft: String? = null, agentId: String? = null, fallbackCwd: String? = null) {
        val rawAgent = agentId?.trim().orEmpty()
        val cleanAgent = if (rawAgent.isEmpty()) null else ServerUrlResolver.sanitizeAgentId(rawAgent) ?: return
        when (val route = HostTargetResolver.resolveHostSessionRoute(_state.value.savedHosts, _state.value.activeHostId, hostId)) {
            HostTargetResolver.HostSessionRoute.MissingHost -> { RedstartNotifications.clearSessionNotification(getApplication(), sessionId, hostId?.trim().orEmpty()); showBannerNotice("Saved host is no longer available"); return }
            is HostTargetResolver.HostSessionRoute.SwitchHost -> {
                val targetHost = route.targetHost
                if (!prefillDraft.isNullOrBlank()) draftStore.mergeText(targetHost.id, sessionId, prefillDraft)
                RedstartNotifications.clearSessionNotification(getApplication(), sessionId, targetHost.id)
                val targetUrl = cleanAgent?.let { ServerUrlResolver.wsUrlForHostAndAgent(targetHost.url, it) } ?: targetHost.url
                val targetCwd = fallbackCwd?.takeIf { it.isNotBlank() } ?: targetHost.defaultCwd
                connectParams(HostConnectParams(url = targetUrl, cwd = targetCwd, token = targetHost.token, hostName = targetHost.name, preferredSessionId = sessionId, targetHostId = targetHost.id, serverHostId = targetHost.serverHostId, explicitSessionTarget = true)); return
            }
            HostTargetResolver.HostSessionRoute.ActiveHost -> Unit
        }
        if (cleanAgent != null && !cleanAgent.equals(_state.value.activeAgentId, ignoreCase = true)) {
            if (!prefillDraft.isNullOrBlank()) draftStore.stageFallback(_state, _state.value.activeHostId, sessionId, prefillDraft)
            RedstartNotifications.clearSessionNotification(getApplication(), sessionId, _state.value.activeHostId.ifBlank { null })
            selectAgentAndSession(cleanAgent, sessionId, cwd = fallbackCwd); return
        }
        selectSessionById(sessionId, prefillDraft, fallbackCwd = fallbackCwd)
    }

    fun selectSessionById(sessionId: String, prefillDraft: String? = null, fallbackCwd: String? = null) {
        if (sessionId.isBlank()) return
        val hostId = _state.value.activeHostId
        if (!prefillDraft.isNullOrBlank()) {
            draftStore.stageFallback(_state, hostId, sessionId, prefillDraft)
        }
        RedstartNotifications.clearSessionNotification(getApplication(), sessionId, hostId.ifBlank { null })
        _state.update { SessionHistoryReconciler.clearSessionAttention(it, sessionId) }
        val cur = _state.value
        val targetCwd = fallbackCwd?.takeIf { it.isNotBlank() } ?: cur.cwd
        if (!ensureConnectedOrDefer(PendingPostConnectAction.SelectSession(sessionId), targetCwd, sessionId)) {
            return
        }
        if (cur.sessionId == sessionId) return
        val existing = cur.sessions.firstOrNull { it.id == sessionId }
        if (existing != null) {
            selectSession(existing)
        } else {
            selectSession(SessionInfo(id = sessionId, title = null, cwd = targetCwd))
        }
    }

    private fun sessionTitleFor(sessionId: String): String {
        val found = _state.value.sessions.firstOrNull { it.id == sessionId }?.title?.takeIf { it.isNotBlank() }
        return found ?: _state.value.hostName.ifBlank { "Redstart" }
    }

    private fun scheduleAutoReconnect(expectedEpoch: Long) {
        reconnectCoordinator.schedule(
            scope = viewModelScope,
            canSchedule = {
                expectedEpoch == connectionEpoch.get() &&
                    _state.value.url.isNotBlank() &&
                    _state.value.serverHandshake?.isHardIncompatible() != true
            },
            canFire = {
                val cur = _state.value
                expectedEpoch == connectionEpoch.get() &&
                    !cur.isConnected &&
                    cur.url.isNotBlank() &&
                    cur.serverHandshake?.isHardIncompatible() != true &&
                    connectJob?.isActive != true
            },
            onTrigger = {
                if (expectedEpoch != connectionEpoch.get()) return@schedule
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
        url: String, hostName: String, cwd: String, token: String?, sessionId: String?,
        expectedEpoch: Long, activeAgentId: String? = null, syncRemoteState: Boolean = true,
        serverHostId: String? = null, expectedHostId: String? = null,
    ) {
        val resolvedAgentId = activeAgentId ?: ServerUrlResolver.inferAgentIdFromUrl(url)
        synchronized(connectSetupLock) {
            if (expectedEpoch != connectionEpoch.get() || clientHolder.isCleared) return
            hostManager.persistActiveConnection(
                hostId = expectedHostId ?: _state.value.activeHostId, url = url, hostName = hostName,
                cwd = cwd, token = token, sessionId = sessionId,
                activeAgentId = resolvedAgentId, serverHostId = serverHostId,
            )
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

    fun selectHostProfile(profile: SavedHostProfile) = connectParams(
        HostConnectParams(
            url = profile.url, cwd = profile.defaultCwd, token = profile.token, hostName = profile.name,
            preferredSessionId = profile.lastSessionId, targetHostId = profile.id, serverHostId = profile.serverHostId,
        ),
    )

    fun openHostManager(editHostId: String? = null) {
        lanDiscovery.start()
        if (_state.value.isConnected) {
            hostManager.refreshTailnetHosts(forceRefresh = false)
            fleet.refreshHealth(checkUpdates = false)
        }
        _state.update { it.copy(showHostManager = true, editingHostId = editHostId) }
    }

    fun closeHostManager() { lanDiscovery.stop(); _state.update { it.copy(showHostManager = false, editingHostId = null) } }
    fun startEditingHost(hostId: String?) = _state.update { it.copy(editingHostId = hostId) }
    fun refreshTailnetHosts(forceRefresh: Boolean = true) = hostManager.refreshTailnetHosts(forceRefresh)

    internal fun saveHostProfile(input: HostEditInput, connectAfter: Boolean = false): Boolean {
        var detachedClient: RedstartClient? = null
        val editResult = synchronized(connectSetupLock) {
            hostManager.saveHostEditWithResult(input, clearSearchAsync = false) {
                detachedClient = teardownActiveHostEpochLocked("Host URL changed")
            }
        } ?: return false
        val saved = editResult.profile
        val shouldConnect = connectAfter || _state.value.url.isBlank() || _state.value.activeHostId == saved.id
        if (editResult.urlChangedTarget) {
            draftStore.evictHost(saved.id)
            RedstartNotifications.clearHostNotifications(getApplication(), saved.id)
        }
        _state.update { it.copy(editingHostId = null) }
        if (shouldConnect) {
            closeHostManager()
            connectInternal(
                HostConnectParams(
                    url = saved.url, cwd = saved.defaultCwd, token = saved.token, hostName = saved.name,
                    preferredSessionId = saved.lastSessionId, targetHostId = saved.id, serverHostId = saved.serverHostId,
                ),
                skipSaveCurrentDraft = editResult.wasActiveHost && editResult.urlChangedTarget,
                clearSearchHostId = saved.id.takeIf { editResult.urlChangedTarget },
                extraDetachedClient = detachedClient,
            )
        } else {
            cleanupTracker.launchDetached(detachedClient, saved.id.takeIf { editResult.urlChangedTarget })
        }
        return true
    }

    private fun teardownActiveHostScopedResourcesLocked() {
        workspaceInspector.cancelAll(); gitActions.resetForHostChange(); worktrees.cancelAndReset(); attentionCoordinator.clear(); fleet.clear(); hostManager.cancelDiscovery(); searchJob?.cancel()
        serverSelfUpdate.cancelForHostSwitch(); notifiedQuestionToolIds.clear()
        pendingPromptAfterConnect = null; promptQueueStore.clear(); cancelledPendingQueueIds.clear()
    }

    private fun teardownActiveHostEpochLocked(reason: String): RedstartClient? {
        val nextEpoch = connectionEpoch.incrementAndGet()
        selectSessionGen.incrementAndGet(); turnGeneration.incrementAndGet()
        pendingConnectActions.resetForTeardown(nextEpoch)
        cancelIdleBackgroundIndexing(); reconnectCoordinator.cancel(resetAttempts = true)
        connectJob?.cancel(); selectSessionJob?.cancel(); silentSnapshotGate.cancelAndReset()
        discardReplayBuffer(); activePromptOwner.set(null); activePromptJob?.cancel(CancellationException(reason))
        stopTurnService(); teardownActiveHostScopedResourcesLocked()
        return clientHolder.takeForDisconnect()
    }

    fun deleteHostProfile(hostId: String) {
        draftStore.evictHost(hostId)
        var wasActive = false
        var fallback: SavedHostProfile? = null
        var detachedClient: RedstartClient? = null
        synchronized(connectSetupLock) {
            wasActive = _state.value.activeHostId == hostId
            if (wasActive) detachedClient = teardownActiveHostEpochLocked("Host deleted")
            val (_, nextFallback) = hostManager.deleteHost(hostId, deferActiveHostIdUpdate = wasActive)
            fallback = nextFallback
            if (wasActive && nextFallback == null) _state.update(hostManager::applyLastHostDeleted)
        }
        RedstartNotifications.clearHostNotifications(getApplication(), hostId)
        cleanupTracker.launchDetached(detachedClient, null)
        if (!wasActive) return
        exitDrivingMode(); stopActiveVoice()
        val nextHost = fallback
        if (nextHost != null) {
            connectInternal(
                HostConnectParams(
                    url = nextHost.url, cwd = nextHost.defaultCwd, token = nextHost.token, hostName = nextHost.name,
                    preferredSessionId = nextHost.lastSessionId, targetHostId = nextHost.id, serverHostId = nextHost.serverHostId,
                ),
                skipSaveCurrentDraft = true,
            )
        } else {
            lanDiscovery.start()
        }
    }

    fun setSessionFilter(filter: SessionFilter) = _state.update { it.copy(sessionFilter = filter) }

    fun updateSessionSearch(query: String) {
        _state.update { it.copy(sessionSearchQuery = query) }
        searchJob?.cancel()
        if (query.trim().length < 2) { _state.update { it.copy(searchSnippets = emptyMap()) }; return }
        val myEpoch = connectionEpoch.get()
        val snap = _state.value
        val reqHostId = snap.activeHostId; val reqUrl = snap.url.trim(); val reqToken = snap.token
        searchJob = viewModelScope.launch(Dispatchers.IO) {
            delay(120)
            if (!isActive || myEpoch != connectionEpoch.get() || _state.value.sessionSearchQuery != query || _state.value.activeHostId != reqHostId) return@launch
            val localHits = searchIndex.search(query, hostId = reqHostId)
            val serverHits = if (reqUrl.isNotBlank()) WorkspaceClient.searchServerSessions(reqUrl, reqToken, query).orEmpty() else emptyMap()
            if (!isActive) return@launch
            _state.update { cur ->
                if (myEpoch != connectionEpoch.get() || cur.activeHostId != reqHostId || cur.sessionSearchQuery != query) cur
                else cur.copy(searchSnippets = serverHits + localHits)
            }
        }
    }

    fun togglePinSession(session: SessionInfo) = updateSessionFlag(session.id, pinned = session.id !in _state.value.pinnedSessionIds)
    fun setSessionPinned(session: SessionInfo, pinned: Boolean, onSynced: (() -> Unit)? = null) = updateSessionFlag(session.id, pinned = pinned, onSynced = onSynced)
    private fun updateSessionFlag(sessionId: String, pinned: Boolean? = null, archived: Boolean? = null, onSynced: (() -> Unit)? = null) {
        val cur = _state.value
        val nextPinned = pinned?.let { if (it) cur.pinnedSessionIds + sessionId else cur.pinnedSessionIds - sessionId } ?: cur.pinnedSessionIds
        val nextArchived = archived?.let { if (it) cur.archivedSessionIds + sessionId else cur.archivedSessionIds - sessionId } ?: cur.archivedSessionIds
        hostManager.updateActiveHost { it.copy(pinnedSessionIds = nextPinned, archivedSessionIds = nextArchived) }
        _state.update { it.copy(pinnedSessionIds = nextPinned, archivedSessionIds = nextArchived) }
        if (cur.url.isNotBlank()) viewModelScope.launch(Dispatchers.IO) { WorkspaceClient.upsertSessionMeta(cur.url, cur.token, sessionId, pinned = pinned, archived = archived); if (onSynced != null) withContext(Dispatchers.Main) { onSynced() } } else onSynced?.invoke()
    }

    fun setThemePreference(preference: ThemePreference) { prefs.edit().putString("theme_preference", preference.name).apply(); _state.update { it.copy(themePreference = preference) }; FleetMergeHelpers.pushSyncedPrefAsync(viewModelScope, _state, "theme", preference.name.lowercase()) }

    fun toggleConnectionEditor() {
        val next = !_state.value.showConnectionEditor
        if (next) { lanDiscovery.start(); if (_state.value.isConnected) hostManager.refreshTailnetHosts(forceRefresh = false) } else lanDiscovery.stop()
        _state.update { it.copy(showConnectionEditor = next) }
    }

    fun dismissBanner() = _state.update { it.clearBanner() }
    fun dismissCompatibilityBanner() = _state.update(SessionLifecycleReducers::dismissCompatibilityBanner)
    fun dismissErrorDialog() = _state.update { it.copy(errorDialogMessage = null) }

    fun applyPairingPayload(raw: String) {
        val target = hostManager.resolvePairingPayloadConnect(raw)
        if (target == null) _state.update { it.withBanner("Unrecognized QR code payload") } else connectParams(target)
    }

    fun connect(
        url: String,
        cwd: String,
        token: String? = _state.value.token,
        hostName: String = _state.value.hostName,
        preferredSessionId: String? = null,
        isAutoReconnect: Boolean = false,
    ) = connectInternal(
        HostConnectParams(url, cwd, token, hostName, preferredSessionId = preferredSessionId),
        isAutoReconnect = isAutoReconnect,
    )

    private fun bindEpochHost(epoch: Long, hostId: String) {
        epochHostIds[epoch] = hostId
        epochHostIds.keys.filter { it < epoch - 8 }.forEach { epochHostIds.remove(it) }
    }

    private fun resolveConnectSwitchFlags(
        prevSnap: RedstartUiState,
        prevUrl: String,
        connHostId: String,
        trimmedUrl: String,
        isAutoReconnect: Boolean,
        clearSearchHostId: String?,
    ): Pair<Boolean, Boolean> {
        if (isAutoReconnect) return false to false
        val repointedActive = clearSearchHostId != null && clearSearchHostId == connHostId && prevSnap.activeHostId == connHostId
        val switchingTarget = repointedActive || (prevUrl.isNotEmpty() && prevUrl != trimmedUrl)
        val switchingHost = repointedActive ||
            (prevSnap.activeHostId.isNotEmpty() && prevSnap.activeHostId != connHostId) ||
            (prevUrl.isNotEmpty() && !ServerUrlResolver.isSameHostTarget(prevUrl, trimmedUrl))
        return switchingTarget to switchingHost
    }

    private fun connectInternal(
        p: HostConnectParams,
        isAutoReconnect: Boolean = false,
        skipSaveCurrentDraft: Boolean = false,
        clearSearchHostId: String? = null,
        extraDetachedClient: RedstartClient? = null,
    ) {
        val trimmedUrl = p.url.trim()
        if (trimmedUrl.isEmpty() || ServerUrlResolver.parseValidatedWsUri(trimmedUrl) == null) {
            cleanupTracker.launchDetached(extraDetachedClient, clearSearchHostId)
            return
        }
        val reqToken = p.token?.takeIf { it.isNotBlank() }
        if (!isAutoReconnect) { stopActiveVoice(); lanDiscovery.stop() }
        val launchedConnect = synchronized(connectSetupLock) {
            val prevSnap = _state.value
            val prevUrl = prevSnap.url.trim()
            val resolvedHost = hostManager.resolveOrCreateTargetHost(
                prevSnap.savedHosts, trimmedUrl, p.targetHostId, p.serverHostId, p.hostName, p.cwd, reqToken,
            )
            val effectiveToken = reqToken ?: resolvedHost.token.takeIf { it.isNotBlank() }
            val connHostId = resolvedHost.id
            val (switchingTarget, switchingHost) = resolveConnectSwitchFlags(
                prevSnap, prevUrl, connHostId, trimmedUrl, isAutoReconnect, clearSearchHostId,
            )
            val epoch = connectionEpoch.incrementAndGet()
            val mySelectGen = selectSessionGen.incrementAndGet()
            turnGeneration.incrementAndGet()
            bindEpochHost(epoch, connHostId)
            pendingConnectActions.markConnectStarted(epoch, clearPending = switchingTarget)
            val previousConnectJob = prepareForReconnectLocked(prevSnap, switchingTarget, switchingHost, skipSaveCurrentDraft)
            val detachedClient = clientHolder.takeForDisconnect()
            suppressErrorDialog = isAutoReconnect
            hostManager.commitConnectStart(resolvedHost, trimmedUrl, p.cwd, effectiveToken, isAutoReconnect, switchingTarget, switchingHost)
            if (switchingTarget && !switchingHost) {
                val d = draftFor(p.preferredSessionId, connHostId)
                _state.update { it.copy(composerDraft = d.text, pendingImages = d.images, pendingResources = d.resources, queuedPrompts = promptQueueStore.forSession(p.preferredSessionId)) }
            }
            val cleanupGuard = cleanupTracker.newConnectGuard(extraDetachedClient, detachedClient, previousConnectJob, clearSearchHostId)
            viewModelScope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
                try {
                    runConnectPipeline(p, trimmedUrl, effectiveToken, connHostId, isAutoReconnect, epoch, mySelectGen, cleanupGuard)
                } finally {
                    pendingConnectActions.finishConnectWithoutDrain(epoch)
                }
            }.also { job ->
                job.invokeOnCompletion {
                    pendingConnectActions.finishConnectWithoutDrain(epoch)
                    cleanupTracker.dispatchFallback(cleanupGuard)
                }
                connectJob = job
            }
        }
        launchedConnect.start()
    }

    private fun prepareForReconnectLocked(
        prevSnap: RedstartUiState,
        switchingTarget: Boolean,
        switchingHost: Boolean,
        skipSaveCurrentDraft: Boolean,
    ): Job? {
        cancelIdleBackgroundIndexing(); reconnectCoordinator.cancel()
        val previousConnectJob = connectJob
        previousConnectJob?.cancel(); selectSessionJob?.cancel(); silentSnapshotGate.cancelAndReset()
        discardReplayBuffer()
        activePromptOwner.set(null); activePromptJob?.cancel(CancellationException("Connection interrupted"))
        if (switchingTarget) stopTurnService()
        if (switchingHost) {
            if (!skipSaveCurrentDraft) saveCurrentDraft(prevSnap)
            teardownActiveHostScopedResourcesLocked()
        }
        return previousConnectJob
    }

    @Suppress("LongParameterList")
    private suspend fun runConnectPipeline(
        p: HostConnectParams, trimmedUrl: String, reqToken: String?, connHostId: String,
        isAutoReconnect: Boolean, epoch: Long, mySelectGen: Long,
        cleanupGuard: ConnectCleanupGuard,
    ) {
        cleanupGuard.runInlineIfUnclaimed()
        cleanupTracker.joinPending()
        if (epoch != connectionEpoch.get() || clientHolder.isCleared) return
        disconnectNonCancellable(clientHolder.takeForDisconnectIfCurrent(epoch, connectionEpoch::get))
        if (epoch != connectionEpoch.get() || clientHolder.isCleared) return
        val listener = object : RedstartEventListener {
            override fun onEvent(event: RedstartEvent) = handleEvent(epoch, event)
        }
        val nextClient = runCatching { RedstartClient(trimmedUrl, reqToken, listener) }.getOrElse { err ->
            handleConnectFailure(err, epoch, null, trimmedUrl, isAutoReconnect); return
        }
        if (!clientHolder.installIfCurrent(epoch, connectionEpoch::get, nextClient)) {
            disconnectNonCancellable(nextClient); return
        }
        runCatching {
            completeClientConnect(p, trimmedUrl, reqToken, connHostId, isAutoReconnect, epoch, mySelectGen, nextClient)
        }.onFailure { err ->
            handleConnectFailure(err, epoch, nextClient, trimmedUrl, isAutoReconnect)
        }
    }

    private suspend fun fetchConnectArchivedIds(
        trimmedUrl: String, reqToken: String?, connHostId: String, isAutoReconnect: Boolean, epoch: Long, mySelectGen: Long,
    ): Set<String> {
        val remoteMeta = if (!isAutoReconnect) runCatching { CancellableHttp.run { WorkspaceClient.fetchSessionMeta(trimmedUrl, reqToken) } }.onFailure { if (it is CancellationException) throw it }.getOrNull() else null
        if (epoch != connectionEpoch.get()) throw CancellationException()
        if (remoteMeta != null) {
            hostManager.applyConnectSessionMeta(connHostId, remoteMeta.first, remoteMeta.second, epoch) {
                isSelectionCurrent(mySelectGen, epoch)
            }
        }
        return remoteMeta?.second ?: _state.value.takeIf { it.activeHostId == connHostId }?.archivedSessionIds.orEmpty()
    }

    @Suppress("LongParameterList")
    private suspend fun completeClientConnect(
        p: HostConnectParams, trimmedUrl: String, reqToken: String?, connHostId: String,
        isAutoReconnect: Boolean, epoch: Long, mySelectGen: Long, nextClient: RedstartClient,
    ) {
        nextClient.connect()
        if (epoch != connectionEpoch.get()) throw CancellationException()
        val initJson = nextClient.initialize()
        if (epoch != connectionEpoch.get()) throw CancellationException()
        if (resolveInitializeHandshake(epoch, connHostId, initJson)?.isHardIncompatible() == true) {
            abortConnectForHardIncompatibility(epoch, nextClient, trimmedUrl, isAutoReconnect); return
        }
        val currentAgentId = ServerUrlResolver.inferAgentIdFromUrl(trimmedUrl) ?: _state.value.activeAgentId
        val (remoteState, connectCatalog) = fetchConnectRemoteMetadata(trimmedUrl, reqToken, currentAgentId, isAutoReconnect)
        val effectiveArchivedIds = resolveConnectArchivedIds(connectCatalog, trimmedUrl, reqToken, connHostId, isAutoReconnect, epoch, mySelectGen)
        val sessions = connectCatalog?.sessions ?: runCatching { nextClient.listSessionsParsed() }
            .onFailure { if (it is CancellationException) throw it }.getOrDefault(emptyList())
        checkConnectStillActive(epoch, mySelectGen)
        applyRemoteBusySendMode(remoteState?.busySendMode, expectedEpoch = epoch, expectedHostId = connHostId)
        val (targetSession, effectiveCwd) = HostTargetResolver.resolveConnectTargetSession(
            sessions, remoteState, currentAgentId, p.preferredSessionId, p.explicitSessionTarget,
            pendingConnectActions.takePendingBeforeSessionOpen(epoch), _state.value.cwd, effectiveArchivedIds,
        )
        checkConnectStillActive(epoch, mySelectGen)
        if (effectiveCwd != _state.value.cwd) {
            _state.update { if (isSelectionCurrent(mySelectGen, epoch) && it.activeHostId == connHostId) it.copy(cwd = effectiveCwd) else it }
        }
        val activeSession = openOrCreateSessionForConnect(nextClient, targetSession, trimmedUrl, reqToken, connHostId, currentAgentId, effectiveCwd, epoch, mySelectGen)
        checkConnectStillActive(epoch, mySelectGen)
        val updatedSessions = mergeSessionsPreservingActive(sessions, _state.value.sessions, activeSession, _state.value.cwd)
        checkConnectStillActive(epoch, mySelectGen)
        if (!commitConnectSuccess(epoch, mySelectGen, nextClient, activeSession, updatedSessions)) return
        finalizeConnectedSession(p, trimmedUrl, reqToken, connHostId, currentAgentId, effectiveCwd, activeSession, epoch, isAutoReconnect)
    }

    private suspend fun fetchConnectRemoteMetadata(
        trimmedUrl: String, reqToken: String?, currentAgentId: String?, isAutoReconnect: Boolean,
    ): Pair<ClientStateUi?, SessionCatalogUi?> = coroutineScope {
        val stateDef = async { if (isAutoReconnect) null else CancellableHttp.runCatchingOrNull { WorkspaceClient.fetchClientState(trimmedUrl, reqToken) } }
        val catDef = async { CancellableHttp.runCatchingOrNull { SessionHostApi.fetchCatalog(trimmedUrl, reqToken, currentAgentId) } }
        stateDef.await() to catDef.await()
    }

    @Suppress("LongParameterList")
    private suspend fun resolveConnectArchivedIds(
        connectCatalog: SessionCatalogUi?, trimmedUrl: String, reqToken: String?,
        connHostId: String, isAutoReconnect: Boolean, epoch: Long, mySelectGen: Long,
    ): Set<String> {
        if (connectCatalog == null) return fetchConnectArchivedIds(trimmedUrl, reqToken, connHostId, isAutoReconnect, epoch, mySelectGen)
        hostManager.applyConnectSessionMeta(connHostId, connectCatalog.pinnedIds, connectCatalog.archivedIds, epoch) { isSelectionCurrent(mySelectGen, epoch) }
        return connectCatalog.archivedIds
    }

    private suspend fun openUsableSessionSnapshot(
        wsUrl: String, token: String?, sessionId: String, agentId: String?, cwd: String, mcpServers: List<McpServerConfig>,
    ): SessionSnapshotUi? = CancellableHttp.run {
        SessionHostApi.openSession(wsUrl, token, sessionId, agentId, cwd, mcpServers)
    }?.takeIf { it.loadedFromAgent || it.items.isNotEmpty() }

    @Suppress("LongParameterList")
    private suspend fun openOrCreateSessionForConnect(
        nextClient: RedstartClient, targetSession: SessionInfo?, trimmedUrl: String, reqToken: String?,
        connHostId: String, currentAgentId: String?, effectiveCwd: String, epoch: Long, mySelectGen: Long,
    ): String {
        val extraDirs = parsedAdditionalDirs(); val mcpServers = parsedMcpServers()
        val tid = targetSession?.id ?: return createFreshConnectSession(nextClient, effectiveCwd, extraDirs, mcpServers, epoch, mySelectGen, null)
        beginConnectReplayForSession(tid, epoch, mySelectGen)
        val openSnap = openUsableSessionSnapshot(trimmedUrl, reqToken, tid, currentAgentId, effectiveCwd, mcpServers)
        checkConnectStillActive(epoch, mySelectGen, tid)
        if (openSnap != null) {
            val committed = commitSnapshotFromReplay(tid, openSnap, mySelectGen, epoch)
                ?: run { checkConnectStillActive(epoch, mySelectGen, tid); throw SessionSwitchSupersededException() }
            searchIndex.indexSession(tid, committed, connHostId); return tid
        }
        val loadResult = runCatching { nextClient.loadSessionFull(tid, effectiveCwd, extraDirs, mcpServers) }
            .onFailure { if (it is CancellationException) { discardReplayBuffer(tid); throw it } }
        checkConnectStillActive(epoch, mySelectGen, tid)
        val persistedHistory = CancellableHttp.run { WorkspaceClient.fetchSessionHistory(trimmedUrl, reqToken, tid) }
        checkConnectStillActive(epoch, mySelectGen, tid)
        if (loadResult.isSuccess || !persistedHistory?.items.isNullOrEmpty()) {
            val reconciled = commitReconciledFromReplay(tid, loadResult.isSuccess, persistedHistory, mySelectGen, epoch)
                ?: run { checkConnectStillActive(epoch, mySelectGen, tid); throw SessionSwitchSupersededException() }
            searchIndex.indexSession(tid, reconciled, connHostId); return tid
        }
        discardReplayBuffer(tid)
        return createFreshConnectSession(nextClient, effectiveCwd, extraDirs, mcpServers, epoch, mySelectGen, "Started a fresh session here")
    }

    @Suppress("LongParameterList")
    private suspend fun createFreshConnectSession(
        nextClient: RedstartClient, effectiveCwd: String, extraDirs: List<String>,
        mcpServers: List<McpServerConfig>, epoch: Long, mySelectGen: Long, banner: String?,
    ): String {
        checkConnectStillActive(epoch, mySelectGen)
        val freshId = nextClient.newSessionWithSystemPrompt(effectiveCwd, extraDirs, mcpServers, currentSystemPromptAppend())
        checkConnectStillActive(epoch, mySelectGen)
        _state.update {
            if (!isSelectionCurrent(mySelectGen, epoch)) it
            else if (banner != null) {
                it.withBanner(banner).copy(
                    sessionId = freshId, items = emptyList(), isLoadingSession = false,
                    sessionRenderRevision = it.sessionRenderRevision + 1,
                )
            } else {
                it.clearUsage().copy(
                    sessionId = freshId, items = emptyList(),
                    sessionRenderRevision = it.sessionRenderRevision + 1, planSteps = emptyList(),
                )
            }
        }
        return freshId
    }

    @Suppress("LongParameterList")
    private suspend fun finalizeConnectedSession(
        p: HostConnectParams, trimmedUrl: String, reqToken: String?, connHostId: String,
        currentAgentId: String?, effectiveCwd: String, activeSession: String, epoch: Long, isAutoReconnect: Boolean,
    ) {
        if (epoch != connectionEpoch.get()) return
        RedstartNotifications.clearSessionNotification(getApplication(), activeSession, connHostId.ifBlank { null })
        reconnectCoordinator.resetAttempts()
        val lateAction = pendingConnectActions.finishConnectAndDrain(epoch)
        if (epoch != connectionEpoch.get()) return
        persistConnection(
            url = trimmedUrl, hostName = _state.value.hostName, cwd = effectiveCwd, token = reqToken,
            sessionId = activeSession, expectedEpoch = epoch, activeAgentId = currentAgentId,
            syncRemoteState = !isAutoReconnect, serverHostId = _state.value.serverHandshake?.hostId ?: p.serverHostId,
            expectedHostId = connHostId,
        )
        if (epoch != connectionEpoch.get()) return
        refreshSessions(expectedEpoch = epoch); gitActions.invalidatePendingPoll(); workspaceInspector.refreshWorkspace(expectedEpoch = epoch); syncActiveTurns(expectedEpoch = epoch); attentionCoordinator.refresh(expectedEpoch = epoch); fleet.pullSyncedPrefsAsync(); UnifiedPushManager.refreshHostPushStatusAsync(viewModelScope, getApplication(), _state.value.activeHostId, _state.value.url, _state.value.token)
        refreshQueueForSession(activeSession, expectedEpoch = epoch); scheduleIdleBackgroundIndexing(expectedEpoch = epoch)
        if (lateAction != null) {
            dispatchPendingPostConnectAction(epoch, lateAction, activeSession)
            return
        }
        val queued = pendingPromptAfterConnect
        if (queued != null && queued.targetUrl == trimmedUrl && (queued.targetSessionId == null || queued.targetSessionId == activeSession)) {
            pendingPromptAfterConnect = null
            withContext(Dispatchers.Main) {
                if (epoch != connectionEpoch.get()) return@withContext
                if (_state.value.serverHandshake?.isHardIncompatible() == true) {
                    _state.update { it.copy(composerDraft = it.composerDraft.ifBlank { queued.text }) }
                } else {
                    sendPrompt(queued.text, queued.audioClip)
                }
            }
        }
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
        if (committed) { voiceCoordinator.resumeDrivingModeListeningIfEligible(); fleet.resumeDrivingModeFleetAlertsIfEligible { epoch == connectionEpoch.get() }; return true }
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

    private fun resolveInitializeHandshake(
        epoch: Long,
        connHostId: String,
        initJson: String,
    ): uniffi.redstart_core.ServerHandshakeEventInfo? {
        val parsed = runCatching { evaluateInitializeCompatibility(initJson) }.getOrNull() ?: return _state.value.serverHandshake
        if (parsed != _state.value.serverHandshake) handleServerHandshakeEvent(epoch, connHostId, parsed)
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
            exitDrivingMode(); voiceCoordinator.stopActiveVoice(); stopTurnService()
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
        scheduleAutoReconnect(epoch)
    }

    private suspend fun dispatchPendingPostConnectAction(epoch: Long, action: PendingPostConnectAction, currentSessionId: String?) {
        if (epoch != connectionEpoch.get()) return
        withContext(Dispatchers.Main) {
            if (epoch != connectionEpoch.get()) return@withContext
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
        if (epoch != connectionEpoch.get()) return
        reconnectCoordinator.resetAttempts()
        val lateAction = pendingConnectActions.finishConnectAndDrain(epoch)
        if (epoch != connectionEpoch.get()) return
        refreshSessions(expectedEpoch = epoch)
        syncActiveTurns(expectedEpoch = epoch)
        if (lateAction != null) dispatchPendingPostConnectAction(epoch, lateAction, _state.value.sessionId)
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
        commitConnectFailureState(err.message ?: err.toString(), epoch, trimmedUrl, isAutoReconnect)
    }

    private fun commitConnectFailureState(
        errText: String,
        epoch: Long,
        trimmedUrl: String,
        isAutoReconnect: Boolean,
    ) {
        val vpnNow = vpnMonitor.isVpnCurrentlyActive()
        val missingTailscale = !vpnNow &&
            (TailscaleDetector.isTailscaleUrl(trimmedUrl) || TailscaleDetector.isLikelyUnreachableError(errText))
        var staged: QueuedPrompt? = null
        val applied = updateStateForEpoch(epoch) { cur ->
            staged = pendingPromptAfterConnect?.takeIf { (!isAutoReconnect || missingTailscale) && it.targetUrl == trimmedUrl }
            SessionLifecycleReducers.applyConnectError(cur, vpnNow, missingTailscale, isAutoReconnect, errText, staged?.text)
        }
        if (!applied) return
        if (staged != null && pendingPromptAfterConnect === staged) pendingPromptAfterConnect = null
        if (epoch == connectionEpoch.get()) {
            stopTurnServiceIfIdle()
            if (isAutoReconnect && !missingTailscale) scheduleAutoReconnect(epoch)
        }
    }

    private fun cancelIdleBackgroundIndexing() = bgIndexer.cancel()

    private fun scheduleIdleBackgroundIndexing(expectedEpoch: Long = connectionEpoch.get()) {
        if (expectedEpoch != connectionEpoch.get()) return
        bgIndexer.schedule(
            expectedEpoch = expectedEpoch,
            currentEpoch = connectionEpoch::get,
            clientProvider = { client },
            stateProvider = { _state.value },
            additionalDirsProvider = ::parsedAdditionalDirs,
            mcpServersProvider = ::parsedMcpServers,
        )
    }

    fun refreshWorkspace() { gitActions.invalidatePendingPoll(); workspaceInspector.refreshWorkspace(); worktrees.refreshAll() }
    fun searchWorkspaceFiles(query: String) = workspaceInspector.searchWorkspaceFiles(query)
    fun openGitHistory(path: String? = null) = workspaceInspector.openGitHistory(path)
    suspend fun browseDirectories(path: String): DirectoryListUi? = workspaceInspector.browseDirectories(path)
    fun openCommitDiff(hash: String) = workspaceInspector.openCommitDiff(hash)
    fun openAllChangesDiff(mode: String = "working", filterPaths: List<String>? = null) = workspaceInspector.openAllChangesDiff(mode, filterPaths)
    internal suspend fun loadDiffContext(
        path: String, gitRef: String?, startLine: Int, endLine: Int, repoRelative: Boolean = false,
    ): DiffContextSliceUi? = workspaceInspector.loadDiffContext(path, gitRef, startLine, endLine, repoRelative)
    fun openGitDiff(path: String) = workspaceInspector.openGitDiff(path)
    fun openWorkspaceFile(path: String) = workspaceInspector.openWorkspaceFile(path)
    fun closeFilePreview() = workspaceInspector.closeFilePreview()
    fun attachWorkspaceFileToPrompt(relPath: String) = workspaceInspector.attachWorkspaceFileToPrompt(relPath)
    fun refreshSchedules() = workspaceInspector.refreshSchedules()
    fun saveSchedule(req: SaveScheduleRequest, onResult: ((Boolean) -> Unit)? = null) =
        workspaceInspector.saveSchedule(req, onResult)
    fun deleteSchedule(id: String) = workspaceInspector.deleteSchedule(id)
    fun runScheduleNow(id: String) = workspaceInspector.runScheduleNow(id)

    fun refreshSessions(expectedEpoch: Long? = null) { sessionRefresher.refreshSessions(expectedEpoch); worktrees.refreshAll(expectedEpoch = expectedEpoch) }

    fun refreshAvailableAgents(expectedEpoch: Long? = null) = sessionRefresher.refreshAvailableAgents(expectedEpoch)

    fun updateComposerDraft(text: String) {
        _state.update { it.copy(composerDraft = text) }
    }

    private fun saveCurrentDraft(state: RedstartUiState) = draftStore.saveFromState(state)
    private fun draftFor(sessionId: String?, hostId: String = _state.value.activeHostId): SessionDraft = draftStore.get(hostId, sessionId)
    private fun removeDraft(sessionId: String, hostId: String = _state.value.activeHostId) = draftStore.remove(hostId, sessionId)

    fun selectAgent(agent: ServerAgentInfo, targetSessionId: String? = null, targetCwd: String? = null) {
        val s = _state.value
        val validAgentId = ServerUrlResolver.sanitizeAgentId(agent.id) ?: return
        if (s.url.isBlank()) return
        stopActiveVoice()
        saveCurrentDraft(s)
        val nextUrl = ServerUrlResolver.buildAgentWsUrl(s.url, agent.wsPath)
        val desiredSid = targetSessionId?.takeIf { it.isNotBlank() }
            ?: hostManager.savedSessionForAgent(s.activeHostId, validAgentId)?.takeIf { it !in s.archivedSessionIds }
        val effectiveCwd = targetCwd?.takeIf { it.isNotBlank() } ?: s.cwd
        s.activeAgentId?.let { curId ->
            s.sessionId?.let { sid -> hostManager.rememberAgentSession(s.activeHostId, curId, sid) }
        }
        connectParams(
            HostConnectParams(
                url = nextUrl, cwd = effectiveCwd, token = s.token, hostName = s.hostName,
                preferredSessionId = desiredSid, explicitSessionTarget = !targetSessionId.isNullOrBlank(), targetHostId = s.activeHostId,
            ),
        )
    }

    fun selectAgentAndSession(agentId: String?, sessionId: String, cwd: String? = null) {
        val rawAgent = agentId?.trim().orEmpty()
        if (rawAgent.isEmpty() || rawAgent.equals(_state.value.activeAgentId, ignoreCase = true)) {
            selectSessionById(sessionId, fallbackCwd = cwd); return
        }
        val cleanAgent = ServerUrlResolver.sanitizeAgentId(rawAgent) ?: return
        val matched = _state.value.availableAgents.firstOrNull { it.id.equals(cleanAgent, ignoreCase = true) }
            ?: ServerAgentInfo(id = cleanAgent, label = cleanAgent, command = "", running = true, wsPath = "/acp/${ServerUrlResolver.encodePathSegment(cleanAgent)}")
        selectAgent(matched, targetSessionId = sessionId, targetCwd = cwd)
    }

    fun refreshAttentionInbox() = attentionCoordinator.refresh()
    fun jumpToAttentionItem(item: AttentionItemUi) = attentionCoordinator.jumpToItem(item)
    fun respondAttentionPermission(item: AttentionItemUi, optionId: String?, cancelled: Boolean) = attentionCoordinator.respondPermission(item, optionId, cancelled)
    fun respondAttentionElicitation(item: AttentionItemUi, action: String) = attentionCoordinator.respondElicitation(item, action)
    fun markAttentionSessionRead(sessionId: String) = attentionCoordinator.markRead(sessionId)
    fun markAllAttentionRead() = attentionCoordinator.markAllRead()
    fun dismissAttentionFeedback() = attentionCoordinator.dismissFeedback()

    fun selectSession(session: SessionInfo) {
        val previousState = _state.value
        val targetCwd = session.cwd ?: previousState.cwd
        val activeHost = previousState.activeHostId.ifBlank { null }
        if (previousState.isConnected && !pendingConnectActions.isConnectInFlight() &&
            previousState.sessionId == session.id &&
            (previousState.isLoadingSession || previousState.items.isNotEmpty())
        ) {
            RedstartNotifications.clearSessionNotification(getApplication(), session.id, activeHost)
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
        RedstartNotifications.clearSessionNotification(getApplication(), session.id, activeHost)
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
        val snapshot = openUsableSessionSnapshot(previousState.url, previousState.token, sessionId, previousState.activeAgentId, targetCwd, parsedMcpServers())
        if (!isSelectionCurrent(myGen, myEpoch)) return
        if (snapshot != null) {
            val committed = commitSnapshotFromReplay(sessionId, snapshot, myGen, myEpoch) ?: return
            searchIndex.indexSession(sessionId, committed, previousState.activeHostId)
            if (!isSelectionCurrent(myGen, myEpoch)) return
            finishSessionSelectionUi(previousState, sessionId, snapshot.cwd?.takeIf { it.isNotBlank() } ?: targetCwd, myEpoch)
            return
        }
        val loadResult = runCatching { activeClient.loadSessionFull(sessionId, targetCwd, parsedAdditionalDirs(), parsedMcpServers()) }
            .onFailure { if (it is CancellationException) { discardReplayBuffer(sessionId); throw it } }
        if (!isSelectionCurrent(myGen, myEpoch)) return
        val persistedHistory = previousState.url.takeIf { it.isNotBlank() }?.let { CancellableHttp.run { WorkspaceClient.fetchSessionHistory(it, previousState.token, sessionId) } }
        if (!isSelectionCurrent(myGen, myEpoch)) return
        completeSessionSelection(sessionId, targetCwd, previousState, loadResult, persistedHistory, myGen, myEpoch)
    }

    private fun finishSessionSelectionUi(previousState: RedstartUiState, sessionId: String, cwd: String, myEpoch: Long) {
        persistConnection(previousState.url, previousState.hostName, cwd, previousState.token, sessionId, myEpoch, previousState.activeAgentId)
        gitActions.invalidatePendingPoll(); workspaceInspector.refreshWorkspace(expectedEpoch = myEpoch); worktrees.refreshAll(expectedEpoch = myEpoch); refreshQueueForSession(sessionId, expectedEpoch = myEpoch)
        syncActiveTurns(expectedEpoch = myEpoch); stopTurnServiceIfIdle()
    }

    @Suppress("LongParameterList")
    private fun completeSessionSelection(
        sessionId: String, targetCwd: String, previousState: RedstartUiState,
        loadResult: Result<String>, persistedHistory: SessionHistoryUi?, myGen: Long, myEpoch: Long,
    ) {
        if (loadResult.isSuccess || !persistedHistory?.items.isNullOrEmpty()) {
            val reconciled = commitReconciledFromReplay(sessionId, loadResult.isSuccess, persistedHistory, myGen, myEpoch) ?: return
            searchIndex.indexSession(sessionId, reconciled, previousState.activeHostId)
            if (!isSelectionCurrent(myGen, myEpoch)) return
            finishSessionSelectionUi(previousState, sessionId, targetCwd, myEpoch)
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

    fun showBannerNotice(message: String) = _state.update { it.withBanner(message) }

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

    fun startNewSessionInCwd(targetCwd: String) = startNewSessionInCwdInternal(targetCwd, null)

    private suspend fun startNewSessionInCwdForWorktree(targetCwd: String): Result<String> =
        CompletableDeferred<Result<String>>().also { startNewSessionInCwdInternal(targetCwd, it) }.await()

    private fun commitNewSessionState(myGen: Long, myEpoch: Long, id: String, cleanCwd: String): Boolean {
        var committed = false
        _state.update { s ->
            if (!isSelectionCurrent(myGen, myEpoch)) s.also { committed = false }
            else SessionHistoryReconciler.resetForFreshSession(s, id, cleanCwd, mergeSessionsPreservingActive(s.sessions, s.sessions, id, cleanCwd)).also { committed = true }
        }
        return committed
    }

    private fun startNewSessionInCwdInternal(targetCwd: String, result: CompletableDeferred<Result<String>>?) {
        val cur = _state.value
        val cleanTarget = targetCwd.trim().ifEmpty { null }
        val cleanCwd = cleanTarget ?: cur.cwd
        if (result == null && !ensureConnectedOrDefer(PendingPostConnectAction.StartNewSession(cleanTarget), cleanCwd, null)) return
        val activeClient = client?.takeIf { result == null || cur.isConnected }
        if (activeClient == null) { result?.complete(Result.failure(IllegalStateException("Not connected to host"))); return }
        stopActiveVoice(); cancelIdleBackgroundIndexing(); saveCurrentDraft(cur)
        selectSessionJob?.cancel(); silentSnapshotGate.cancelAndReset(); discardReplayBuffer()
        val myGen = selectSessionGen.incrementAndGet(); val myEpoch = connectionEpoch.get()
        selectSessionJob = viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                val id = activeClient.newSessionWithSystemPrompt(cleanCwd, parsedAdditionalDirs(), parsedMcpServers(), currentSystemPromptAppend())
                if (!commitNewSessionState(myGen, myEpoch, id, cleanCwd)) error("Session superseded")
                stopTurnServiceIfIdle(); persistConnection(cur.url, cur.hostName, cleanCwd, cur.token, id, myEpoch, cur.activeAgentId); refreshSessions(expectedEpoch = myEpoch)
                result?.complete(Result.success(id))
            }.onFailure { err ->
                result?.complete(Result.failure(err))
                if (err is CancellationException) throw err
                _state.update { s -> if (!isSelectionCurrent(myGen, myEpoch)) s else s.withBanner("Failed to create session: ${formatError(err)}").copy(isLoadingSession = false) }
            }
        }.also { job -> result?.let { d -> job.invokeOnCompletion { e -> d.complete(Result.failure(e ?: IllegalStateException("Cancelled"))) } } }
    }

    private fun commitForkedSessionState(
        myGen: Long,
        myEpoch: Long,
        forkedId: String,
        targetCwd: String,
        sameSession: Boolean,
    ): Boolean {
        var committed = false
        _state.update { state ->
            if (!isSelectionCurrent(myGen, myEpoch)) {
                committed = false
                state
            } else {
                committed = true
                val sessions = mergeSessionsPreservingActive(state.sessions, state.sessions, forkedId, targetCwd)
                if (sameSession) {
                    state.withBanner("Forked session").copy(
                        sessionId = forkedId, cwd = targetCwd, sessions = sessions, isLoadingSession = false,
                        isGenerating = false, activityLabel = null, queuedPrompts = emptyList(),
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
                val sameSession = session.id == prevSid
                if (!commitForkedSessionState(myGen, myEpoch, forkedId, targetCwd, sameSession)) return@launch
                stopTurnServiceIfIdle()
                persistConnection(snap.url, snap.hostName, targetCwd, snap.token, forkedId, myEpoch, snap.activeAgentId)
                refreshSessions(expectedEpoch = myEpoch)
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
                    else state.withBanner("Couldn't fork session: ${formatError(err)}").copy(isLoadingSession = false)
                }
            }
        }
    }

    fun archiveSession(session: SessionInfo, onSynced: (() -> Unit)? = null) = updateSessionFlag(session.id, archived = true, onSynced = onSynced)
    fun unarchiveSession(session: SessionInfo, onSynced: (() -> Unit)? = null) = updateSessionFlag(session.id, archived = false, onSynced = onSynced)

    fun closeSession(session: SessionInfo) {
        val activeClient = client ?: return
        val myEpoch = connectionEpoch.get()
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                activeClient.closeSession(session.id)
            }.onFailure { err ->
                if (err is CancellationException) throw err
                if (myEpoch == connectionEpoch.get()) {
                    _state.update { it.withBanner("Couldn't close session: ${formatError(err)}") }
                }
                return@launch
            }
            if (myEpoch != connectionEpoch.get()) return@launch
            removeDraft(session.id)
            val isStillActive = _state.value.sessionId == session.id
            _state.update { cur ->
                SessionHistoryReconciler.clearSessionAttention(cur, session.id)
                    .copy(
                        sessions = cur.sessions.filterNot { it.id == session.id },
                        sessionCatalogMeta = cur.sessionCatalogMeta - session.id,
                    )
            }
            if (isStillActive) {
                withContext(Dispatchers.Main) {
                    if (myEpoch == connectionEpoch.get()) startNewSession()
                }
            } else {
                refreshSessions(expectedEpoch = myEpoch)
            }
        }
    }

    private fun refreshQueueForSession(sessionId: String?, expectedEpoch: Long? = null) =
        sessionRefresher.refreshQueueForSession(sessionId, expectedEpoch)

    private fun deleteRemoteQueuedPrompt(url: String, token: String?, sid: String, id: String, failBanner: String, resyncTurns: Boolean) {
        val myEpoch = connectionEpoch.get()
        viewModelScope.launch(Dispatchers.IO) {
            if (!PromptQueueApi.deleteQueuedPrompt(url, token, id) && myEpoch == connectionEpoch.get()) {
                refreshQueueForSession(sid, expectedEpoch = myEpoch)
                if (resyncTurns) syncActiveTurns(expectedEpoch = myEpoch)
                _state.update { it.withBanner(failBanner) }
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
        if (clearComposerDraft) removeDraft(sid, s.activeHostId)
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
                    refreshQueueForSession(sid, expectedEpoch = myEpoch)
                }
                createdId != null -> refreshQueueForSession(sid, expectedEpoch = myEpoch)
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
            if (!outcome.acceptedAsync && myEpoch == connectionEpoch.get()) {
                _state.update { SessionLifecycleReducers.clearSteeredFlag(it, sessionId, msgId) }
            }
            if (isStaleTurn(myTurnGen, myEpoch) || outcome.acceptedAsync) return@launch
            val succeeded = handlePromptErrorIfAny(outcome.error, sessionId, msgId, trimmed, imagesToSend, resourcesToSend, myTurnGen, myEpoch)
            finalizePromptTurn(owner, succeeded, outcome.stopReason, myEpoch)
        }
        qrTracker?.let { t -> job.invokeOnCompletion { t.onJobCompleted(it) } }
        return job
    }

    private fun stagePromptForReconnect(currentState: RedstartUiState, text: String, audioClip: RecordedAudioClip?) {
        if (currentState.url.isBlank()) return
        pendingPromptAfterConnect = QueuedPrompt(text, audioClip, currentState.url.trim(), currentState.sessionId)
        _state.update { it.withBanner("Resuming session…").copy(composerDraft = "") }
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
        turnStartedAtMs = System.currentTimeMillis()
        turnStartUsedTokens = _state.value.usedTokens
        synchronized(turnToolCallIds) { turnToolCallIds.clear() }
        turnThoughtChars.set(0)
        turnOutputChars.set(0)
        thoughtStartedAtMs.set(0L)
        val label = if (wasGenerating) "Steering…" else "Thinking…"
        val displayBody = SessionHistoryReconciler.buildPromptDisplayBody(trimmed, audioClip, imagesToSend, resourcesToSend)
        val promptAttachments = UserAttachments.fromComposer(imagesToSend, audioClip, resourcesToSend)
        if (clearComposerDraft) removeDraft(sessionId)
        _state.update {
            SessionLifecycleReducers.applyOptimisticPromptTurn(
                it, label, msgId, displayBody, imagesToSend.size, clearComposerDraft, promptAttachments, wasGenerating,
            )
        }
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
                else cur.withBanner("Previous turn is still wrapping up — try sending again in a moment.").copy(
                    items = cur.items.filterNot { it.id == msgId },
                    composerDraft = cur.composerDraft.ifBlank { trimmed },
                    pendingImages = cur.pendingImages.ifEmpty { imagesToSend },
                    pendingResources = cur.pendingResources.ifEmpty { resourcesToSend },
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

    private fun finalizePromptTurn(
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
        var wasStillActive = false; var applied = false
        var capturedItems: List<TimelineItem> = emptyList()
        var capturedTitle = ""; var capturedHostSubText: String? = null; var capturedAgentId: String? = null
        val turnHostId = epochHostIds[myEpoch].orEmpty()
        _state.update { cur ->
            when {
                isStaleTurn(myTurnGen, myEpoch) -> { wasStillActive = false; applied = false; cur }
                cur.sessionId == sessionId -> {
                    wasStillActive = true; applied = true; capturedAgentId = cur.activeAgentId
                    SessionHistoryReconciler.applyCompletedStats(cur, stats, thoughtMs).also { next ->
                        capturedItems = next.items
                        capturedTitle = sessionTitleIn(next, sessionId)
                        capturedHostSubText = hostManager.notificationHostSubText(next)
                    }
                }
                else -> {
                    wasStillActive = false; applied = true; capturedAgentId = cur.activeAgentId
                    capturedItems = cur.items; capturedTitle = sessionTitleIn(cur, sessionId)
                    capturedHostSubText = hostManager.notificationHostSubText(cur)
                    if (completedNormally) cur.copy(sessionsAwaitingAttention = cur.sessionsAwaitingAttention + sessionId) else cur
                }
            }
        }
        if (!applied || isStaleTurn(myTurnGen, myEpoch)) return
        if (wasStillActive) voiceCoordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = completedNormally)
        stopTurnServiceIfIdle()
        if (completedNormally && !isStaleTurn(myTurnGen, myEpoch)) {
            RedstartNotifications.notifyCompletedTurnFromTimeline(
                getApplication(), capturedTitle, capturedItems, sessionId, wasStillActive,
                hostId = turnHostId.ifBlank { null }, hostName = capturedHostSubText, agentId = capturedAgentId,
            )
        }
        if (!isStaleTurn(myTurnGen, myEpoch)) refreshAfterTurnFinished(sessionId, succeeded, myEpoch)
    }

    private fun sessionTitleIn(s: RedstartUiState, sessionId: String): String =
        s.sessions.firstOrNull { it.id == sessionId }?.title?.takeIf { it.isNotBlank() } ?: s.hostName.ifBlank { "Redstart" }

    private fun refreshAfterTurnFinished(
        sessionId: String, succeeded: Boolean, myEpoch: Long,
    ) {
        if (myEpoch != connectionEpoch.get()) return
        refreshSessions(expectedEpoch = myEpoch)
        if (succeeded && _state.value.sessionId == sessionId) {
            refreshQueueForSession(sessionId, expectedEpoch = myEpoch)
        }
    }

    fun setConfigOption(configId: String, value: String) {
        val myEpoch = connectionEpoch.get()
        val activeClient = client ?: return
        val sessionId = _state.value.sessionId ?: return
        if (myEpoch != connectionEpoch.get()) return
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
                    _state.update { it.withBanner("Failed to update setting: ${err.message}") }
                }
            }
        }
    }

    fun cancelActiveTurn(onSettled: (() -> Unit)? = null, expectedHostId: String? = null) {
        val snap = _state.value
        if (!expectedHostId.isNullOrBlank() && snap.activeHostId != expectedHostId.trim()) {
            onSettled?.invoke(); return
        }
        voiceCoordinator.stopSpeaking()
        val activeClient = client
        val sessionId = snap.sessionId
        if (activeClient == null || sessionId == null || !snap.isConnected || pendingConnectActions.isConnectInFlight()) {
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
                    voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, resetInteractiveAnnouncement = true); syncTurnServiceInteractiveStatus()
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
        val snap = _state.value
        val activeClient = client
        if (activeClient == null || !snap.isConnected || pendingConnectActions.isConnectInFlight()) {
            onFailure?.invoke(IllegalStateException("Not connected")); onSettled?.invoke(); return
        }
        _state.update { ElicitationStateReducers.resolveElicitation(it, requestIdJson, action) }
        voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, clearSpeechSuppression = true); syncTurnServiceInteractiveStatus()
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
        expectedHostId: String? = null, expectedAgentId: String? = null,
    ) {
        val snap = _state.value
        if (!expectedHostId.isNullOrBlank() && snap.activeHostId != expectedHostId.trim()) {
            onFailure?.invoke(IllegalStateException("Host mismatch")); onSettled?.invoke(); return
        }
        if (!expectedAgentId.isNullOrBlank() && !expectedAgentId.trim().equals(snap.activeAgentId, ignoreCase = true)) {
            onFailure?.invoke(IllegalStateException("Agent mismatch")); onSettled?.invoke(); return
        }
        RedstartNotifications.dismissPermissionNotification(getApplication(), requestId, snap.activeHostId.ifBlank { null }, snap.activeAgentId)
        val activeClient = client
        if (activeClient == null || !snap.isConnected || pendingConnectActions.isConnectInFlight()) {
            onFailure?.invoke(IllegalStateException("Not connected")); onSettled?.invoke(); return
        }
        _state.update { ElicitationStateReducers.resolvePermission(it, requestId, option, answers) }
        voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, clearSpeechSuppression = true); syncTurnServiceInteractiveStatus()
        launchInteractiveResponse(
            rpc = {
                if (answers.isNotEmpty()) activeClient.respondPermissionWithAnswers(requestId, option?.optionId, answers)
                else activeClient.respondPermission(requestId, option?.optionId)
            },
            onSettled = onSettled,
            onFailure = onFailure,
        ) { cur, err -> ElicitationStateReducers.revertPermissionResolution(cur, requestId, "Failed sending permission response: ${formatError(err)}") }
    }

    fun respondToPermissionById(
        requestId: ULong, optionId: String?, onSettled: (() -> Unit)? = null,
        expectedHostId: String? = null, expectedAgentId: String? = null,
    ) {
        val snap = _state.value
        if (!expectedHostId.isNullOrBlank() && snap.activeHostId != expectedHostId.trim()) { onSettled?.invoke(); return }
        if (!expectedAgentId.isNullOrBlank() && !expectedAgentId.trim().equals(snap.activeAgentId, ignoreCase = true)) { onSettled?.invoke(); return }
        val existing = snap.items.filterIsInstance<TimelineItem.Permission>().firstOrNull { it.requestId == requestId }
        val matchedOption = optionId?.let { id -> existing?.options?.firstOrNull { it.optionId == id } }
        if (matchedOption != null || optionId == null) {
            respondToPermission(requestId, matchedOption, onSettled = onSettled, expectedHostId = expectedHostId, expectedAgentId = expectedAgentId); return
        }
        RedstartNotifications.dismissPermissionNotification(getApplication(), requestId, snap.activeHostId.ifBlank { null }, snap.activeAgentId)
        val activeClient = client
        if (activeClient == null || !snap.isConnected || pendingConnectActions.isConnectInFlight()) {
            onSettled?.invoke(); return
        }
        _state.update { ElicitationStateReducers.markPermissionApproved(it, requestId) }
        voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, clearSpeechSuppression = true); syncTurnServiceInteractiveStatus()
        launchInteractiveResponse({ activeClient.respondPermission(requestId, optionId) }, onSettled) { cur, err ->
            ElicitationStateReducers.revertPermissionResolution(cur, requestId, "Failed sending permission response: ${formatError(err)}")
        }
    }

    private fun beginReplayBuffer(sessionId: String? = null) = replayBuffer.begin(sessionId)

    private fun commitSnapshotFromReplay(
        sessionId: String, snapshot: SessionSnapshotUi, myGen: Long, myEpoch: Long,
    ): List<TimelineItem>? = replayBuffer.commitSnapshotItems(_state, sessionId, snapshot) {
        myGen == selectSessionGen.get() && myEpoch == connectionEpoch.get()
    }

    private fun commitReconciledFromReplay(
        sessionId: String, useReplay: Boolean, persistedHistory: SessionHistoryUi?, myGen: Long, myEpoch: Long,
    ): List<TimelineItem>? = replayBuffer.commitReconciled(_state, sessionId, useReplay, persistedHistory) {
        myGen == selectSessionGen.get() && myEpoch == connectionEpoch.get()
    }

    private fun discardReplayBuffer(onlyIfSessionId: String? = null) = replayBuffer.discard(onlyIfSessionId)

    private inline fun updateStateForEpoch(
        epoch: Long,
        crossinline transform: (RedstartUiState) -> RedstartUiState,
    ): Boolean {
        var applied = false
        _state.update { cur ->
            if (epoch != connectionEpoch.get()) { applied = false; cur } else { applied = true; transform(cur) }
        }
        return applied
    }

    private fun mutateTimeline(
        epoch: Long,
        eventSessionId: String = "",
        clearsBufferedTurnFinished: Boolean = false,
        mutator: (MutableList<TimelineItem>) -> Unit,
        uiUpdater: (RedstartUiState, List<TimelineItem>) -> RedstartUiState = { cur, list -> cur.copy(items = list) },
    ): Boolean {
        val wasGenerating = _state.value.isGenerating
        val appliedLive = replayBuffer.mutateTimeline(
            _state, eventSessionId, clearsBufferedTurnFinished, { epoch == connectionEpoch.get() }, mutator, uiUpdater,
        )
        if (clearsBufferedTurnFinished && appliedLive && epoch == connectionEpoch.get()) {
            voiceCoordinator.onIncomingTurnActivity(wasGenerating)
        }
        return appliedLive
    }

    private fun matchesActiveSession(eventSessionId: String): Boolean {
        val current = _state.value.sessionId ?: return false
        return eventSessionId.isBlank() || current == eventSessionId
    }

    private fun matchesActiveSessionForEpoch(epoch: Long, eventSessionId: String): Boolean =
        epoch == connectionEpoch.get() && matchesActiveSession(eventSessionId)

    private fun notifyAwaiting(
        sessionId: String, title: String, preview: String, isQuestion: Boolean, isActive: Boolean,
        allowQuickReply: Boolean = true, hostId: String = _state.value.activeHostId, epoch: Long? = null,
        agentId: String? = _state.value.activeAgentId,
    ) {
        if (epoch != null && epoch != connectionEpoch.get()) return
        val s = _state.value
        if (epoch != null && s.activeHostId != hostId) return
        RedstartNotifications.notifyAwaitingResponse(
            getApplication(), sessionId, title, preview, isQuestion, isActive,
            allowQuickReply = allowQuickReply, hostId = hostId.ifBlank { null },
            hostName = hostManager.notificationHostSubText(s), agentId = agentId?.takeIf { it.isNotBlank() },
        )
    }

    private fun handleServerHandshakeEvent(
        epoch: Long,
        connHostId: String,
        handshake: uniffi.redstart_core.ServerHandshakeEventInfo,
    ) {
        var hardIncompatible = false
        var accepted = false
        _state.update {
            if (!clientHolder.isEpochCurrent(epoch, connectionEpoch::get)) it
            else { accepted = true; hardIncompatible = handshake.isHardIncompatible(); SessionLifecycleReducers.applyServerHandshake(it, handshake) }
        }
        if (accepted) hostManager.applyHandshakeIdentity(epoch, connHostId, handshake)
        if (hardIncompatible) { reconnectCoordinator.cancel(resetAttempts = true); exitDrivingMode(); voiceCoordinator.stopActiveVoice() }
    }

    private fun handleEvent(epoch: Long, event: RedstartEvent) {
        if (epoch != connectionEpoch.get()) return
        val connHostId = epochHostIds[epoch].orEmpty()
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
                val applied = updateStateForEpoch(epoch) {
                    SessionLifecycleReducers.applyConnectionChanged(
                        current = it, label = label, connected = connected, errMsg = errMsg,
                        connectInFlight = pendingConnectActions.isConnectInFlight(), suppressErrorDialog = suppressErrorDialog,
                    )
                }
                if (!connected && applied && epoch == connectionEpoch.get()) {
                    voiceCoordinator.cancelPushToTalk()
                    stopTurnService()
                }
                if (event.state is ConnectionState.Disconnected && applied && epoch == connectionEpoch.get()) {
                    scheduleAutoReconnect(epoch)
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
            is RedstartEvent.ServerHandshakeUpdated -> handleServerHandshakeEvent(epoch, connHostId, event.handshake)
            is RedstartEvent.AgentCapabilitiesUpdated -> _state.update {
                if (!clientHolder.isEpochLive(epoch, connectionEpoch::get)) it else it.copy(agentCapabilities = event.capabilities)
            }
            is RedstartEvent.UserTextDelta -> {
                if (bgIndexer.captureChunk(event.sessionId, "You", event.text, epoch)) return
                if (!matchesActiveSessionForEpoch(epoch, event.sessionId)) return
                if (!replayBuffer.isBuffering && epoch == connectionEpoch.get()) voiceCoordinator.clearTurnSpeechSuppression()
                val newId = "u-${nextLocalId.getAndIncrement()}"
                mutateTimeline(
                    epoch = epoch,
                    eventSessionId = event.sessionId,
                    mutator = { list ->
                        UserAttachments.appendUserTextDelta(list, newId, event.text, true) {
                            replayBuffer.clearBufferedPlanIfBuffering { epoch == connectionEpoch.get() }
                        }
                    },
                )
            }
            is RedstartEvent.TextDelta -> {
                if (bgIndexer.captureChunk(event.sessionId, "Agent", event.text, epoch)) return
                if (!matchesActiveSessionForEpoch(epoch, event.sessionId)) return
                if (_state.value.isGenerating && epoch == connectionEpoch.get()) turnOutputChars.addAndGet(event.text.length)
                val startedThought = thoughtStartedAtMs.getAndSet(0L)
                val finishedThoughtMs = if (startedThought > 0L) (System.currentTimeMillis() - startedThought).coerceAtLeast(100L) else null
                val newId = "a-${nextLocalId.getAndIncrement()}"
                val appliedLive = mutateTimeline(
                    epoch = epoch,
                    eventSessionId = event.sessionId,
                    clearsBufferedTurnFinished = true,
                    mutator = { list ->
                        val last = list.lastOrNull()
                        if (last is TimelineItem.Chat && last.sender == "Agent") {
                            list[list.lastIndex] = last.copy(body = last.body + event.text, thoughtDurationMs = last.thoughtDurationMs ?: finishedThoughtMs)
                        } else {
                            list.add(TimelineItem.Chat(id = newId, sender = "Agent", body = event.text))
                        }
                    },
                    uiUpdater = { current, list -> current.copy(items = list, isGenerating = true, activityLabel = NotificationLiveUpdates.pendingInteractiveTurnStatus(list) ?: "Responding…") },
                )
                if (appliedLive && epoch == connectionEpoch.get()) syncTurnServiceInteractiveStatus()
                if (!replayBuffer.isBuffering && matchesActiveSessionForEpoch(epoch, event.sessionId)) voiceCoordinator.appendResponseChunk(event.text)
            }
            is RedstartEvent.ThoughtDelta -> {
                if (!matchesActiveSessionForEpoch(epoch, event.sessionId)) return
                if (_state.value.isGenerating && epoch == connectionEpoch.get()) {
                    turnThoughtChars.addAndGet(event.text.length)
                    thoughtStartedAtMs.compareAndSet(0L, System.currentTimeMillis())
                }
                val newId = "a-${nextLocalId.getAndIncrement()}"
                mutateTimeline(
                    epoch = epoch,
                    eventSessionId = event.sessionId,
                    clearsBufferedTurnFinished = true,
                    mutator = { list ->
                        val last = list.lastOrNull()
                        if (last is TimelineItem.Chat && last.sender == "Agent") {
                            list[list.lastIndex] = last.copy(thought = last.thought + event.text)
                        } else {
                            list.add(TimelineItem.Chat(id = newId, sender = "Agent", body = "", thought = event.text))
                        }
                    },
                    uiUpdater = { current, list -> current.copy(items = list, isGenerating = true, activityLabel = NotificationLiveUpdates.pendingInteractiveTurnStatus(list) ?: "Thinking…") },
                )
            }
            is RedstartEvent.ToolCall -> {
                if (epoch != connectionEpoch.get()) return
                val isActive = matchesActiveSession(event.sessionId)
                val existingTool = if (isActive) _state.value.items.filterIsInstance<TimelineItem.Tool>().firstOrNull { it.toolCallId == event.toolCallId } else null
                val effectiveStatusHint = event.status.ifBlank { existingTool?.status ?: "in_progress" }
                val effectiveTitleHint = event.title.ifBlank { existingTool?.title ?: "Tool call" }
                val isQuestionTool = isAskQuestionToolTitle(effectiveTitleHint)
                val isAwaitingQuestion = isQuestionTool && (effectiveStatusHint == "in_progress" || effectiveStatusHint == "pending")
                if (isAwaitingQuestion && !replayBuffer.isBuffering && !bgIndexer.isIndexing(event.sessionId, epoch) && epoch == connectionEpoch.get()) {
                    if (notifiedQuestionToolIds.add(event.toolCallId)) {
                        val preview = parseAskQuestionDetail(event.detail)?.firstOrNull()?.question ?: "Agent is waiting for your answer."
                        val titleForSession = sessionTitleFor(event.sessionId)
                        if (!isActive) {
                            if (updateStateForEpoch(epoch) { ElicitationStateReducers.applyBackgroundAttention(it, event.sessionId, titleForSession, "needs your answer", "", showBgBanner()) }) {
                                notifyAwaiting(event.sessionId, titleForSession, preview, true, false, allowQuickReply = false, hostId = connHostId, epoch = epoch)
                            }
                        } else {
                            notifyAwaiting(event.sessionId, titleForSession, preview, true, true, allowQuickReply = true, hostId = connHostId, epoch = epoch)
                        }
                    }
                }
                if (!isActive || epoch != connectionEpoch.get()) return
                val extractedPlan = extractPlanStepsFromTool(effectiveTitleHint, event.detail)
                if (extractedPlan != null) {
                    if (!replayBuffer.bufferPlanIfReplaying(extractedPlan) { epoch == connectionEpoch.get() }) {
                        val wasGenerating = _state.value.isGenerating
                        if (updateStateForEpoch(epoch) { it.copy(planSteps = extractedPlan, isGenerating = true, activityLabel = NotificationLiveUpdates.pendingInteractiveTurnStatus(it.items) ?: "Working…") }) {
                            voiceCoordinator.onIncomingTurnActivity(wasGenerating)
                        }
                    }
                    if (isChecklistToolTitle(effectiveTitleHint)) return
                }
                val isGen = _state.value.isGenerating
                if (isGen) synchronized(turnToolCallIds) { turnToolCallIds.add(event.toolCallId) }
                val nextToolActivity = NotificationLiveUpdates.resolveToolTurnActivity(existingTool?.title, existingTool?.status, event.title, event.status)
                val appliedLive = mutateTimeline(
                    epoch = epoch,
                    eventSessionId = event.sessionId,
                    clearsBufferedTurnFinished = true,
                    mutator = { ElicitationStateReducers.upsertToolCallItem(it, event) },
                    uiUpdater = { current, list -> current.copy(items = list, isGenerating = true, activityLabel = NotificationLiveUpdates.resolveTurnStatusAfterInteractiveChange(list, nextToolActivity ?: current.activityLabel)) },
                )
                if (appliedLive && epoch == connectionEpoch.get() && (isQuestionTool || nextToolActivity?.startsWith("Running ") == true)) {
                    syncTurnServiceInteractiveStatus()
                }
            }
            is RedstartEvent.PlanUpdate -> {
                if (!matchesActiveSessionForEpoch(epoch, event.sessionId)) return
                if (!replayBuffer.bufferPlanIfReplaying(event.steps) { epoch == connectionEpoch.get() }) {
                    updateStateForEpoch(epoch) { it.copy(planSteps = event.steps) }
                }
            }
            is RedstartEvent.AvailableCommands -> if (!bgIndexer.isActiveForEpoch(epoch)) {
                updateStateForEpoch(epoch) { it.copy(slashCommands = ElicitationStateReducers.normalizeSlashCommands(event.commands)) }
            }
            is RedstartEvent.ConfigOptionsUpdated -> if (!bgIndexer.isActiveForEpoch(epoch)) {
                updateStateForEpoch(epoch) { it.copy(configOptions = event.options) }
            }
            is RedstartEvent.UsageUpdated -> if (!bgIndexer.isActiveForEpoch(epoch)) {
                updateStateForEpoch(epoch) { SessionLifecycleReducers.applyUsageEvent(it, event) }
            }
            is RedstartEvent.SessionInfoUpdated -> updateStateForEpoch(epoch) { cur ->
                cur.copy(sessions = AgentDialectHelpers.applySessionTitleUpdate(cur.sessions, event.sessionId, event.title, cur.cwd))
            }
            is RedstartEvent.CurrentModeUpdated -> {
                if (bgIndexer.isActiveForEpoch(epoch) || !matchesActiveSessionForEpoch(epoch, event.sessionId)) return
                updateStateForEpoch(epoch) { cur -> cur.copy(configOptions = AgentDialectHelpers.applyConfigOptionValue(cur.configOptions, "mode", event.modeId)) }
            }
            is RedstartEvent.TurnFinished -> {
                if (bgIndexer.isIndexing(event.sessionId, epoch) || epoch != connectionEpoch.get()) return
                if (!matchesActiveSession(event.sessionId)) {
                    if (!replayBuffer.isBuffering && event.sessionId.isNotBlank()) {
                        val titleForSession = sessionTitleFor(event.sessionId)
                        val showBanner = TurnActionBridge.isAppInForeground && showBgBanner()
                        if (updateStateForEpoch(epoch) { ElicitationStateReducers.applyBackgroundAttention(it, event.sessionId, titleForSession, "is waiting for your response", "", showBanner) }) {
                            notifyAwaiting(event.sessionId, titleForSession, "Agent finished and is waiting for your response.", false, false, hostId = connHostId, epoch = epoch)
                        }
                    }
                    if (epoch == connectionEpoch.get()) syncActiveTurns(expectedEpoch = epoch)
                    return
                }
                val sid = event.sessionId.ifBlank { _state.value.sessionId.orEmpty() }
                val bufferedTurnFinish = replayBuffer.recordTurnFinishedIfBuffering(sid, event.stopReason) { epoch == connectionEpoch.get() }
                if (!bufferedTurnFinish) {
                    var snapshot: List<TimelineItem>? = null
                    val applied = updateStateForEpoch(epoch) { current ->
                        snapshot = current.items
                        SessionHistoryReconciler.applyTurnFinished(current, event.stopReason)
                    }
                    if (!applied) return
                    val itemsToIndex = snapshot.orEmpty()
                    if (sid.isNotBlank()) {
                        viewModelScope.launch(Dispatchers.IO) {
                            if (epoch == connectionEpoch.get()) searchIndex.indexSession(sid, itemsToIndex, connHostId)
                        }
                    }
                }
                if (epoch != connectionEpoch.get()) return
                voiceCoordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = !bufferedTurnFinish && !isNonRelistenStopReason(event.stopReason))
                gitActions.invalidatePendingPoll(); workspaceInspector.refreshWorkspace(expectedEpoch = epoch); refreshSessions(expectedEpoch = epoch); syncActiveTurns(expectedEpoch = epoch)
                if (sid.isNotBlank()) refreshQueueForSession(sid, expectedEpoch = epoch)
                stopTurnServiceIfIdle()
            }
            is RedstartEvent.PermissionRequest -> {
                if (bgIndexer.isIndexing(event.sessionId, epoch) || epoch != connectionEpoch.get()) return
                val isActive = event.sessionId.isBlank() || matchesActiveSession(event.sessionId)
                val approveOption = ElicitationStateReducers.selectQuickApproveOption(event.options)
                val titleForSession = event.sessionId.takeIf { it.isNotBlank() }?.let(::sessionTitleFor)
                if (!isActive && event.sessionId.isNotBlank()) {
                    var hostSubText: String? = null; var capturedAgentId: String? = null
                    val applied = updateStateForEpoch(epoch) { cur ->
                        hostSubText = hostManager.notificationHostSubText(cur); capturedAgentId = cur.activeAgentId
                        ElicitationStateReducers.applyBackgroundAttention(cur, event.sessionId, titleForSession ?: "Session", "needs approval", event.title, showBgBanner())
                    }
                    if (applied && epoch == connectionEpoch.get()) {
                        RedstartNotifications.notifyPermissionRequest(
                            context = getApplication(), requestId = event.requestId, title = event.title,
                            approveOptionId = approveOption?.optionId, approveLabel = approveOption?.name?.take(18) ?: "Approve",
                            sessionId = event.sessionId, sessionTitle = titleForSession, isActiveSession = false,
                            hostId = connHostId.ifBlank { null }, hostName = hostSubText, agentId = capturedAgentId,
                        )
                    }
                    return
                }
                val curState = _state.value
                if (epoch != connectionEpoch.get() || curState.activeHostId != connHostId) return
                RedstartNotifications.notifyPermissionRequest(
                    context = getApplication(), requestId = event.requestId, title = event.title,
                    approveOptionId = approveOption?.optionId, approveLabel = approveOption?.name?.take(18) ?: "Approve",
                    sessionId = event.sessionId.takeIf { it.isNotBlank() }, sessionTitle = titleForSession,
                    isActiveSession = true, hostId = connHostId.ifBlank { null },
                    hostName = hostManager.notificationHostSubText(curState), agentId = curState.activeAgentId,
                )
                val permItem = TimelineItem.Permission(
                    id = "p-${event.requestId}-${nextLocalId.getAndIncrement()}",
                    requestId = event.requestId, title = event.title, options = event.options, questions = event.questions,
                )
                val appliedLive = mutateTimeline(
                    epoch = epoch, eventSessionId = event.sessionId, clearsBufferedTurnFinished = true,
                    mutator = { list -> ElicitationStateReducers.upsertPermissionItem(list, permItem) },
                    uiUpdater = { current, list -> current.copy(isGenerating = true, activityLabel = "Waiting for input…", hapticEventSeq = current.hapticEventSeq + 1, items = list) },
                )
                if (appliedLive && epoch == connectionEpoch.get()) syncTurnServiceInteractiveStatus()
                if (epoch == connectionEpoch.get()) voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true)
            }
            is RedstartEvent.ElicitationRequest -> handleElicitationRequest(epoch, connHostId, event)
            is RedstartEvent.ElicitationCompleted -> {
                if (bgIndexer.isIndexing(event.sessionId, epoch) || !matchesActiveSessionForEpoch(epoch, event.sessionId)) return
                if (replayBuffer.recordElicitationCompleted(_state, event.sessionId, event.elicitationId) { epoch == connectionEpoch.get() }) {
                    if (epoch == connectionEpoch.get()) { voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, clearSpeechSuppression = true); syncTurnServiceInteractiveStatus() }
                }
            }
            is RedstartEvent.PromptQueueUpdated -> handlePushQueueUpdate(epoch, event)
            is RedstartEvent.SessionCompacted -> {
                if (bgIndexer.isIndexing(event.sessionId, epoch) || !matchesActiveSessionForEpoch(epoch, event.sessionId)) return
                val cmpId = "cmp-${nextLocalId.getAndIncrement()}"
                mutateTimeline(epoch = epoch, eventSessionId = event.sessionId, mutator = { ElicitationStateReducers.appendCompactionDivider(it, cmpId, event.summary, event.freedTokens) }, uiUpdater = { cur, list -> cur.copy(items = list) })
            }
            is RedstartEvent.SubagentUpdated -> {
                if (bgIndexer.isIndexing(event.sessionId, epoch) || !matchesActiveSessionForEpoch(epoch, event.sessionId)) return
                val saId = "sa-${event.subagentId}-${nextLocalId.getAndIncrement()}"
                mutateTimeline(epoch = epoch, eventSessionId = event.sessionId, mutator = { ElicitationStateReducers.upsertSubagentItem(it, saId, event) }, uiUpdater = { cur, list -> cur.copy(items = list) })
            }
            is RedstartEvent.AuthCapabilitiesUpdated -> updateStateForEpoch(epoch) { it.copy(authSupportsLogout = event.supportsLogout, authMethods = event.methods) }
            is RedstartEvent.AuthRequired -> {
                if (bgIndexer.isActiveForEpoch(epoch)) return
                var hostSubText: String? = null; var capturedAgentId: String? = null
                val applied = updateStateForEpoch(epoch) {
                    hostSubText = hostManager.notificationHostSubText(it); capturedAgentId = it.activeAgentId
                    it.copy(pendingAuthPrompt = PendingAuthPrompt(event.message, event.methods.ifEmpty { it.authMethods }), hapticEventSeq = it.hapticEventSeq + 1)
                }
                if (applied && !TurnActionBridge.isAppInForeground && epoch == connectionEpoch.get()) {
                    RedstartNotifications.notifyTurnCompleted(
                        getApplication(), "Authentication required", event.message,
                        hostId = connHostId.ifBlank { null }, hostName = hostSubText, agentId = capturedAgentId,
                    )
                }
            }
            is RedstartEvent.ProtocolError -> {
                if (bgIndexer.isActiveForEpoch(epoch)) return
                val peId = "pe-${nextLocalId.getAndIncrement()}"
                updateStateForEpoch(epoch) { current ->
                    current.copy(items = current.items + TimelineItem.Chat(id = peId, sender = "Protocol", body = event.message))
                }
            }
            is RedstartEvent.RawNotification -> handleRawPhoneAction(epoch, connHostId, event.json)
        }
    }

    private fun handleRawPhoneAction(epoch: Long, connHostId: String, rawJson: String) {
        if (epoch != connectionEpoch.get()) return
        val obj = runCatching { JSONObject(rawJson) }.getOrNull() ?: return
        if (handleInteractiveResolvedJson(epoch, connHostId, obj)) return
        if (obj.optString("method") != "redstart/phone_action") return
        val params = obj.optJSONObject("params") ?: return
        when (params.optString("action")) {
            "attention_changed" -> if (epoch == connectionEpoch.get()) attentionCoordinator.refresh(expectedEpoch = epoch)
            "notify" -> { handlePhoneNotifyAction(epoch, connHostId, params); attentionCoordinator.refresh(expectedEpoch = epoch) }
            "turn_finished" -> { onRemoteTurnFinished(epoch, params); attentionCoordinator.markActiveSessionReadIfForeground(params.optString("sessionId"), expectedEpoch = epoch) }
            "turn_telemetry" -> sessionRefresher.applyLiveTurnTelemetry(epoch, params)
            "active_turns_changed" -> { handleActiveTurnsChanged(epoch, params); attentionCoordinator.refresh(expectedEpoch = epoch) }
            "refresh_sessions" -> if (epoch == connectionEpoch.get()) { refreshSessions(expectedEpoch = epoch); syncActiveTurns(expectedEpoch = epoch); attentionCoordinator.refresh(expectedEpoch = epoch) }
            "refresh_schedules" -> if (epoch == connectionEpoch.get()) workspaceInspector.refreshSchedules(expectedEpoch = epoch)
            "refresh_queue" -> if (epoch == connectionEpoch.get()) refreshQueueForSession(params.optString("sessionId").ifBlank { _state.value.sessionId }, expectedEpoch = epoch)
            "queued_dispatched" -> onQueuedPromptDispatched(epoch, params)
            "steer_failed" -> if (updateStateForEpoch(epoch) { SessionLifecycleReducers.applySteerFailed(it, params.optString("sessionId"), params.optString("error", "Prompt could not be delivered.")) }) {
                stopTurnServiceIfIdle(); syncActiveTurns(expectedEpoch = epoch)
            }
            "refresh_state" -> handlePhoneRefreshState(epoch, connHostId)
            else -> applyPhoneBridgeEvent(epoch, params)
        }
    }

    private fun handleInteractiveResolvedJson(epoch: Long, connHostId: String, obj: JSONObject): Boolean {
        val (sid, kind, reqIdJson) = ElicitationReplyHelper.parseInteractiveResolved(obj) ?: return false
        if (epoch != connectionEpoch.get()) return true
        if (kind == "permission") {
            reqIdJson.trim('"').toULongOrNull()?.let {
                RedstartNotifications.dismissPermissionNotification(getApplication(), it, connHostId.ifBlank { null }, _state.value.activeAgentId)
            }
        }
        if ((sid.isBlank() || matchesActiveSessionForEpoch(epoch, sid)) &&
            replayBuffer.recordInteractiveResolved(_state, sid, kind, reqIdJson) { epoch == connectionEpoch.get() }
        ) {
            if (epoch == connectionEpoch.get()) { voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true, clearSpeechSuppression = true); syncTurnServiceInteractiveStatus() }
        }
        return true
    }

    private fun handlePhoneNotifyAction(epoch: Long, connHostId: String, params: JSONObject) {
        val title = params.optString("title", "Redstart")
        val body = params.optString("body", "")
        val sid = params.optString("sessionId").takeIf { it.isNotBlank() }
        val rawAgent = params.optString("agentId").trim()
        val agentId = if (rawAgent.isEmpty()) null else ServerUrlResolver.sanitizeAgentId(rawAgent) ?: return
        val matchesAgent = agentId == null || agentId.equals(_state.value.activeAgentId, ignoreCase = true)
        val isActive = sid != null && matchesActiveSessionForEpoch(epoch, sid) && matchesAgent
        val fg = TurnActionBridge.isAppInForeground
        var hostSubText: String? = null
        val applied = updateStateForEpoch(epoch) { cur ->
            hostSubText = hostManager.notificationHostSubText(cur)
            SessionForegroundSync.applyNotifyBanner(cur, title, body, sid, isActive, fg, !showBgBanner(), agentId)
        }
        if (!applied || epoch != connectionEpoch.get()) return
        when {
            sid != null -> { notifyAwaiting(sid, title, body, false, isActive, hostId = connHostId, epoch = epoch, agentId = agentId ?: _state.value.activeAgentId); refreshSessions(expectedEpoch = epoch); workspaceInspector.refreshSchedules(expectedEpoch = epoch) }
            fg -> RedstartHaptics.vibrateAttention(getApplication())
            else -> RedstartNotifications.notifyTurnCompleted(getApplication(), title, body, hostId = connHostId.ifBlank { null }, hostName = hostSubText, agentId = agentId)
        }
    }

    private fun handleActiveTurnsChanged(epoch: Long, params: JSONObject) {
        if (epoch != connectionEpoch.get()) return
        syncActiveTurns(expectedEpoch = epoch)
        val targetSid = params.optString("sessionId")
        if (targetSid.isNotBlank() && targetSid == _state.value.sessionId && !hasActiveLocalPromptFor(targetSid)) {
            refreshCurrentSessionSnapshotSilently(expectedEpoch = epoch)
        }
    }

    private fun handlePhoneRefreshState(epoch: Long, connHostId: String) {
        viewModelScope.launch(Dispatchers.IO) {
            val s = _state.value
            if (epoch != connectionEpoch.get() || s.activeHostId != connHostId || s.url.isBlank()) return@launch
            val mode = runCatching { WorkspaceClient.fetchClientState(s.url, s.token) }.getOrNull()?.busySendMode
            if (epoch == connectionEpoch.get() && _state.value.activeHostId == connHostId) {
                applyRemoteBusySendMode(mode, expectedEpoch = epoch, expectedHostId = connHostId)
            }
        }
    }

    private fun applyPhoneBridgeEvent(params: JSONObject) = applyPhoneBridgeEvent(connectionEpoch.get(), params)

    private fun applyPhoneBridgeEvent(epoch: Long, params: JSONObject) {
        val ev = parsePhoneBridgeEvent(params) ?: return
        if (!updateStateForEpoch(epoch) { applyPhoneBridgeEventToState(it, ev) }) return
        if (ev is PhoneBridgeEvent.Speak && epoch == connectionEpoch.get()) {
            voiceCoordinator.speakPhoneAnnouncement(ev.text)
        }
    }

    private fun onRemoteTurnFinished(epoch: Long, params: JSONObject) {
        if (epoch != connectionEpoch.get()) return
        val sid = params.optString("sessionId")
        val reason = params.optString("stopReason").takeIf { it.isNotBlank() }
        if (sid.isNotBlank() && sid == _state.value.sessionId) {
            val buffered = replayBuffer.recordTurnFinishedIfBuffering(sid, reason) { epoch == connectionEpoch.get() }
            if (!buffered) {
                if (!updateStateForEpoch(epoch) { SessionHistoryReconciler.applyTurnFinished(it, reason) }) return
                refreshCurrentSessionSnapshotSilently(expectedEpoch = epoch)
            }
            if (epoch != connectionEpoch.get()) return
            voiceCoordinator.flushResponseSpeechAndMaybeRelisten(allowAutoRelisten = !buffered && !isNonRelistenStopReason(reason))
            stopTurnServiceIfIdle(); gitActions.invalidatePendingPoll(); workspaceInspector.refreshWorkspace(expectedEpoch = epoch); refreshQueueForSession(sid, expectedEpoch = epoch)
        } else if (sid.isNotBlank()) {
            if (!updateStateForEpoch(epoch) { it.copy(sessionsAwaitingAttention = it.sessionsAwaitingAttention + sid) }) return
        }
        if (epoch == connectionEpoch.get()) { syncActiveTurns(expectedEpoch = epoch); refreshSessions(expectedEpoch = epoch) }
    }

    private fun onQueuedPromptDispatched(epoch: Long, params: JSONObject) {
        if (epoch != connectionEpoch.get()) return
        val sid = params.optString("sessionId")
        if (sid.isBlank() || sid != _state.value.sessionId) return
        voiceCoordinator.clearTurnSpeechSuppression()
        val body = params.optString("text").ifBlank { params.optString("displayLabel") }
        val attachments = UserAttachments.parseJsonArray(params.optJSONArray("attachments"))
        if (body.isNotBlank() || attachments.isNotEmpty()) {
            val msgId = "u-${nextLocalId.getAndIncrement()}"
            mutateTimeline(
                epoch = epoch, eventSessionId = sid, clearsBufferedTurnFinished = true,
                mutator = { ElicitationStateReducers.dedupeAndAppendQueuedPrompt(it, msgId, body, attachments) },
                uiUpdater = { cur, list -> cur.copy(isGenerating = true, activityLabel = "Thinking…", planSteps = emptyList(), items = list) },
            )
        }
        if (epoch == connectionEpoch.get()) refreshQueueForSession(sid, expectedEpoch = epoch)
    }

    private fun handleElicitationRequest(epoch: Long, connHostId: String, event: RedstartEvent.ElicitationRequest) {
        if (bgIndexer.isIndexing(event.sessionId, epoch) || epoch != connectionEpoch.get()) return
        val isActive = event.sessionId.isBlank() || matchesActiveSession(event.sessionId)
        val sid = event.sessionId.ifBlank { _state.value.sessionId.orEmpty() }
        val title = sid.takeIf { it.isNotBlank() }?.let(::sessionTitleFor) ?: "Redstart"
        if (!isActive && event.sessionId.isNotBlank()) {
            if (updateStateForEpoch(epoch) { ElicitationStateReducers.applyBackgroundAttention(it, event.sessionId, title, "needs input", event.message, showBgBanner()) }) {
                notifyAwaiting(sid, title, event.message, true, false, allowQuickReply = false, hostId = connHostId, epoch = epoch)
            }
            return
        }
        if (sid.isNotBlank()) notifyAwaiting(sid, title, event.message, true, true, allowQuickReply = true, hostId = connHostId, epoch = epoch)
        val item = ElicitationStateReducers.buildElicitationItem("el-${event.requestIdJson}-${nextLocalId.getAndIncrement()}", event)
        val appliedLive = mutateTimeline(
            epoch = epoch, eventSessionId = event.sessionId, clearsBufferedTurnFinished = true,
            mutator = { ElicitationStateReducers.upsertElicitationItem(it, item) },
            uiUpdater = { cur, list -> cur.copy(isGenerating = true, activityLabel = "Waiting for input…", hapticEventSeq = cur.hapticEventSeq + 1, items = list) },
        )
        if (appliedLive && epoch == connectionEpoch.get()) syncTurnServiceInteractiveStatus()
        if (epoch == connectionEpoch.get()) voiceCoordinator.syncDrivingModeState(checkInteractiveItems = true)
    }

    private fun handlePushQueueUpdate(epoch: Long, event: RedstartEvent.PromptQueueUpdated) {
        if (event.sessionId.isBlank() || epoch != connectionEpoch.get()) return
        val mapped = ElicitationStateReducers.mapQueuedSnapshots(event.items)
        val replaced = synchronized(connectSetupLock) {
            if (epoch != connectionEpoch.get()) return
            promptQueueStore.replaceSession(event.sessionId, mapped)
        }
        updateStateForEpoch(epoch) { cur -> if (cur.sessionId == event.sessionId) cur.copy(queuedPrompts = replaced) else cur }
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
            sessionId?.let { removeDraft(it) }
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
