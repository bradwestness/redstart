package cc.westness.redstart

import android.app.Application
import android.content.Context
import android.net.Uri
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import cc.westness.redstart.ui.theme.ChatFontPreference
import cc.westness.redstart.ui.theme.ChatTextSizePreference
import cc.westness.redstart.ui.theme.ThemePreference
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.redstart_core.ClientCoreActor
import uniffi.redstart_core.CorePtyTabSummary
import uniffi.redstart_core.RedstartClient
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.SessionInfo
import java.util.concurrent.atomic.AtomicLong

class RedstartViewModel(application: Application) : AndroidViewModel(application) {
    private val prefs = application.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE)
    private val voice = VoiceController(application)
    private val audioRecorder = AudioClipRecorder(application)
    private val lanDiscovery = LanDiscovery(application)
    private val vpnMonitor = TailscaleVpnMonitor(application)
    private val mediaButton: MediaButtonController = MediaButtonController(application) { keyCode ->
        voiceCoordinator.handleMediaButtonKey(keyCode, mediaButton)
    }
    private val initialUiState = RedstartPrefsStore.loadInitialUiState(prefs) { mediaButton.setEnabled(it) }
    private val searchIndex = SessionSearchIndex(
        context = application,
        legacyMigrationHostId = HostProfileStore.legacySearchHostId(prefs) ?: initialUiState.activeHostId,
        onSchemaV3Ready = { HostProfileStore.clearLegacySearchHostId(prefs) },
    )
    private val _state = MutableStateFlow(initialUiState)
    val state: StateFlow<RedstartUiState> = _state.asStateFlow()

    internal val coreActor = ClientCoreActor()
    private val connectionEpoch = AtomicLong(0L)
    private val selectSessionGen = AtomicLong(0L)
    private val turnGeneration = AtomicLong(0L)
    private val clientHolder = ClientConnectionHolder()
    private val pendingConnectActions = PendingConnectActionCoordinator(coreActor)
    private val cleanupTracker = DetachedCleanupTracker(searchIndex)
    private val reconnectCoordinator = AutoReconnectCoordinator()
    private val silentSnapshotGate = SilentSnapshotGate(coreActor)
    private val hostManager = HostManagerCoordinator(prefs, viewModelScope, _state, searchIndex, connectionEpoch::get)
    private val workspaceInspector = WorkspaceInspectorCoordinator(
        viewModelScope, _state, connectionEpoch::get, coreActor.domainSlots("inspector"), hostManager::updateHostMeta,
    )
    private val panelsCoordinator = DynamicPanelsCoordinator(
        viewModelScope, _state, connectionEpoch::get, coreActor.domainSlots("panels"),
        onRefreshQueue = { sid -> sessionRefresher.refreshQueueForSession(sid) },
    )
    internal val attentionCoordinator = AttentionInboxCoordinator(
        scope = viewModelScope,
        state = _state,
        connectionEpoch = connectionEpoch,
        onJumpToAgentSession = { agentId, sessionId, cwd -> selectAgentAndSession(agentId, sessionId, cwd) },
        onActionError = { msg -> _state.update { it.withBanner(msg) } },
        core = coreActor.attention(),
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
            onHandsFreeModeExited = { fleet.setHandsFreeModeFleetAlertsActive(false) },
        ),
    )
    private val bgIndexer = BackgroundSessionIndexer(viewModelScope, searchIndex)
    internal val serverSelfUpdate = ServerSelfUpdateCoordinator(viewModelScope, { _state.value }, { fn -> _state.update(fn) }) { s ->
        connect(s.url, s.cwd, s.token, s.hostName, preferredSessionId = s.sessionId, isAutoReconnect = true)
    }
    internal val fleet: FleetCoordinator = FleetCoordinator(
        scope = viewModelScope,
        state = _state,
        searchIndex = searchIndex,
        onSelectHostAndSession = { hid, sid, draft -> selectHostAndSession(hid, sid, draft) },
        onSelectHostProfile = ::selectHostProfile,
        onSelectAgentAndSession = { agentId, sessionId -> selectAgentAndSession(agentId, sessionId) },
        onApplySyncedPrefs = { map ->
            FleetMergeHelpers.applySyncedPrefsToState(map, _state, prefs, { v, r -> voice.configureTts(v, r, _state.value.speechPitch) }) { mode ->
                hostManager.updateActiveHost { it.copy(busySendMode = mode.wireValue) }
            }
        },
        onSpeakHandsFreeAlert = { msg -> if (_state.value.isHandsFreeMode) voiceCoordinator.speakPhoneAnnouncement(msg) },
        onSelectHostAndAgentSession = ::selectHostAndSession,
        onReconnectAfterSelfUpdate = { s -> connect(s.url, s.cwd, s.token, s.hostName, preferredSessionId = s.sessionId, isAutoReconnect = true) },
        slots = coreActor.domainSlots("fleet"),
    )
    internal val inlineReview: InlineDiffReviewCoordinator = InlineDiffReviewCoordinator(_state, ::sendPrompt)
    internal val worktrees: WorktreeCoordinator = WorktreeCoordinator(
        viewModelScope, _state, { cwd -> sessionSwitch.startNewSessionInCwdForWorktree(cwd) }, ::refreshWorkspace, connectionEpoch::get,
    )
    internal val gitActions: GitActionsCoordinator = GitActionsCoordinator.fromState(
        viewModelScope, _state, connectionEpoch::get,
        onRefresh = { epoch -> workspaceInspector.refreshWorkspace(expectedEpoch = epoch); worktrees.refreshAll(expectedEpoch = epoch) },
    )
    private val promptQueueStore = PromptQueueStore()
    private val sessionRefresher: SessionRefreshCoordinator<RedstartClient> = SessionRefreshCoordinator(
        scope = viewModelScope,
        state = _state,
        clientProvider = { clientHolder.current },
        listSessionsFromClient = { it.listSessionsParsed() },
        promptQueueStore = promptQueueStore,
        searchIndex = searchIndex,
        silentSnapshotGate = silentSnapshotGate,
        callbacks = SessionRefreshCallbacks(
            currentEpoch = connectionEpoch::get,
            hasActiveLocalPromptFor = { sid -> rt.hasActiveLocalPromptFor(sid) },
            onTurnStateSynced = { was, now -> voiceCoordinator.onSyncedActiveTurnState(was, now); rt.stopTurnServiceIfIdle() },
        ),
        coreActor = coreActor,
    )

    internal val rt: ViewModelRuntime = ViewModelRuntime(
        application = application,
        prefs = prefs,
        scope = viewModelScope,
        state = _state,
        voice = voice,
        lanDiscovery = lanDiscovery,
        vpnMonitor = vpnMonitor,
        mediaButton = mediaButton,
        searchIndex = searchIndex,
        clientHolder = clientHolder,
        pendingConnectActions = pendingConnectActions,
        cleanupTracker = cleanupTracker,
        reconnectCoordinator = reconnectCoordinator,
        silentSnapshotGate = silentSnapshotGate,
        hostManager = hostManager,
        workspaceInspector = workspaceInspector,
        panelsCoordinator = panelsCoordinator,
        attentionCoordinator = attentionCoordinator,
        voiceCoordinator = voiceCoordinator,
        bgIndexer = bgIndexer,
        serverSelfUpdate = serverSelfUpdate,
        fleet = fleet,
        worktrees = worktrees,
        gitActions = gitActions,
        promptQueueStore = promptQueueStore,
        sessionRefresher = sessionRefresher,
        coreActor = coreActor,
        connectionEpoch = connectionEpoch,
        selectSessionGen = selectSessionGen,
        turnGeneration = turnGeneration,
    )
    internal val connection = ConnectionCoordinator(rt)
    internal val sessionSwitch = SessionSwitchCoordinator(rt)
    internal val promptTurns = PromptTurnCoordinator(rt)
    internal val eventCoordinator = RedstartEventCoordinator(rt)
    private val settingsAndTriggers = SettingsAndTriggerCoordinator(rt)

    init {
        rt.bindBus(createCoordinatorBus(connection, sessionSwitch, promptTurns, eventCoordinator, ::closeHostManager))
        RedstartNotifications.ensureChannels(application)
        registerNotificationHandlers()
        startDeviceMonitors()
        startInitialConnection()
    }

    private fun registerNotificationHandlers() {
        TurnActionBridge.registerNotificationHandlers(
            owner = this,
            onCancelTurn = { settle -> cancelActiveTurn(settle) },
            onPermissionDecision = { reqId, optId, settle -> respondToPermissionById(reqId, optId, settle) },
            onQuickReply = promptTurns::handleNotificationQuickReply,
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
    }

    private fun startDeviceMonitors() {
        val initial = _state.value
        voice.configureTts(voiceName = initial.selectedVoiceName, rate = initial.speechRate, pitch = initial.speechPitch)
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
                voiceCoordinator.syncHandsFreeModeState()
            }
        }
        viewModelScope.launch {
            lanDiscovery.hosts.collect { hosts -> _state.update { it.copy(discoveredHosts = hosts) } }
        }
        viewModelScope.launch {
            var prevVpnActive = vpnMonitor.isVpnCurrentlyActive()
            _state.update { it.copy(isVpnActive = prevVpnActive) }
            vpnMonitor.vpnActive.collect { active ->
                _state.update { it.copy(isVpnActive = active, needsTailscaleReminder = if (active) false else it.needsTailscaleReminder) }
                if (active && !prevVpnActive) {
                    val cur = _state.value
                    if (SessionLifecycleReducers.shouldAutoReconnect(cur, connectInFlight = false, connectJobActive = rt.connectJob?.isActive == true)) {
                        reconnectCoordinator.cancel(resetAttempts = true)
                        connect(cur.url, cur.cwd, cur.token, cur.hostName, preferredSessionId = cur.sessionId, isAutoReconnect = true)
                    }
                }
                prevVpnActive = active
            }
        }
    }

    private fun startInitialConnection() {
        val saved = _state.value
        val savedUrl = saved.url
        if (savedUrl.isNotBlank()) {
            val needsVpnNow = TailscaleDetector.isTailscaleUrl(savedUrl) && !vpnMonitor.isVpnCurrentlyActive()
            if (needsVpnNow) {
                _state.update { it.copy(connectionState = "Waiting for Tailscale", needsTailscaleReminder = true) }
            }
            connection.connectInternal(
                HostConnectParams(
                    url = savedUrl,
                    cwd = saved.cwd,
                    token = saved.token,
                    hostName = saved.hostName,
                    preferredSessionId = saved.sessionId,
                    quietFailure = true,
                ),
                isAutoReconnect = needsVpnNow,
            )
        } else {
            lanDiscovery.start()
            _state.update { it.copy(showConnectionEditor = true) }
        }
    }

    override fun onCleared() {
        val clearedEpoch = connectionEpoch.incrementAndGet()
        turnGeneration.incrementAndGet()
        selectSessionGen.incrementAndGet()
        pendingConnectActions.resetForTeardown(clearedEpoch)
        val activeClient = clientHolder.markCleared()
        rt.activePromptJob?.cancel(CancellationException("Session closed"))
        rt.activePromptOwner.set(null)
        reconnectCoordinator.release()
        rt.connectJob?.cancel()
        rt.selectSessionJob?.cancel()
        silentSnapshotGate.cancelAndReset()
        workspaceInspector.cancelAll(); panelsCoordinator.resetForHostChange(); gitActions.resetForHostChange()
        attentionCoordinator.clear(); fleet.clear()
        hostManager.cancelDiscovery()
        rt.searchJob?.cancel()
        bgIndexer.cancel()
        if (TurnActionBridge.unregisterHandlers(this)) rt.stopTurnService()
        if (activeClient != null) CoroutineScope(Dispatchers.IO).launch { runCatching { activeClient.disconnect() } }
        voiceCoordinator.release(); coreActor.shutdown()
        cleanupTracker.closeIndexAfterPending()
        vpnMonitor.release(); lanDiscovery.release(); mediaButton.release(); voice.release()
        super.onCleared()
    }

    // --- Preferences & Voice ---
    fun selectVoice(voiceName: String?) = settingsAndTriggers.selectVoice(voiceName)
    fun setSpeechRate(rate: Float) = settingsAndTriggers.setSpeechRate(rate)
    fun setSpeechPitch(pitch: Float) = settingsAndTriggers.setSpeechPitch(pitch)
    fun previewVoice() = voice.previewVoice()
    fun toggleVoiceReplies() = settingsAndTriggers.toggleVoiceReplies()
    fun setHandsFreeEnabled(enabled: Boolean) = settingsAndTriggers.setHandsFreeEnabled(enabled)
    fun setRawAudioPromptsEnabled(enabled: Boolean) = settingsAndTriggers.updateBoolPref("raw_audio_prompts", enabled, "ptt_raw_audio") { it.copy(rawAudioPromptsEnabled = enabled) }
    fun setVolumeKeyPttEnabled(enabled: Boolean) = settingsAndTriggers.updateBoolPref("volume_key_ptt_enabled", enabled) { it.copy(volumeKeyPttEnabled = enabled) }
    fun setMediaButtonEnabled(enabled: Boolean) { settingsAndTriggers.updateBoolPref("media_button_enabled", enabled) { it.copy(mediaButtonEnabled = enabled) }; mediaButton.setEnabled(enabled) }
    fun setPttAutoSendEnabled(enabled: Boolean) = settingsAndTriggers.updateBoolPref("ptt_auto_send", enabled, "ptt_auto_send") { it.copy(pttAutoSendEnabled = enabled) }
    fun setEnterToSendEnabled(enabled: Boolean) = settingsAndTriggers.updateBoolPref("enter_to_send", enabled, "enter_to_send") { it.copy(enterToSendEnabled = enabled) }
    fun setConciseModeEnabled(enabled: Boolean) = settingsAndTriggers.updateBoolPref("concise_mode_enabled", enabled, "concise_mode") { it.copy(conciseModeEnabled = enabled) }
    fun setBusySendMode(mode: BusySendMode) = settingsAndTriggers.setBusySendMode(mode)
    fun setAutoArchiveDays(days: Int) = settingsAndTriggers.setAutoArchiveDays(days)
    fun setUnifiedMenuTab(tab: UnifiedFilterTab) = settingsAndTriggers.setUnifiedMenuTab(tab)
    fun setThemePreference(preference: ThemePreference) = settingsAndTriggers.setThemePreference(preference)
    fun setChatFontPreference(preference: ChatFontPreference) = settingsAndTriggers.setChatFontPreference(preference)
    fun setChatTextSizePreference(preference: ChatTextSizePreference) = settingsAndTriggers.setChatTextSizePreference(preference)
    fun toggleSpeakTurn(itemId: String, body: String) = voiceCoordinator.toggleSpeakTurn(itemId, body)
    fun stopSpeaking() = voiceCoordinator.stopSpeaking()
    fun startPushToTalk(draftPrefix: String = "", allowRawAudio: Boolean = true, continuousUntilStopped: Boolean = true, onSent: () -> Unit = {}) =
        voiceCoordinator.startPushToTalk(draftPrefix, allowRawAudio, continuousUntilStopped, onSent)
    fun latchPushToTalk() = voiceCoordinator.latchPushToTalk()
    fun stopPushToTalk() = voiceCoordinator.stopPushToTalk()
    fun cancelPushToTalk() = voiceCoordinator.cancelPushToTalk()
    fun enterHandsFreeMode(): Boolean = voiceCoordinator.enterHandsFreeMode().also { if (it) fleet.setHandsFreeModeFleetAlertsActive(true) }
    fun exitHandsFreeMode() = voiceCoordinator.exitHandsFreeMode()
    fun toggleHandsFreeModePause() = voiceCoordinator.toggleHandsFreeModePause()
    fun onHandsFreeModeTap(allowCancelTurn: Boolean) = voiceCoordinator.onHandsFreeModeTap(allowCancelTurn)
    internal fun setDebugVoiceVisual(listening: Boolean, speaking: Boolean, rmsDb: Float) = voiceCoordinator.debugVoice.setVisual(listening, speaking, rmsDb)
    internal fun injectDebugHandsFreeTranscript(spoken: String) = voiceCoordinator.debugVoice.injectTranscript(spoken)

    // --- Auth, Attachments, Triggers, Pairing & UI State ---
    fun dismissAuthPrompt() { _state.update { it.copy(pendingAuthPrompt = null) } }
    fun authenticateAgent(methodId: String) = settingsAndTriggers.runAuthOp("Authenticated ($methodId)", "Auth failed") { it.authenticate(methodId) }
    fun logoutAgent() = settingsAndTriggers.runAuthOp("Signed out of agent", "Sign out failed") { it.logout() }
    fun updateMcpServers(raw: String) { hostManager.updateActiveHost { it.copy(mcpServersRaw = raw) }; _state.update { it.copy(mcpServersRaw = raw) } }
    fun updateAdditionalDirs(raw: String) { hostManager.updateActiveHost { it.copy(additionalDirs = raw) }; _state.update { it.copy(additionalDirs = raw) } }
    fun removePendingResource(uri: String) { _state.update { it.copy(pendingResources = it.pendingResources.filterNot { r -> r.uri == uri }) } }
    fun attachImageUri(uri: Uri, deleteCaptureAfterEncode: Boolean = false) = settingsAndTriggers.attachImageUri(uri, deleteCaptureAfterEncode)
    fun removePendingImage(id: String) { _state.update { it.copy(pendingImages = it.pendingImages.filterNot { img -> img.id == id }) } }
    fun applySharedText(text: String) = settingsAndTriggers.applySharedText(text)
    fun consumeSharedDraftText() { _state.update { it.copy(sharedDraftText = null) } }
    fun appendDraftText(snippet: String) = settingsAndTriggers.appendDraftText(snippet)
    fun showTransientBanner(message: String) = _state.update { it.withBanner(message) }
    fun showBannerNotice(message: String) = _state.update { it.withBanner(message) }
    fun handleTriggerUri(rawUri: String) = settingsAndTriggers.handleTriggerUri(rawUri)
    fun dismissPendingTrigger() { _state.update { it.copy(pendingTriggerConfirmation = null) } }
    fun confirmPendingTrigger() = settingsAndTriggers.confirmPendingTrigger()
    fun handleExternalPairingUri(raw: String) = settingsAndTriggers.handleExternalPairingUri(raw)
    fun dismissPendingPairing() = _state.update { it.copy(pendingPairingConfirmation = null) }
    fun confirmPendingPairing() = settingsAndTriggers.confirmPendingPairing()
    fun applyPairingPayload(raw: String) = settingsAndTriggers.applyPairingPayload(raw)
    fun requestQuickVoice() = _state.update { it.copy(pendingQuickVoice = true) }
    fun consumeQuickVoice() = _state.update { it.copy(pendingQuickVoice = false) }
    fun consumePhoneUrl() = _state.update { it.copy(pendingPhoneUrl = null) }
    fun consumePhoneClipboard() = _state.update { it.copy(pendingPhoneClipboard = null) }
    fun consumePhoneFile() = _state.update { it.copy(pendingPhoneFile = null) }
    fun consumeSuggestedCommand() = _state.update { it.copy(pendingSuggestedCommand = null) }
    fun dismissPtyAttention() = _state.update { it.copy(pendingPtyAttention = null) }
    fun dismissVirtualDisplayTakeover() = _state.update { it.copy(pendingVirtualDisplayTakeover = null) }
    fun syncPtyTabsAttention(tabs: List<CorePtyTabSummary>) = _state.update { syncPtyAttentionIdsFromTabs(it, tabs) }
    fun consumeMcpReconnect() = _state.update(::dismissPendingMcpReconnectInState)
    fun dismissPendingHumanOp(opId: String) = _state.update { dismissPendingHumanOpInState(it, opId) }
    fun reconcilePendingHumanOps(url: String, ops: List<PendingHumanOpUi>, beforeIds: Set<String>) = _state.update { reconcilePendingHumanOpsInState(it, url, ops, beforeIds) }
    fun updateComposerDraft(text: String) { _state.update { it.copy(composerDraft = text) } }
    fun dismissBanner() = _state.update { it.clearBanner() }
    fun dismissCompatibilityBanner() = _state.update(SessionLifecycleReducers::dismissCompatibilityBanner)
    fun dismissErrorDialog() = _state.update { it.copy(errorDialogMessage = null) }
    fun setSessionFilter(filter: SessionFilter) = _state.update { it.copy(sessionFilter = filter) }

    // --- Lifecycle & Connection ---
    fun reconnectNow() = connection.reconnectNow()
    fun connect(url: String, cwd: String, token: String? = _state.value.token, hostName: String = _state.value.hostName, preferredSessionId: String? = null, isAutoReconnect: Boolean = false) =
        connection.connect(url, cwd, token, hostName, preferredSessionId, isAutoReconnect)
    fun connectFromSettings(url: String, cwd: String, name: String? = null, tokenOverride: String? = null) {
        hostManager.resolveSettingsConnect(url, cwd, name, tokenOverride)?.let(connection::connectInternal)
    }
    fun connectToDiscoveredHost(host: DiscoveredLanHost) {
        lanDiscovery.stop()
        hostManager.resolveDiscoveredLanConnect(host)?.let(connection::connectInternal)
    }
    fun selectHostProfile(profile: SavedHostProfile) = connection.connectInternal(
        HostConnectParams(profile.url, profile.defaultCwd, profile.token, profile.name, preferredSessionId = profile.lastSessionId, targetHostId = profile.id, serverHostId = profile.serverHostId),
    )
    fun openHostManager(editHostId: String? = null) {
        lanDiscovery.start()
        if (_state.value.isConnected) { hostManager.refreshTailnetHosts(forceRefresh = false); fleet.refreshHealth(checkUpdates = false) }
        _state.update { it.copy(showHostManager = true, editingHostId = editHostId) }
    }
    fun closeHostManager() { lanDiscovery.stop(); _state.update { it.copy(showHostManager = false, editingHostId = null) } }
    fun startEditingHost(hostId: String?) = _state.update { it.copy(editingHostId = hostId) }
    fun refreshTailnetHosts(forceRefresh: Boolean = true) = hostManager.refreshTailnetHosts(forceRefresh)
    fun toggleConnectionEditor() {
        val next = !_state.value.showConnectionEditor
        if (next) { lanDiscovery.start(); if (_state.value.isConnected) hostManager.refreshTailnetHosts(forceRefresh = false) } else lanDiscovery.stop()
        _state.update { it.copy(showConnectionEditor = next) }
    }

    fun onAppForegrounded() {
        val vpnNow = vpnMonitor.isVpnCurrentlyActive()
        _state.update { it.copy(isVpnActive = vpnNow, needsTailscaleReminder = if (vpnNow) false else it.needsTailscaleReminder) }
        voiceCoordinator.onAppLifecycleChanged(paused = false)
        val s = _state.value
        if (s.isConnected) fleet.refreshInbox(); if (s.showConnectionEditor) lanDiscovery.start()
        rt.stopTurnServiceIf { val cur = _state.value; !cur.isGenerating && !NotificationQuickReply.hasActiveBackgroundReplies() }
        s.sessionId?.let { activeSid ->
            RedstartNotifications.clearSessionNotification(getApplication(), activeSid, s.activeHostId.ifBlank { null })
            _state.update { SessionHistoryReconciler.clearSessionAttention(it, activeSid) }
        }
        if (SessionLifecycleReducers.shouldAutoReconnect(s, pendingConnectActions.isConnectInFlight(), rt.connectJob?.isActive == true)) {
            reconnectCoordinator.cancel(resetAttempts = true)
            connect(s.url, s.cwd, s.token, s.hostName, preferredSessionId = s.sessionId, isAutoReconnect = true)
        } else if (s.url.isNotBlank() && s.isConnected && !pendingConnectActions.isConnectInFlight()) {
            syncActiveTurns()
            if (!s.sessionId.isNullOrBlank()) attentionCoordinator.markRead(s.sessionId) else attentionCoordinator.refresh()
            sessionRefresher.refreshCurrentSessionSnapshotSilently()
            voiceCoordinator.resumeHandsFreeModeListeningIfEligible(); fleet.resumeHandsFreeModeFleetAlertsIfEligible()
        }
    }

    fun onAppPausing() {
        voiceCoordinator.onAppLifecycleChanged(paused = true, backgrounded = false)
        val s = _state.value
        val activeWork = s.isGenerating || NotificationQuickReply.hasActiveBackgroundReplies()
        if (s.isConnected && activeWork && UnifiedPushManager.shouldStartTurnService(getApplication(), s)) {
            val status = if (s.isGenerating) NotificationLiveUpdates.resolveTurnStatusAfterInteractiveChange(s.items, s.activityLabel ?: "Thinking…") else "Thinking…"
            if (RedstartTurnService.startOrUpdate(getApplication(), rt.activeSessionTitle(), status, showStopAction = s.isGenerating, hostId = s.activeHostId.ifBlank { null })) {
                rt.syncTurnServiceInteractiveStatus()
            }
        }
    }

    fun onAppBackgrounded() {
        lanDiscovery.stop()
        voiceCoordinator.onAppLifecycleChanged(paused = true, backgrounded = true)
        rt.stopTurnServiceIfIdle()
    }

    // --- Sessions, Workspace & Attention ---
    fun syncActiveTurns(expectedEpoch: Long? = null) = sessionRefresher.syncActiveTurns(expectedEpoch)
    fun refreshCurrentSession() { sessionRefresher.refreshCurrentSessionSnapshotSilently(); rt.refreshSessionsAndWorktrees(null) }
    fun refreshSessions(expectedEpoch: Long? = null) = rt.refreshSessionsAndWorktrees(expectedEpoch)
    fun refreshAvailableAgents(expectedEpoch: Long? = null) = sessionRefresher.refreshAvailableAgents(expectedEpoch)
    fun selectHostAndSession(hostId: String?, sessionId: String, prefillDraft: String? = null, agentId: String? = null, fallbackCwd: String? = null) =
        sessionSwitch.selectHostAndSession(hostId, sessionId, prefillDraft, agentId, fallbackCwd)
    fun selectSessionById(sessionId: String, prefillDraft: String? = null, fallbackCwd: String? = null) =
        sessionSwitch.selectSessionById(sessionId, prefillDraft, fallbackCwd)
    fun selectAgent(agent: ServerAgentInfo, targetSessionId: String? = null, targetCwd: String? = null, prefillDraft: String? = null) =
        sessionSwitch.selectAgent(agent, targetSessionId, targetCwd, prefillDraft)
    fun selectAgentAndSession(agentId: String?, sessionId: String, cwd: String? = null, prefillDraft: String? = null) =
        sessionSwitch.selectAgentAndSession(agentId, sessionId, cwd, prefillDraft)
    fun selectSession(session: SessionInfo) = sessionSwitch.selectSession(session)
    fun startNewSession() = sessionSwitch.startNewSessionInCwd(_state.value.cwd)
    fun clearCurrentSession() = sessionSwitch.clearCurrentSession()
    fun renameCurrentSession(newTitle: String) = sessionSwitch.renameCurrentSession(newTitle)
    fun startNewSessionInCwd(targetCwd: String) = sessionSwitch.startNewSessionInCwd(targetCwd)
    fun forkSession(session: SessionInfo) = sessionSwitch.forkSession(session)
    fun archiveSession(session: SessionInfo, onSynced: (() -> Unit)? = null) = sessionSwitch.updateSessionFlag(session.id, archived = true, onSynced = onSynced)
    fun unarchiveSession(session: SessionInfo, onSynced: (() -> Unit)? = null) = sessionSwitch.updateSessionFlag(session.id, archived = false, onSynced = onSynced)
    fun togglePinSession(session: SessionInfo) = sessionSwitch.updateSessionFlag(session.id, pinned = session.id !in _state.value.pinnedSessionIds)
    fun setSessionPinned(session: SessionInfo, pinned: Boolean, onSynced: (() -> Unit)? = null) = sessionSwitch.updateSessionFlag(session.id, pinned = pinned, onSynced = onSynced)
    fun closeSession(session: SessionInfo) = sessionSwitch.closeSession(session)
    fun updateSessionSearch(query: String) = settingsAndTriggers.updateSessionSearch(query)
    internal fun saveHostProfile(input: HostEditInput, connectAfter: Boolean = false): Boolean = settingsAndTriggers.saveHostProfile(input, connectAfter)
    fun deleteHostProfile(hostId: String) = settingsAndTriggers.deleteHostProfile(hostId)

    fun refreshWorkspace() { gitActions.invalidatePendingPoll(); workspaceInspector.refreshWorkspace(); panelsCoordinator.refreshPanels(); worktrees.refreshAll() }
    fun refreshSessionPanels() = panelsCoordinator.refreshPanels()
    fun togglePanelChecklist(panelId: String, checklistId: String, itemId: String, checked: Boolean) = panelsCoordinator.toggleChecklistItem(panelId, checklistId, itemId, checked)
    fun invokePanelAction(panelId: String, actionId: String, value: String? = null) = panelsCoordinator.invokeAction(panelId, actionId, value)
    fun dismissSessionPanel(panelId: String) = panelsCoordinator.dismissPanel(panelId)
    fun searchWorkspaceFiles(query: String, includeExcluded: Boolean? = null) = workspaceInspector.searchWorkspaceFiles(query, includeExcluded)
    fun openGitHistory(path: String? = null, includeCheckpoints: Boolean? = null) = workspaceInspector.openGitHistory(path, includeCheckpoints)
    suspend fun browseDirectories(path: String, hostId: String? = null): DirectoryListUi? = workspaceInspector.browseDirectories(path, hostId)
    fun openCommitDiff(hash: String) = workspaceInspector.openCommitDiff(hash)
    fun openAllChangesDiff(mode: String = "working", filterPaths: List<String>? = null) = workspaceInspector.openAllChangesDiff(mode, filterPaths)
    internal suspend fun loadDiffContext(path: String, gitRef: String?, startLine: Int, endLine: Int, repoRelative: Boolean = false): DiffContextSliceUi? = workspaceInspector.loadDiffContext(path, gitRef, startLine, endLine, repoRelative)
    fun openGitDiff(path: String) = workspaceInspector.openGitDiff(path)
    fun openWorkspaceFile(path: String) = workspaceInspector.openWorkspaceFile(path)
    fun closeFilePreview() = workspaceInspector.closeFilePreview()
    fun attachWorkspaceFileToPrompt(relPath: String) = workspaceInspector.attachWorkspaceFileToPrompt(relPath)
    fun refreshSchedules() = workspaceInspector.refreshSchedules()
    fun saveSchedule(req: SaveScheduleRequest, onResult: ((Boolean) -> Unit)? = null) = workspaceInspector.saveSchedule(req, onResult)
    fun deleteSchedule(id: String) = workspaceInspector.deleteSchedule(id)
    fun runScheduleNow(id: String) = workspaceInspector.runScheduleNow(id)

    fun refreshAttentionInbox() = attentionCoordinator.refresh()
    fun jumpToAttentionItem(item: AttentionItemUi) = attentionCoordinator.jumpToItem(item)
    fun respondAttentionPermission(item: AttentionItemUi, optionId: String?, cancelled: Boolean) = attentionCoordinator.respondPermission(item, optionId, cancelled)
    fun respondAttentionElicitation(item: AttentionItemUi, action: String) = attentionCoordinator.respondElicitation(item, action)
    fun markAttentionSessionRead(sessionId: String) = attentionCoordinator.markRead(sessionId)
    fun markAllAttentionRead() = attentionCoordinator.markAllRead()
    fun dismissAttentionFeedback() = attentionCoordinator.dismissFeedback()

    // --- Prompts, Queue & Interactive Responses ---
    fun removeQueuedPrompt(id: String) = promptTurns.removeQueuedPrompt(id)
    fun editQueuedPrompt(id: String) = promptTurns.editQueuedPrompt(id)
    fun sendQueuedPromptNow(id: String) = promptTurns.sendQueuedPromptNow(id)
    fun sendPrompt(text: String, audioClip: RecordedAudioClip? = null) = promptTurns.sendPrompt(text, audioClip)
    fun compactCurrentSession() = promptTurns.interactive.compactCurrentSession()
    fun setConfigOption(configId: String, value: String) = promptTurns.interactive.setConfigOption(configId, value)
    fun cancelActiveTurn(onSettled: (() -> Unit)? = null, expectedHostId: String? = null) = promptTurns.interactive.cancelActiveTurn(onSettled, expectedHostId)
    fun respondToElicitation(requestIdJson: String, action: String, contentJson: String?, onSettled: (() -> Unit)? = null, onFailure: ((Throwable) -> Unit)? = null) =
        promptTurns.interactive.respondToElicitation(requestIdJson, action, contentJson, onSettled, onFailure)
    fun respondToPermission(requestId: ULong, option: PermissionOption?, answers: Map<String, String> = emptyMap(), onSettled: (() -> Unit)? = null, onFailure: ((Throwable) -> Unit)? = null, expectedHostId: String? = null, expectedAgentId: String? = null) =
        promptTurns.interactive.respondToPermission(requestId, option, answers, onSettled, onFailure, expectedHostId, expectedAgentId)
    fun respondToPermissionById(requestId: ULong, optionId: String?, onSettled: (() -> Unit)? = null, expectedHostId: String? = null, expectedAgentId: String? = null) =
        promptTurns.interactive.respondToPermissionById(requestId, optionId, onSettled, expectedHostId, expectedAgentId)

    internal fun isLanDiscoveringForTest(): Boolean = lanDiscovery.isDiscoveringForTest()
}
