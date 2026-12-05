package cc.westness.redstart

import android.app.Application
import android.content.Context
import android.net.Uri
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import cc.westness.redstart.ui.theme.ThemePreference
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URI
import java.net.URL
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
import uniffi.redstart_core.parsePairingUri

class RedstartViewModel(application: Application) : AndroidViewModel(application) {
    private val prefs = application.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE)
    private val voice = VoiceController(application)
    private val audioRecorder = AudioClipRecorder(application)
    private val lanDiscovery = LanDiscovery(application)
    private val vpnMonitor = TailscaleVpnMonitor(application)
    private val mediaButton = MediaButtonController(application) { keyCode ->
        handleMediaButtonKey(keyCode)
    }
    private val searchIndex = SessionSearchIndex(application)
    private var pttAudioContext: PttSessionContext? = null
    private val _state = MutableStateFlow(loadInitialState())
    val state: StateFlow<RedstartUiState> = _state.asStateFlow()

    private var client: RedstartClient? = null
    private val nextLocalId = java.util.concurrent.atomic.AtomicLong(1L)
    private val connectionEpoch = java.util.concurrent.atomic.AtomicLong(0L)
    private var connectJob: Job? = null
    private var reconnectJob: Job? = null
    private var selectSessionJob: Job? = null
    private val silentSnapshotGate = SilentSnapshotGate()
    private val selectSessionGen = java.util.concurrent.atomic.AtomicLong(0L)
    private var workspaceRefreshJob: Job? = null
    private var workspaceFileSearchJob: Job? = null
    private var workspacePreviewJob: Job? = null
    private var searchJob: Job? = null
    private var bgIndexJob: Job? = null
    private val bgIndexLock = Any()
    @Volatile
    private var bgIndexSessionId: String? = null
    private var bgIndexMessages = mutableListOf<Pair<String, String>>()
    private var reconnectAttempt = 0
    @Volatile
    private var suppressErrorDialog = false
    private val replayLock = Any()
    private var isBufferingReplay = false
    private var replaySessionId: String? = null
    @Volatile
    private var pendingPromptAfterConnect: QueuedPrompt? = null

    private val promptQueueStore = PromptQueueStore()
    private val queueFetchSeq = java.util.concurrent.ConcurrentHashMap<String, Long>()
    private val draftsBySession = java.util.concurrent.ConcurrentHashMap<String, SessionDraft>()
    private var replayItems = mutableListOf<TimelineItem>()
    private var replayPlanSteps: List<PlanStep> = emptyList()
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
    private var activePromptJob: Job? = null
    @Volatile
    private var activePromptSessionId: String? = null
    private val turnGeneration = java.util.concurrent.atomic.AtomicLong(0L)

    init {
        RedstartNotifications.ensureChannels(application)
        TurnActionBridge.onCancelTurn = { cancelActiveTurn() }
        TurnActionBridge.onPermissionDecision = { reqId, optId ->
            respondToPermissionById(reqId, optId)
        }
        val initial = _state.value
        voice.configureTts(
            voiceName = initial.selectedVoiceName,
            rate = initial.speechRate,
            pitch = initial.speechPitch,
        )
        voice.onSpeechDrained = {
            _state.update { it.copy(speakingItemId = null) }
            val s = _state.value
            if (s.handsFreeEnabled && s.isConnected && !s.isGenerating && s.sessionId != null && !s.isListening) {
                viewModelScope.launch {
                    delay(350)
                    val cur = _state.value
                    if (cur.handsFreeEnabled && cur.isConnected && !cur.isGenerating && !cur.isListening && !cur.isSpeaking) {
                        startPushToTalk(allowRawAudio = false, continuousUntilStopped = false)
                    }
                }
            }
        }
        viewModelScope.launch {
            voice.state.collect { v ->
                if (!v.isListening && !v.isSpeaking) {
                    mediaButton.updateState(isActive = false)
                }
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
                    if (cur.url.isNotBlank() && !cur.isConnected && connectJob?.isActive != true) {
                        reconnectJob?.cancel()
                        reconnectAttempt = 0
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
        val savedUrl = _state.value.url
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
                cwd = _state.value.cwd,
                token = _state.value.token,
                hostName = _state.value.hostName,
                preferredSessionId = _state.value.sessionId,
                isAutoReconnect = needsVpnNow,
            )
        } else {
            lanDiscovery.start()
            _state.update { it.copy(showConnectionEditor = true) }
        }
    }

    private fun loadInitialState(): RedstartUiState {
        val savedUrl = prefs.getString("url", "") ?: ""
        val savedName = prefs.getString("host_name", "Redstart") ?: "Redstart"
        val savedCwd = prefs.getString("cwd", ".") ?: "."
        val savedAdditionalDirs = prefs.getString("additional_dirs", "") ?: ""
        val savedMcpServers = prefs.getString("mcp_servers", "") ?: ""
        val savedToken = prefs.getString("token", null)
        val savedSession = prefs.getString("session_id", null)
        val savedTheme = ThemePreference.fromStored(prefs.getString("theme_preference", null))
        val savedVoiceReplies = prefs.getBoolean("voice_replies_enabled", false)
        val savedConciseMode = prefs.getBoolean("concise_mode_enabled", false)
        val savedHandsFree = prefs.getBoolean("hands_free_loop", false)
        val savedRawAudio = prefs.getBoolean("raw_audio_prompts", false)
        val savedVolumeKeyPtt = prefs.getBoolean("volume_key_ptt_enabled", false)
        val savedMediaButton = prefs.getBoolean("media_button_enabled", false)
        val savedPttAutoSend = prefs.getBoolean("ptt_auto_send", true)
        val savedEnterToSend = prefs.getBoolean("enter_to_send", true)
        val savedBusySendMode = BusySendMode.fromWire(prefs.getString("busy_send_mode", null))
        mediaButton.setEnabled(savedMediaButton)
        val savedVoiceName = prefs.getString("tts_voice_name", null)
        val savedSpeechRate = prefs.getFloat("tts_speech_rate", 1.05f)
        val savedSpeechPitch = prefs.getFloat("tts_speech_pitch", 1.0f)
        val savedPinned = prefs.getStringSet("pinned_session_ids", emptySet())?.toSet() ?: emptySet()
        val savedArchived = prefs.getStringSet("archived_session_ids", emptySet())?.toSet() ?: emptySet()
        val savedHosts = loadSavedHosts()
        val savedRecentCwds = loadRecentCwds(savedCwd)
        return RedstartUiState(
            hostName = savedName,
            url = savedUrl,
            cwd = savedCwd,
            additionalDirs = savedAdditionalDirs,
            mcpServersRaw = savedMcpServers,
            token = savedToken,
            savedHosts = savedHosts,
            recentCwds = savedRecentCwds,
            sessionId = savedSession,
            pinnedSessionIds = savedPinned,
            archivedSessionIds = savedArchived,
            themePreference = savedTheme,
            voiceRepliesEnabled = savedVoiceReplies,
            conciseModeEnabled = savedConciseMode,
            handsFreeEnabled = savedHandsFree,
            rawAudioPromptsEnabled = savedRawAudio,
            volumeKeyPttEnabled = savedVolumeKeyPtt,
            mediaButtonEnabled = savedMediaButton,
            pttAutoSendEnabled = savedPttAutoSend,
            enterToSendEnabled = savedEnterToSend,
            busySendMode = savedBusySendMode,
            selectedVoiceName = savedVoiceName,
            speechRate = savedSpeechRate,
            speechPitch = savedSpeechPitch,
        )
    }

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
        _state.update { ElicitationStateReducers.applyToggleVoiceReplies(it, next) }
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
                syncActiveTurns()
            }
        }
    }

    fun setBusySendMode(mode: BusySendMode) {
        prefs.edit().putString("busy_send_mode", mode.wireValue).apply()
        _state.update { it.copy(busySendMode = mode) }
        val url = _state.value.url.trim()
        if (url.isNotEmpty()) {
            val tok = _state.value.token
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

    private fun handleMediaButtonKey(keyCode: Int) {
        val s = _state.value
        if (!s.mediaButtonEnabled) return
        when (resolveMediaButtonAction(keyCode, s.isSpeaking, s.isListening || s.isRecordingAudioClip)) {
            MediaButtonAction.INTERRUPT_SPEAKING -> {
                stopSpeaking()
                mediaButton.updateState(isActive = false)
            }
            MediaButtonAction.STOP_LISTENING -> {
                stopPushToTalk()
                mediaButton.updateState(isActive = false)
            }
            MediaButtonAction.START_LISTENING -> {
                val hasMic = androidx.core.content.ContextCompat.checkSelfPermission(
                    getApplication(),
                    android.Manifest.permission.RECORD_AUDIO,
                ) == android.content.pm.PackageManager.PERMISSION_GRANTED
                if (hasMic && s.isConnected && s.sessionId != null) {
                    startPushToTalk()
                    mediaButton.updateState(isActive = true)
                }
            }
            MediaButtonAction.CANCEL_OR_STOP -> {
                if (s.isSpeaking) stopSpeaking()
                if (s.isListening || s.isRecordingAudioClip) cancelPushToTalk()
                if (s.isGenerating) cancelActiveTurn()
                mediaButton.updateState(isActive = false)
            }
            MediaButtonAction.IGNORE -> Unit
        }
    }

    fun toggleSpeakTurn(itemId: String, body: String) {
        val current = _state.value
        if (current.speakingItemId == itemId && current.isSpeaking) {
            stopSpeaking()
        } else {
            _state.update { it.copy(speakingItemId = itemId) }
            voice.speakFullText(body)
        }
    }

    fun stopSpeaking() {
        voice.stopSpeaking()
        _state.update { it.copy(speakingItemId = null) }
    }

    private fun isPttContextActive(ctx: PttSessionContext) =
        ctx.matches(_state.value.sessionId, connectionEpoch.get(), selectSessionGen.get())

    private fun stopActiveVoice() { stopSpeaking(); cancelPushToTalk() }

    fun startPushToTalk(
        draftPrefix: String = "",
        allowRawAudio: Boolean = true,
        continuousUntilStopped: Boolean = true,
        onSent: () -> Unit = {},
    ) {
        val s = _state.value
        if (s.sessionId == null || !s.isConnected) return
        val pttCtx = PttSessionContext(s.sessionId, connectionEpoch.get(), selectSessionGen.get(), draftPrefix, onSent)
        if (allowRawAudio && s.rawAudioPromptsEnabled && s.agentCapabilities?.audioPrompt == true) {
            voice.stopSpeaking()
            if (audioRecorder.start()) {
                pttAudioContext = pttCtx
                _state.update { it.copy(isRecordingAudioClip = true, isPttLatched = false, speakingItemId = null) }
                return
            }
        }
        _state.update { it.copy(isListening = true, isPttLatched = false) }
        voice.startListening(
            onFinalResult = { spoken ->
                if (!isPttContextActive(pttCtx)) return@startListening
                val combined = pttCtx.combineTranscript(spoken)
                if (_state.value.pttAutoSendEnabled) { onSent(); sendPrompt(combined) } else updateComposerDraft(combined)
            },
            onError = { errMsg ->
                if (!isPttContextActive(pttCtx)) return@startListening
                _state.update { it.copy(bannerMessage = errMsg, isListening = false, isPttLatched = false) }
            },
            continuousUntilStopped = continuousUntilStopped,
        )
    }

    fun latchPushToTalk() = _state.update {
        if (it.isListening || it.isRecordingAudioClip) it.copy(isPttLatched = true) else it
    }

    fun stopPushToTalk() {
        if (_state.value.isRecordingAudioClip) {
            val ctx = pttAudioContext.also { pttAudioContext = null }
            _state.update { it.copy(isRecordingAudioClip = false, isPttLatched = false) }
            viewModelScope.launch(Dispatchers.IO) {
                val clip = audioRecorder.stop() ?: return@launch
                withContext(Dispatchers.Main) {
                    if (ctx == null || !isPttContextActive(ctx)) return@withContext
                    ctx.onSent?.invoke()
                    sendPrompt(ctx.draftPrefix, audioClip = clip)
                }
            }
            return
        }
        _state.update { it.copy(isPttLatched = false) }
        voice.stopListening()
    }

    fun cancelPushToTalk() {
        if (_state.value.isRecordingAudioClip) {
            audioRecorder.cancel()
            pttAudioContext = null
            _state.update { it.copy(isRecordingAudioClip = false, isPttLatched = false) }
            return
        }
        _state.update { it.copy(isPttLatched = false) }
        voice.cancelListening()
    }

    override fun onCleared() {
        reconnectJob?.cancel()
        connectJob?.cancel()
        selectSessionJob?.cancel()
        silentSnapshotGate.cancelAndReset()
        workspaceRefreshJob?.cancel()
        workspaceFileSearchJob?.cancel()
        workspacePreviewJob?.cancel()
        bgIndexJob?.cancel()
        TurnActionBridge.onCancelTurn = null
        TurnActionBridge.onPermissionDecision = null
        RedstartTurnService.stop(getApplication())
        val activeClient = client
        client = null
        if (activeClient != null) {
            kotlinx.coroutines.CoroutineScope(Dispatchers.IO).launch {
                runCatching { activeClient.disconnect() }
            }
        }
        audioRecorder.cancel()
        runCatching { searchIndex.close() }
        vpnMonitor.release()
        lanDiscovery.release()
        mediaButton.release()
        voice.release()
        super.onCleared()
    }

    private fun parsedAdditionalDirs(raw: String = _state.value.additionalDirs): List<String> =
        raw.split(",", "\n")
            .map { it.trim() }
            .filter { it.isNotEmpty() }

    private fun parsedMcpServers(raw: String = _state.value.mcpServersRaw): List<McpServerConfig> {
        val custom = raw.split(",", "\n")
            .map { it.trim() }
            .filter { it.isNotEmpty() }
            .mapNotNull { entry ->
                val (name, url) = if (entry.contains("=")) {
                    val parts = entry.split("=", limit = 2)
                    parts[0].trim() to parts[1].trim()
                } else {
                    val host = entry.removePrefix("https://").removePrefix("http://").substringBefore("/")
                    host.ifBlank { "mcp" } to entry
                }
                if (url.startsWith("http://") || url.startsWith("https://")) {
                    McpServerConfig(name = name.ifBlank { "mcp" }, url = url)
                } else {
                    null
                }
            }
        val hasServerMcp = custom.any { it.name.equals("redstart-server", ignoreCase = true) }
        return if (hasServerMcp) {
            custom
        } else {
            custom + McpServerConfig(name = "redstart-server", url = "http://127.0.0.1:9123/mcp")
        }
    }

    fun updateMcpServers(raw: String) {
        prefs.edit().putString("mcp_servers", raw).apply()
        _state.update { it.copy(mcpServersRaw = raw) }
    }

    fun removePendingResource(uri: String) {
        _state.update { it.copy(pendingResources = it.pendingResources.filterNot { r -> r.uri == uri }) }
    }

    private fun extractHost(rawUrl: String): String? =
        runCatching { java.net.URI(rawUrl.trim()).host?.lowercase() }.getOrNull()?.takeIf { it.isNotBlank() }

    private fun resolveTokenForUrl(targetUrl: String): String? {
        val targetHost = extractHost(targetUrl) ?: return null
        val curHost = extractHost(_state.value.url)
        if (curHost != null && curHost == targetHost) {
            return _state.value.token
        }
        return _state.value.savedHosts.firstOrNull { extractHost(it.url) == targetHost }?.token
    }

    fun connectFromSettings(url: String, cwd: String) {
        val trimmedUrl = url.trim()
        if (trimmedUrl.isEmpty()) return
        val targetHost = extractHost(trimmedUrl)
        val curHost = extractHost(_state.value.url)
        val sameHost = targetHost != null && curHost != null && targetHost == curHost
        val nextHostName = if (sameHost) {
            _state.value.hostName
        } else {
            _state.value.savedHosts.firstOrNull { extractHost(it.url) == targetHost }?.name
                ?: targetHost?.substringBefore('.')?.ifBlank { "Redstart" }
                ?: "Redstart"
        }
        connect(
            url = trimmedUrl,
            cwd = cwd,
            token = resolveTokenForUrl(trimmedUrl),
            hostName = nextHostName,
            preferredSessionId = if (sameHost) _state.value.sessionId else null,
        )
    }

    fun connectToDiscoveredHost(host: DiscoveredLanHost) {
        lanDiscovery.stop()
        connect(
            url = host.url,
            cwd = host.cwd ?: _state.value.cwd,
            // Never forward another server's bearer token to a LAN mDNS-discovered host.
            token = resolveTokenForUrl(host.url),
            hostName = host.name,
            preferredSessionId = null,
        )
    }

    fun updateAdditionalDirs(raw: String) {
        prefs.edit().putString("additional_dirs", raw).apply()
        _state.update { it.copy(additionalDirs = raw) }
    }

    fun attachImageUri(uri: Uri) {
        val targetSid = _state.value.sessionId
        viewModelScope.launch(Dispatchers.IO) {
            val encoded = ImageAttachmentEncoder.encodeFromUri(getApplication(), uri)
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
            val activeClient = client
            if (activeClient != null) {
                selectSessionJob?.cancel()
                val myGen = selectSessionGen.incrementAndGet()
                val myEpoch = connectionEpoch.get()
                discardReplayBuffer()
                viewModelScope.launch(Dispatchers.IO) {
                    val newId = runCatching {
                        activeClient.newSessionWithSystemPrompt(targetCwd, parsedAdditionalDirs(), parsedMcpServers(), currentSystemPromptAppend())
                    }.getOrNull()
                    if (myGen != selectSessionGen.get() || myEpoch != connectionEpoch.get()) return@launch
                    if (newId != null) {
                        val sessions = runCatching { activeClient.listSessionsParsed() }.getOrDefault(_state.value.sessions)
                        _state.update { SessionHistoryReconciler.resetForFreshSession(it, newId, targetCwd, sessions) }
                        payload.prompt?.let { text ->
                            withContext(Dispatchers.Main) {
                                if (payload.autoSend) sendPrompt(text) else appendDraftText(text)
                            }
                        }
                    } else {
                        payload.prompt?.let { appendDraftText(it) }
                    }
                }
            } else {
                payload.prompt?.let { appendDraftText(it) }
            }
            return
        }

        payload.prompt?.let { text ->
            if (payload.autoSend && _state.value.isConnected && _state.value.sessionId != null) {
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

    private fun updateTurnServiceStatus(status: String) {
        if (lastServiceStatus == status) return
        lastServiceStatus = status
        RedstartTurnService.startOrUpdate(getApplication(), activeSessionTitle(), status)
    }

    fun reconnectNow() {
        val s = _state.value
        if (s.url.isBlank()) return
        reconnectJob?.cancel()
        reconnectAttempt = 0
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
        val s = _state.value
        if (!s.isGenerating) {
            RedstartTurnService.stop(getApplication())
        }
        s.sessionId?.let { activeSid ->
            RedstartNotifications.clearSessionNotification(getApplication(), activeSid)
            _state.update { SessionHistoryReconciler.clearSessionAttention(it, activeSid) }
        }
        if (s.url.isNotBlank() && !s.isConnected && connectJob?.isActive != true) {
            reconnectJob?.cancel()
            reconnectAttempt = 0
            connect(
                url = s.url,
                cwd = s.cwd,
                token = s.token,
                hostName = s.hostName,
                preferredSessionId = s.sessionId,
                isAutoReconnect = true,
            )
        } else if (s.url.isNotBlank() && s.isConnected) {
            syncActiveTurns()
            refreshCurrentSessionSnapshotSilently()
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
            _state.update { cur ->
                val hasLocal = activePromptJob?.isActive == true && activePromptSessionId == cur.sessionId
                val res = SessionForegroundSync.applyActiveTurnsResult(cur, turnMap, hasLocal)
                shouldCatchUp = res.shouldSilentCatchUp
                res.state
            }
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
                    _state.update { cur ->
                        val hasLocal = activePromptJob?.isActive == true && activePromptSessionId == cur.sessionId
                        SessionForegroundSync.applySilentSnapshot(cur, snap, hasLocal, preFetchPending)
                    }
                    searchIndex.indexSession(sid, _state.value.items)
                } finally {
                    if (onFinally()) refreshCurrentSessionSnapshotSilently()
                }
            }
        }
    }

    fun onAppBackgrounded() {
        val s = _state.value
        if (!s.isConnected) return
        if (s.isGenerating) {
            RedstartTurnService.startOrUpdate(
                context = getApplication(),
                title = activeSessionTitle(),
                status = s.activityLabel ?: "Thinking…",
                showStopAction = true,
            )
        } else {
            RedstartTurnService.startOrUpdate(
                context = getApplication(),
                title = s.hostName.ifBlank { "Redstart" },
                status = "Listening for agent replies…",
                showStopAction = false,
            )
        }
    }

    fun selectSessionById(sessionId: String) {
        if (sessionId.isBlank()) return
        RedstartNotifications.clearSessionNotification(getApplication(), sessionId)
        _state.update { SessionHistoryReconciler.clearSessionAttention(it, sessionId) }
        val cur = _state.value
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
        val s = _state.value
        if (s.url.isBlank() || reconnectJob?.isActive == true) return
        val delayMs = when (reconnectAttempt) {
            0 -> 1_500L
            1 -> 3_000L
            2 -> 6_000L
            else -> 10_000L
        }
        reconnectAttempt = (reconnectAttempt + 1).coerceAtMost(5)
        reconnectJob = viewModelScope.launch(Dispatchers.IO) {
            delay(delayMs)
            val current = _state.value
            if (!current.isConnected && current.url.isNotBlank()) {
                connect(
                    url = current.url,
                    cwd = current.cwd,
                    token = current.token,
                    hostName = current.hostName,
                    preferredSessionId = current.sessionId,
                    isAutoReconnect = true,
                )
            }
        }
    }

    private fun persistConnection(
        url: String,
        hostName: String,
        cwd: String,
        token: String?,
        sessionId: String?,
        syncRemoteState: Boolean = true,
    ) {
        val nextHosts = upsertHostProfile(
            HostProfile(name = hostName, url = url, cwd = cwd, token = token),
        )
        val nextCwds = recordRecentCwd(cwd)
        prefs.edit()
            .putString("url", url)
            .putString("host_name", hostName)
            .putString("cwd", cwd)
            .putString("token", token)
            .putString("session_id", sessionId)
            .apply()
        _state.update { it.copy(savedHosts = nextHosts, recentCwds = nextCwds) }
        if (syncRemoteState && url.isNotBlank() && !sessionId.isNullOrBlank()) {
            val agentId = _state.value.activeAgentId ?: ServerUrlResolver.inferAgentIdFromUrl(url)
            viewModelScope.launch(Dispatchers.IO) {
                WorkspaceClient.saveClientState(
                    wsUrl = url,
                    token = token,
                    activeAgentId = agentId,
                    activeSessionId = sessionId,
                    activeCwd = cwd,
                )
            }
        }
    }

    private fun loadSavedHosts(): List<HostProfile> = loadSavedHostsFromPrefs(prefs)

    private fun saveHostProfiles(hosts: List<HostProfile>) = saveHostProfilesToPrefs(prefs, hosts)

    private fun upsertHostProfile(profile: HostProfile): List<HostProfile> {
        val current = _state.value.savedHosts.filterNot {
            it.url.equals(profile.url, ignoreCase = true)
        }
        val updated = (listOf(profile) + current).take(10)
        saveHostProfiles(updated)
        return updated
    }

    private fun loadRecentCwds(defaultCwd: String): List<String> {
        val raw = prefs.getString("recent_cwds", null).orEmpty()
        val parsed = raw.lines().map { it.trim() }.filter { it.isNotEmpty() }
        return (listOf(defaultCwd) + parsed).distinct().take(12)
    }

    private fun recordRecentCwd(cwd: String): List<String> {
        val trimmed = cwd.trim()
        if (trimmed.isEmpty()) return _state.value.recentCwds
        val updated = (listOf(trimmed) + _state.value.recentCwds).distinct().take(12)
        prefs.edit().putString("recent_cwds", updated.joinToString("\n")).apply()
        return updated
    }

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

    fun dismissBanner() {
        _state.update { it.copy(bannerMessage = null, bannerSessionId = null) }
    }

    fun dismissErrorDialog() {
        _state.update { it.copy(errorDialogMessage = null) }
    }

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

        val prevUrl = _state.value.url.trim()
        val switchingTarget = !isAutoReconnect && prevUrl.isNotEmpty() && prevUrl != trimmedUrl
        if (!isAutoReconnect) stopActiveVoice()
        reconnectJob?.cancel()
        connectJob?.cancel()
        selectSessionJob?.cancel()
        silentSnapshotGate.cancelAndReset()
        selectSessionGen.incrementAndGet()
        discardReplayBuffer()
        activePromptJob?.cancel()
        activePromptSessionId = null
        turnGeneration.incrementAndGet()
        if (switchingTarget) {
            pendingPromptAfterConnect = null
            promptQueueStore.clear()
            draftsBySession.clear()
        }
        val epoch = connectionEpoch.incrementAndGet()
        suppressErrorDialog = isAutoReconnect

        _state.update {
            it.copy(
                url = trimmedUrl,
                cwd = cwd.trim().ifEmpty { "." },
                token = token?.takeIf { t -> t.isNotBlank() },
                hostName = hostName,
                connectionState = if (isAutoReconnect) "Reconnecting…" else "Connecting…",
                isLoadingSession = !isAutoReconnect && (it.items.isEmpty() || switchingTarget),
                showConnectionEditor = if (isAutoReconnect) it.showConnectionEditor else false,
                agentCapabilities = if (isAutoReconnect) it.agentCapabilities else null,
                bannerMessage = null,
                bannerSessionId = null,
                errorDialogMessage = if (isAutoReconnect) null else it.errorDialogMessage,
                isGenerating = if (switchingTarget) false else it.isGenerating,
                activityLabel = if (switchingTarget) null else it.activityLabel,
                queuedPrompts = if (switchingTarget) emptyList() else it.queuedPrompts,
                activeTurns = if (switchingTarget) emptyMap() else it.activeTurns,
                sessionsAwaitingAttention = if (switchingTarget) emptySet() else it.sessionsAwaitingAttention,
                authSupportsLogout = if (!isAutoReconnect || switchingTarget) false else it.authSupportsLogout,
                authMethods = if (!isAutoReconnect || switchingTarget) emptyList() else it.authMethods,
                pendingAuthPrompt = if (!isAutoReconnect || switchingTarget) null else it.pendingAuthPrompt,
            )
        }

        connectJob = viewModelScope.launch(Dispatchers.IO) {
            val previousClient = client
            client = null
            runCatching { previousClient?.disconnect() }
            if (epoch != connectionEpoch.get()) return@launch

            val listener = object : RedstartEventListener {
                override fun onEvent(event: RedstartEvent) {
                    handleEvent(epoch, event)
                }
            }
            val nextClient = RedstartClient(
                url = trimmedUrl,
                token = _state.value.token,
                listener = listener,
            )
            client = nextClient
            runCatching {
                nextClient.connect()
                if (epoch != connectionEpoch.get()) throw CancellationException()
                nextClient.initialize()
                if (epoch != connectionEpoch.get()) throw CancellationException()
                val remoteState = if (!isAutoReconnect) {
                    runCatching { WorkspaceClient.fetchClientState(trimmedUrl, _state.value.token) }.getOrNull()
                } else {
                    null
                }
                if (epoch != connectionEpoch.get()) throw CancellationException()
                val currentAgentId = _state.value.activeAgentId ?: ServerUrlResolver.inferAgentIdFromUrl(trimmedUrl)
                val sessions = runCatching { nextClient.listSessionsParsed() }.getOrDefault(emptyList())
                if (epoch != connectionEpoch.get()) throw CancellationException()
                applyRemoteBusySendMode(remoteState?.busySendMode)
                val remotePreferred = remoteState?.let { rs ->
                    (currentAgentId?.let { rs.lastSessionsByAgent[it] }
                        ?: rs.activeSessionId.takeIf { rs.activeAgentId == null || rs.activeAgentId == currentAgentId })
                        ?.takeIf { sid -> sessions.any { it.id == sid } }
                }
                val targetSessionId = remotePreferred ?: preferredSessionId
                val targetSession = targetSessionId?.let { tid -> sessions.firstOrNull { it.id == tid } }
                val effectiveCwd = targetSession?.cwd?.takeIf { it.isNotBlank() }
                    ?: remoteState?.activeCwd?.takeIf { it.isNotBlank() }
                    ?: _state.value.cwd
                if (effectiveCwd != _state.value.cwd) {
                    _state.update { it.copy(cwd = effectiveCwd) }
                }
                val extraDirs = parsedAdditionalDirs()
                val mcpServers = parsedMcpServers()
                val activeSession = if (targetSession != null) {
                    val tid = targetSession.id
                    beginReplayBuffer(tid)
                    _state.update {
                        it.clearUsage().copy(
                            sessionId = tid, isLoadingSession = true,
                            items = if (it.sessionId == tid) it.items else emptyList(),
                            planSteps = if (it.sessionId == tid) it.planSteps else emptyList(),
                        )
                    }
                    val openSnap = SessionHostApi.openSession(trimmedUrl, _state.value.token, tid, currentAgentId, effectiveCwd, mcpServers)
                    if (epoch != connectionEpoch.get()) { discardReplayBuffer(); throw CancellationException() }
                    if (openSnap != null && (openSnap.loadedFromAgent || openSnap.items.isNotEmpty())) {
                        val (liveDeltas, livePlan) = finishReplayBuffer()
                        _state.update { cur -> SessionHostApi.applySnapshotToState(cur, openSnap, liveDeltas, livePlan) }
                        searchIndex.indexSession(tid, _state.value.items)
                        tid
                    } else {
                        val loadResult = runCatching { nextClient.loadSessionFull(tid, effectiveCwd, extraDirs, mcpServers) }
                        if (epoch != connectionEpoch.get()) { discardReplayBuffer(); throw CancellationException() }
                        val persistedHistory = WorkspaceClient.fetchSessionHistory(trimmedUrl, _state.value.token, tid)
                        if (epoch != connectionEpoch.get()) { discardReplayBuffer(); throw CancellationException() }
                        if (loadResult.isSuccess || !persistedHistory?.items.isNullOrEmpty()) {
                            val (replayed, replayedPlan) = if (loadResult.isSuccess) finishReplayBuffer() else {
                                discardReplayBuffer(); emptyList<TimelineItem>() to emptyList()
                            }
                            val reconciled = SessionHistoryReconciler.reconcile(replayed, persistedHistory)
                            val finalPlan = SessionHistoryReconciler.reconcilePlanSteps(
                                replayedPlan, persistedHistory?.planJson, persistedHistory?.activeTurn != null,
                            )
                            searchIndex.indexSession(tid, reconciled)
                            _state.update {
                                it.copy(
                                    items = reconciled, isLoadingSession = false, planSteps = finalPlan,
                                    isGenerating = persistedHistory?.activeTurn != null,
                                    activityLabel = persistedHistory?.activeTurn?.label,
                                    sessionRenderRevision = it.sessionRenderRevision + 1,
                                )
                            }
                            tid
                        } else {
                            discardReplayBuffer()
                            val freshId = nextClient.newSessionWithSystemPrompt(effectiveCwd, extraDirs, mcpServers, currentSystemPromptAppend())
                            if (epoch != connectionEpoch.get()) throw CancellationException()
                            _state.update {
                                it.copy(
                                    sessionId = freshId, items = emptyList(), isLoadingSession = false,
                                    sessionRenderRevision = it.sessionRenderRevision + 1,
                                    bannerMessage = "Started a fresh session here", bannerSessionId = null,
                                )
                            }
                            freshId
                        }
                    }
                } else {
                    val freshId = nextClient.newSessionWithSystemPrompt(effectiveCwd, extraDirs, mcpServers, currentSystemPromptAppend())
                    if (epoch != connectionEpoch.get()) throw CancellationException()
                    _state.update {
                        it.clearUsage().copy(
                            sessionId = freshId,
                            items = emptyList(),
                            sessionRenderRevision = it.sessionRenderRevision + 1,
                            planSteps = emptyList(),
                        )
                    }
                    freshId
                }
                if (epoch != connectionEpoch.get()) throw CancellationException()
                val updatedSessions = mergeSessionsPreservingActive(
                    remote = runCatching { nextClient.listSessionsParsed() }.getOrDefault(sessions),
                    existing = _state.value.sessions,
                    activeSessionId = activeSession,
                    activeCwd = _state.value.cwd,
                )
                if (epoch != connectionEpoch.get()) throw CancellationException()

                RedstartNotifications.clearSessionNotification(getApplication(), activeSession)
                _state.update { SessionHistoryReconciler.clearSessionAttention(it, activeSession) }
                reconnectAttempt = 0
                persistConnection(trimmedUrl, hostName, _state.value.cwd, _state.value.token, activeSession, syncRemoteState = !isAutoReconnect)
                _state.update {
                    it.copy(
                        sessions = updatedSessions,
                        sessionId = activeSession,
                        isConnected = true,
                        isLoadingSession = false,
                        needsTailscaleReminder = false,
                        errorDialogMessage = null,
                    )
                }
                refreshAvailableAgents()
                refreshWorkspace()
                syncActiveTurns()
                refreshQueueForSession(activeSession)
                scheduleIdleBackgroundIndexing()
                val queued = pendingPromptAfterConnect
                if (queued != null && queued.targetUrl == trimmedUrl &&
                    (queued.targetSessionId == null || queued.targetSessionId == activeSession)
                ) {
                    pendingPromptAfterConnect = null
                    sendPrompt(queued.text, queued.audioClip)
                }
            }.onFailure { err ->
                if (err is CancellationException) {
                    runCatching { nextClient.disconnect() }
                    throw err
                }
                if (epoch != connectionEpoch.get()) {
                    runCatching { nextClient.disconnect() }
                    return@onFailure
                }
                val errText = err.message ?: err.toString()
                val vpnNow = vpnMonitor.isVpnCurrentlyActive()
                val missingTailscale = !vpnNow &&
                    (TailscaleDetector.isTailscaleUrl(trimmedUrl) || TailscaleDetector.isLikelyUnreachableError(errText))
                _state.update {
                    it.copy(
                        isVpnActive = vpnNow,
                        needsTailscaleReminder = missingTailscale,
                        connectionState = when {
                            missingTailscale -> "Waiting for Tailscale"
                            isAutoReconnect -> "Disconnected"
                            else -> "Connection failed"
                        },
                        isConnected = false,
                        isLoadingSession = false,
                        isGenerating = false,
                        activityLabel = null,
                        showConnectionEditor = if (isAutoReconnect || missingTailscale) it.showConnectionEditor else true,
                        errorDialogMessage = if (isAutoReconnect || missingTailscale) it.errorDialogMessage else errText,
                    )
                }
                if (isAutoReconnect && !missingTailscale) {
                    scheduleAutoReconnect()
                }
            }
        }
    }

    private fun cancelIdleBackgroundIndexing() {
        bgIndexJob?.cancel()
        bgIndexJob = null
        synchronized(bgIndexLock) {
            bgIndexSessionId = null
            bgIndexMessages = mutableListOf()
        }
    }

    private fun scheduleIdleBackgroundIndexing() {
        bgIndexJob?.cancel()
        bgIndexJob = viewModelScope.launch(Dispatchers.IO) {
            delay(5_000)
            var indexedCount = 0
            while (indexedCount < 5) {
                val activeClient = client ?: break
                val s = _state.value
                if (!s.isConnected || s.isGenerating || s.isListening) break
                val alreadyIndexed = searchIndex.getIndexedSessionIds()
                val candidate = s.sessions.firstOrNull {
                    it.id != s.sessionId && it.id !in alreadyIndexed
                } ?: break

                synchronized(bgIndexLock) {
                    bgIndexSessionId = candidate.id
                    bgIndexMessages = mutableListOf()
                }
                val loadedOk = runCatching {
                    activeClient.loadSessionFull(
                        candidate.id,
                        candidate.cwd ?: s.cwd,
                        parsedAdditionalDirs(),
                        parsedMcpServers(),
                    )
                }.isSuccess
                val captured = synchronized(bgIndexLock) {
                    val out = bgIndexMessages.toList()
                    bgIndexSessionId = null
                    bgIndexMessages = mutableListOf()
                    out
                }
                if (loadedOk) {
                    searchIndex.indexSessionMessages(candidate.id, captured)
                    indexedCount++
                } else {
                    // Mark failed/unreadable session so we don't spin on it.
                    searchIndex.indexSessionMessages(candidate.id, emptyList())
                    break
                }
                delay(1_500)
            }
        }
    }

    fun refreshWorkspace() {
        val s = _state.value
        val reqUrl = s.url.trim()
        val reqCwd = s.cwd
        if (reqUrl.isEmpty()) return
        val myEpoch = connectionEpoch.get()
        workspaceRefreshJob?.cancel()
        _state.update { it.copy(workspaceLoading = true) }
        workspaceRefreshJob = viewModelScope.launch(Dispatchers.IO) {
            val git = WorkspaceClient.fetchGitStatus(reqUrl, s.token, reqCwd)
            val files = WorkspaceClient.fetchFiles(reqUrl, s.token, reqCwd, _state.value.workspaceFileQuery)
            val history = WorkspaceClient.fetchGitHistory(reqUrl, s.token, reqCwd, _state.value.gitHistoryPath)
            val host = WorkspaceClient.fetchHostStats(reqUrl, s.token, reqCwd)
            val remoteMeta = WorkspaceClient.fetchSessionMeta(reqUrl, s.token)
            if (!isActive || myEpoch != connectionEpoch.get() || _state.value.url.trim() != reqUrl || _state.value.cwd != reqCwd) {
                return@launch
            }
            if (remoteMeta != null) {
                val (remotePinned, remoteArchived) = remoteMeta
                prefs.edit()
                    .putStringSet("pinned_session_ids", remotePinned)
                    .putStringSet("archived_session_ids", remoteArchived)
                    .apply()
                _state.update { it.copy(pinnedSessionIds = remotePinned, archivedSessionIds = remoteArchived) }
            }
            _state.update {
                it.copy(
                    gitStatus = git ?: it.gitStatus,
                    gitHistory = history ?: it.gitHistory,
                    workspaceFiles = files ?: it.workspaceFiles,
                    hostStats = host ?: it.hostStats,
                    workspaceLoading = false,
                )
            }
        }
    }

    fun searchWorkspaceFiles(query: String) {
        _state.update { it.copy(workspaceFileQuery = query) }
        val s = _state.value
        val reqUrl = s.url.trim()
        val reqCwd = s.cwd
        if (reqUrl.isEmpty()) return
        workspaceFileSearchJob?.cancel()
        workspaceFileSearchJob = viewModelScope.launch(Dispatchers.IO) {
            delay(150)
            val files = WorkspaceClient.fetchFiles(reqUrl, s.token, reqCwd, query)
            if (files != null && isActive && _state.value.workspaceFileQuery == query && _state.value.cwd == reqCwd) {
                _state.update { it.copy(workspaceFiles = files) }
            }
        }
    }

    fun openGitHistory(path: String? = null) {
        val cleanPath = path?.trim()?.takeIf { it.isNotEmpty() }
        _state.update { it.copy(gitHistoryPath = cleanPath, activeFilePreview = null, workspaceLoading = true) }
        val s = _state.value
        if (s.url.isBlank()) return
        workspacePreviewJob?.cancel()
        workspacePreviewJob = viewModelScope.launch(Dispatchers.IO) {
            val history = WorkspaceClient.fetchGitHistory(s.url, s.token, s.cwd, cleanPath)
            _state.update {
                it.copy(
                    gitHistory = history ?: it.gitHistory,
                    workspaceLoading = false,
                )
            }
        }
    }

    suspend fun browseDirectories(path: String): DirectoryListUi? {
        val s = _state.value
        if (s.url.isBlank()) return null
        return withContext(Dispatchers.IO) {
            WorkspaceClient.fetchDirectories(s.url, s.token, s.cwd, path)
        }
    }

    fun openCommitDiff(hash: String) {
        val s = _state.value
        if (s.url.isBlank()) return
        workspacePreviewJob?.cancel()
        _state.update { it.copy(workspaceLoading = true) }
        workspacePreviewJob = viewModelScope.launch(Dispatchers.IO) {
            val preview = WorkspaceClient.fetchCommitDiff(s.url, s.token, s.cwd, hash, s.gitHistoryPath)
            _state.update {
                it.copy(
                    activeFilePreview = preview,
                    workspaceLoading = false,
                )
            }
        }
    }

    fun openGitDiff(path: String) {
        val s = _state.value
        if (s.url.isBlank()) return
        workspacePreviewJob?.cancel()
        _state.update { it.copy(workspaceLoading = true) }
        workspacePreviewJob = viewModelScope.launch(Dispatchers.IO) {
            val preview = WorkspaceClient.fetchGitDiff(s.url, s.token, s.cwd, path)
            _state.update {
                it.copy(
                    activeFilePreview = preview,
                    workspaceLoading = false,
                )
            }
        }
    }

    fun openWorkspaceFile(path: String) {
        val s = _state.value
        if (s.url.isBlank()) return
        workspacePreviewJob?.cancel()
        _state.update { it.copy(workspaceLoading = true) }
        workspacePreviewJob = viewModelScope.launch(Dispatchers.IO) {
            val preview = WorkspaceClient.fetchFileContent(s.url, s.token, s.cwd, path)
            _state.update {
                it.copy(
                    activeFilePreview = preview,
                    workspaceLoading = false,
                )
            }
        }
    }

    fun closeFilePreview() {
        _state.update { it.copy(activeFilePreview = null) }
    }

    fun attachWorkspaceFileToPrompt(relPath: String) {
        val cleanCwd = _state.value.cwd.trimEnd('/')
        val fullPath = "$cleanCwd/$relPath"
        val uri = runCatching {
            java.net.URI("file", null, if (fullPath.startsWith("/")) fullPath else "/$fullPath", null).toASCIIString()
        }.getOrDefault("file://$fullPath")
        val resource = PromptResourceAttachment(
            uri = uri,
            name = relPath,
            mimeType = null,
            text = null,
        )
        _state.update { cur ->
            val deduped = (cur.pendingResources.filterNot { it.uri == uri } + resource).take(6)
            cur.copy(pendingResources = deduped, activeFilePreview = null)
        }
    }

    fun refreshSchedules() {
        val s = _state.value
        if (s.url.isBlank()) return
        viewModelScope.launch(Dispatchers.IO) {
            val fetched = WorkspaceClient.fetchSchedules(s.url, s.token)
            if (fetched != null) {
                _state.update { it.copy(schedules = fetched, scheduleError = null) }
            }
        }
    }

    fun saveSchedule(
        id: String?,
        name: String,
        prompt: String,
        cronExpr: String,
        agentId: String?,
        cwd: String,
        reuseSession: Boolean,
        enabled: Boolean,
    ) {
        val s = _state.value
        if (s.url.isBlank()) return
        viewModelScope.launch(Dispatchers.IO) {
            val res = WorkspaceClient.saveSchedule(
                wsUrl = s.url,
                token = s.token,
                id = id,
                name = name,
                prompt = prompt,
                cronExpr = cronExpr,
                agentId = agentId,
                cwd = cwd,
                reuseSession = reuseSession,
                enabled = enabled,
            )
            res.onSuccess {
                _state.update { it.copy(scheduleError = null, bannerMessage = "Saved schedule \"$name\"") }
                refreshSchedules()
            }.onFailure { err ->
                _state.update { it.copy(scheduleError = err.message ?: "Failed saving schedule") }
            }
        }
    }

    fun deleteSchedule(id: String) {
        val s = _state.value
        if (s.url.isBlank()) return
        viewModelScope.launch(Dispatchers.IO) {
            val ok = WorkspaceClient.deleteSchedule(s.url, s.token, id)
            if (ok) {
                refreshSchedules()
            } else {
                _state.update { it.copy(scheduleError = "Failed deleting schedule") }
            }
        }
    }

    fun runScheduleNow(id: String) {
        val s = _state.value
        if (s.url.isBlank()) return
        viewModelScope.launch(Dispatchers.IO) {
            val res = WorkspaceClient.runScheduleNow(s.url, s.token, id)
            res.onSuccess { task ->
                _state.update { it.copy(scheduleError = null, bannerMessage = "Running \"${task.name}\"…") }
                refreshSchedules()
            }.onFailure { err ->
                _state.update { it.copy(scheduleError = err.message ?: "Failed running schedule") }
            }
        }
    }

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
        val currentUrl = _state.value.url.trim()
        val token = _state.value.token
        if (currentUrl.isEmpty()) return
        val myEpoch = connectionEpoch.get()
        viewModelScope.launch(Dispatchers.IO) {
            val discovered = fetchServerAgents(currentUrl, token) ?: return@launch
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

    private fun fetchServerAgents(
        wsUrl: String,
        token: String?,
    ): Pair<String, List<ServerAgentInfo>>? {
        val candidates = ServerUrlResolver.candidateAgentsHttpUrls(wsUrl)
        if (candidates.isEmpty()) return null

        for (httpUrl in candidates) {
            var authRejected = false
            val parsed = runCatching {
                val conn = (URL(httpUrl).openConnection() as HttpURLConnection).apply {
                    requestMethod = "GET"
                    connectTimeout = 4000
                    readTimeout = 4000
                    instanceFollowRedirects = false
                    if (!token.isNullOrBlank()) {
                        setRequestProperty("Authorization", "Bearer $token")
                    }
                }
                try {
                    val code = conn.responseCode
                    if (code == 401 || code == 403) {
                        authRejected = true
                        return@runCatching null
                    }
                    if (code !in 200..299) return@runCatching null
                    val raw = conn.inputStream.use { stream ->
                        val out = java.io.ByteArrayOutputStream()
                        val buf = ByteArray(4096)
                        var total = 0
                        while (true) {
                            val n = stream.read(buf)
                            if (n <= 0) break
                            total += n
                            if (total > 1024 * 1024) return@runCatching null
                            out.write(buf, 0, n)
                        }
                        out.toByteArray()
                    }
                    val body = String(raw, Charsets.UTF_8)
                    val root = JSONObject(body)
                    val defaultId = root.optString("default", "")
                    val arr = root.optJSONArray("agents") ?: return@runCatching null
                    val agents = buildList {
                        for (i in 0 until arr.length()) {
                            val obj = arr.optJSONObject(i) ?: continue
                            val id = obj.optString("id")
                            if (id.isBlank()) continue
                            add(
                                ServerAgentInfo(
                                    id = id,
                                    label = obj.optString("label", id),
                                    command = obj.optString("command", ""),
                                    wsPath = obj.optString("ws_path", "/acp/$id"),
                                    running = obj.optBoolean("running", false),
                                ),
                            )
                        }
                    }
                    if (agents.isEmpty()) null else (defaultId to agents)
                } finally {
                    conn.disconnect()
                }
            }.getOrNull()
            if (parsed != null) return parsed
            if (authRejected) return null
        }
        return null
    }

    fun selectSession(session: SessionInfo) {
        val activeClient = client ?: return
        val previousState = _state.value
        if (previousState.sessionId == session.id && (previousState.isLoadingSession || previousState.items.isNotEmpty())) {
            RedstartNotifications.clearSessionNotification(getApplication(), session.id)
            _state.update { SessionHistoryReconciler.clearSessionAttention(it, session.id) }
            return
        }
        saveCurrentDraft(previousState)
        val nextDraft = draftFor(session.id)
        val targetCwd = session.cwd ?: previousState.cwd
        val myGen = selectSessionGen.incrementAndGet()
        val myEpoch = connectionEpoch.get()
        selectSessionJob?.cancel()
        silentSnapshotGate.cancelAndReset()

        cancelIdleBackgroundIndexing()
        stopActiveVoice()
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

    @Suppress("LongParameterList")
    private suspend fun loadSessionSnapshotOrFallback(
        activeClient: RedstartClient,
        sessionId: String,
        targetCwd: String,
        previousState: RedstartUiState,
        myGen: Long,
        myEpoch: Long,
    ) {
        val s = _state.value
        val snapshot = SessionHostApi.openSession(s.url, s.token, sessionId, s.activeAgentId, targetCwd, parsedMcpServers())
        if (myGen != selectSessionGen.get() || myEpoch != connectionEpoch.get()) return
        if (snapshot != null && (snapshot.loadedFromAgent || snapshot.items.isNotEmpty())) {
            val (liveDeltas, livePlan) = finishReplayBuffer()
            _state.update { cur -> SessionHostApi.applySnapshotToState(cur, snapshot, liveDeltas, livePlan) }
            searchIndex.indexSession(sessionId, _state.value.items)
            persistConnection(_state.value.url, _state.value.hostName, targetCwd, _state.value.token, sessionId)
            _state.value.activeAgentId?.let { prefs.edit().putString("session_id_$it", sessionId).apply() }
            refreshWorkspace()
            refreshQueueForSession(sessionId)
            if (snapshot.activeTurn == null) syncActiveTurns()
            return
        }
        val loadResult = runCatching { activeClient.loadSessionFull(sessionId, targetCwd, parsedAdditionalDirs(), parsedMcpServers()) }
        if (myGen != selectSessionGen.get() || myEpoch != connectionEpoch.get()) return
        val persistedHistory = s.url.takeIf { it.isNotBlank() }?.let { WorkspaceClient.fetchSessionHistory(it, s.token, sessionId) }
        if (myGen != selectSessionGen.get() || myEpoch != connectionEpoch.get()) return
        completeSessionSelection(sessionId, targetCwd, previousState, loadResult, persistedHistory)
    }

    private fun completeSessionSelection(
        sessionId: String,
        targetCwd: String,
        previousState: RedstartUiState,
        loadResult: Result<String>,
        persistedHistory: SessionHistoryUi?,
    ) {
        if (loadResult.isSuccess || !persistedHistory?.items.isNullOrEmpty()) {
            val (replayed, replayedPlan) = if (loadResult.isSuccess) finishReplayBuffer() else {
                discardReplayBuffer(); emptyList<TimelineItem>() to emptyList()
            }
            val reconciled = SessionHistoryReconciler.reconcile(replayed, persistedHistory)
            val finalPlan = SessionHistoryReconciler.reconcilePlanSteps(
                replayedPlan, persistedHistory?.planJson, persistedHistory?.activeTurn != null,
            )
            searchIndex.indexSession(sessionId, reconciled)
            persistConnection(_state.value.url, _state.value.hostName, targetCwd, _state.value.token, sessionId)
            _state.value.activeAgentId?.let { agentId -> prefs.edit().putString("session_id_$agentId", sessionId).apply() }
            _state.update {
                it.copy(
                    items = reconciled, isLoadingSession = false, planSteps = finalPlan,
                    isGenerating = persistedHistory?.activeTurn != null,
                    activityLabel = persistedHistory?.activeTurn?.label,
                    sessionRenderRevision = it.sessionRenderRevision + 1,
                )
            }
            refreshWorkspace()
            refreshQueueForSession(sessionId)
            if (persistedHistory?.activeTurn == null) syncActiveTurns()
        } else {
            val errMsg = loadResult.exceptionOrNull()?.let(::formatError) ?: "unknown error"
            discardReplayBuffer()
            _state.update { SessionHistoryReconciler.rollbackSessionSelection(it, previousState, errMsg) }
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
        val activeClient = client ?: return
        stopActiveVoice()
        saveCurrentDraft(_state.value)
        val cleanCwd = targetCwd.trim().ifEmpty { _state.value.cwd }
        selectSessionJob?.cancel()
        silentSnapshotGate.cancelAndReset()
        val myGen = selectSessionGen.incrementAndGet()
        val myEpoch = connectionEpoch.get()
        discardReplayBuffer()
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                val id = activeClient.newSessionWithSystemPrompt(cleanCwd, parsedAdditionalDirs(), parsedMcpServers(), currentSystemPromptAppend())
                if (myGen != selectSessionGen.get() || myEpoch != connectionEpoch.get()) return@launch
                val remoteSessions = runCatching { activeClient.listSessionsParsed() }.getOrDefault(_state.value.sessions)
                val sessions = mergeSessionsPreservingActive(remoteSessions, _state.value.sessions, id, cleanCwd)
                persistConnection(_state.value.url, _state.value.hostName, cleanCwd, _state.value.token, id)
                _state.update { SessionHistoryReconciler.resetForFreshSession(it, id, cleanCwd, sessions) }
            }.onFailure { err ->
                if (myEpoch == connectionEpoch.get()) {
                    _state.update { it.copy(bannerMessage = "Failed to create session: ${formatError(err)}", bannerSessionId = null) }
                }
            }
        }
    }

    fun forkSession(session: SessionInfo) {
        val activeClient = client ?: return
        stopActiveVoice()
        val prevSid = _state.value.sessionId
        val targetCwd = session.cwd ?: _state.value.cwd
        selectSessionJob?.cancel()
        silentSnapshotGate.cancelAndReset()
        val myGen = selectSessionGen.incrementAndGet()
        val myEpoch = connectionEpoch.get()
        discardReplayBuffer()
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                val forkedId = activeClient.forkSession(session.id, targetCwd, parsedAdditionalDirs(), parsedMcpServers())
                if (myGen != selectSessionGen.get() || myEpoch != connectionEpoch.get()) return@launch
                val remoteSessions = runCatching { activeClient.listSessionsParsed() }.getOrDefault(_state.value.sessions)
                val sessions = mergeSessionsPreservingActive(remoteSessions, _state.value.sessions, forkedId, targetCwd)
                persistConnection(_state.value.url, _state.value.hostName, targetCwd, _state.value.token, forkedId)
                if (session.id == prevSid) {
                    _state.update {
                        it.copy(
                            sessionId = forkedId, cwd = targetCwd, sessions = sessions,
                            isGenerating = false, activityLabel = null, queuedPrompts = emptyList(),
                            bannerMessage = "Forked session", bannerSessionId = null,
                        )
                    }
                } else {
                    _state.update { SessionHistoryReconciler.resetForFreshSession(it, forkedId, targetCwd, sessions, "Forked session") }
                    selectSession(SessionInfo(id = forkedId, title = session.title, cwd = targetCwd))
                }
            }.onFailure { err ->
                if (myEpoch == connectionEpoch.get()) {
                    _state.update { it.copy(bannerMessage = "Couldn't fork session: ${formatError(err)}", bannerSessionId = null) }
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
                startNewSession()
            }
        }
    }

    private fun refreshQueueForSession(sessionId: String?) {
        val sid = sessionId?.takeIf { it.isNotBlank() } ?: return
        val url = _state.value.url.trim().takeIf { it.isNotEmpty() } ?: return
        val tok = _state.value.token
        val mySeq = queueFetchSeq.merge(sid, 1L, Long::plus) ?: 1L
        val myEpoch = connectionEpoch.get()
        viewModelScope.launch(Dispatchers.IO) {
            val remote = PromptQueueApi.fetchQueue(url, tok, sid) ?: return@launch
            if (queueFetchSeq[sid] != mySeq || myEpoch != connectionEpoch.get()) return@launch
            val synced = promptQueueStore.replaceSession(sid, remote)
            if (_state.value.sessionId == sid) _state.update { it.copy(queuedPrompts = synced) }
        }
    }

    fun removeQueuedPrompt(id: String) {
        val s = _state.value
        val sid = s.sessionId ?: return
        val (_, remaining) = promptQueueStore.takeById(sid, id)
        _state.update { it.copy(queuedPrompts = remaining) }
        if (s.url.isNotBlank() && !id.startsWith("pending-")) {
            viewModelScope.launch(Dispatchers.IO) { PromptQueueApi.deleteQueuedPrompt(s.url, s.token, id) }
        }
    }

    fun editQueuedPrompt(id: String) {
        val s = _state.value
        val sid = s.sessionId ?: return
        val (item, remaining) = promptQueueStore.takeById(sid, id)
        if (item == null) return
        _state.update { cur ->
            val merged = if (cur.composerDraft.isBlank()) item.text else "${item.text}\n${cur.composerDraft}"
            cur.copy(
                composerDraft = merged, pendingImages = cur.pendingImages + item.images,
                pendingResources = cur.pendingResources + item.resources, queuedPrompts = remaining,
            )
        }
        if (s.url.isNotBlank() && !id.startsWith("pending-")) {
            viewModelScope.launch(Dispatchers.IO) { PromptQueueApi.deleteQueuedPrompt(s.url, s.token, id) }
        }
    }

    fun sendQueuedPromptNow(id: String) {
        val s = _state.value
        val sid = s.sessionId ?: return
        val (item, remaining) = promptQueueStore.takeById(sid, id)
        _state.update { it.copy(queuedPrompts = remaining) }
        if (id.startsWith("pending-")) {
            if (item != null && _state.value.sessionId == sid) {
                dispatchPromptInternal(item.text, item.audioClip, true, item.images, item.resources)
            }
            return
        }
        if (s.url.isNotBlank()) {
            activePromptJob?.cancel()
            _state.update { it.copy(isGenerating = true, activityLabel = "Steering…") }
            viewModelScope.launch(Dispatchers.IO) {
                if (!PromptQueueApi.sendQueuedPromptNow(s.url, s.token, id)) {
                    // 404 usually means host drain_loop already dispatched it — sync instead of double-sending!
                    refreshQueueForSession(sid)
                    syncActiveTurns()
                }
            }
        }
    }

    private fun tryEnqueueActivePrompt(
        trimmed: String,
        imagesToSend: List<PendingImageAttachment>,
        resourcesToSend: List<PromptResourceAttachment>,
        audioClip: RecordedAudioClip?,
        interrupt: Boolean,
    ): Boolean {
        val s = _state.value
        val sid = s.sessionId ?: return false
        val isBusy = s.isGenerating || s.activeTurns.containsKey(sid)
        if (interrupt || !isBusy || !s.isConnected) return false
        val (entry, nextQueue) = promptQueueStore.enqueue(sid, trimmed, imagesToSend, resourcesToSend, audioClip)
        draftsBySession.remove(sid)
        _state.update {
            it.copy(composerDraft = "", pendingImages = emptyList(), pendingResources = emptyList(), queuedPrompts = nextQueue)
        }
        if (s.url.isNotBlank()) {
            val req = EnqueuePromptPayload(sid, s.activeAgentId, s.cwd, trimmed, imagesToSend, resourcesToSend, audioClip)
            viewModelScope.launch(Dispatchers.IO) {
                val ok = PromptQueueApi.enqueuePrompt(s.url, s.token, req)
                if (ok) {
                    refreshQueueForSession(sid)
                } else {
                    val (_, rem) = promptQueueStore.takeById(sid, entry.id)
                    if (_state.value.sessionId == sid) {
                        _state.update { cur ->
                            cur.copy(
                                queuedPrompts = rem,
                                composerDraft = cur.composerDraft.ifBlank { trimmed },
                                pendingImages = cur.pendingImages.ifEmpty { imagesToSend },
                                pendingResources = cur.pendingResources.ifEmpty { resourcesToSend },
                                bannerMessage = "Couldn't queue follow-up — check connection and retry",
                                bannerSessionId = null,
                            )
                        }
                    }
                }
            }
        }
        return true
    }

    fun sendPrompt(text: String, audioClip: RecordedAudioClip? = null) {
        dispatchPromptInternal(text, audioClip, interruptOverride = false, overrideImages = null, overrideResources = null)
    }

    private fun isStaleTurn(myTurnGen: Long, myEpoch: Long): Boolean =
        myTurnGen != turnGeneration.get() || myEpoch != connectionEpoch.get()

    private fun hasPromptContent(
        trimmed: String,
        images: List<PendingImageAttachment>,
        resources: List<PromptResourceAttachment>,
        audioClip: RecordedAudioClip?,
    ): Boolean = trimmed.isNotEmpty() || images.isNotEmpty() || resources.isNotEmpty() || audioClip != null

    private fun dispatchPromptInternal(
        text: String,
        audioClip: RecordedAudioClip?,
        interruptOverride: Boolean,
        overrideImages: List<PendingImageAttachment>?,
        overrideResources: List<PromptResourceAttachment>?,
    ) {
        val currentState = _state.value
        val interrupt = interruptOverride || currentState.busySendMode == BusySendMode.INTERRUPT
        val trimmed = text.trim()
        val imagesToSend = overrideImages ?: currentState.pendingImages
        val resourcesToSend = overrideResources ?: currentState.pendingResources
        if (!hasPromptContent(trimmed, imagesToSend, resourcesToSend, audioClip)) return
        ElicitationReplyHelper.resolveComposerReply(currentState.items, trimmed, imagesToSend, resourcesToSend, audioClip)?.let { reply ->
            handleComposerElicitationReply(currentState.sessionId, reply); return
        }
        if (tryEnqueueActivePrompt(trimmed, imagesToSend, resourcesToSend, audioClip, interrupt)) return

        val activeClient = client
        val sessionId = currentState.sessionId
        if (activeClient == null || !currentState.isConnected || sessionId == null) {
            stagePromptForReconnect(currentState, text, audioClip)
            return
        }
        val wasGenerating = interrupt && (currentState.isGenerating || currentState.activeTurns.containsKey(sessionId))
        if (wasGenerating) activePromptJob?.cancel()
        activePromptSessionId = sessionId
        val msgId = "u-${nextLocalId.getAndIncrement()}"
        prepareOptimisticPromptTurn(sessionId, msgId, trimmed, audioClip, imagesToSend, resourcesToSend, wasGenerating)
        activePromptJob = launchPromptTurn(activeClient, sessionId, currentState.cwd, msgId, trimmed, imagesToSend, audioClip, resourcesToSend, wasGenerating)
    }

    @Suppress("LongParameterList")
    private fun launchPromptTurn(
        activeClient: RedstartClient,
        sessionId: String,
        sessionCwd: String,
        msgId: String,
        trimmed: String,
        imagesToSend: List<PendingImageAttachment>,
        audioClip: RecordedAudioClip?,
        resourcesToSend: List<PromptResourceAttachment>,
        wasGenerating: Boolean,
    ): Job {
        val myTurnGen = turnGeneration.incrementAndGet()
        val myEpoch = connectionEpoch.get()
        return viewModelScope.launch(Dispatchers.IO) {
            val queueMode = if (wasGenerating) "steer" else null
            val (lastError, acceptedAsync) = executePromptWithRetries(
                activeClient, sessionId, sessionCwd, trimmed, imagesToSend, audioClip, resourcesToSend, myTurnGen, myEpoch, queueMode,
            )
            if (isStaleTurn(myTurnGen, myEpoch) || acceptedAsync) return@launch
            val succeeded = handlePromptErrorIfAny(lastError, sessionId, msgId, trimmed, imagesToSend, resourcesToSend)
            finalizePromptTurn(activeClient, sessionId, succeeded, myEpoch)
        }
    }

    private fun stagePromptForReconnect(currentState: RedstartUiState, text: String, audioClip: RecordedAudioClip?) {
        if (currentState.url.isBlank()) return
        pendingPromptAfterConnect = QueuedPrompt(text, audioClip, currentState.url.trim(), currentState.sessionId)
        _state.update { it.copy(composerDraft = "", bannerMessage = "Resuming session…", bannerSessionId = null) }
        if (connectJob?.isActive != true) {
            reconnectJob?.cancel()
            reconnectAttempt = 0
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
    ) {
        cancelIdleBackgroundIndexing()
        voice.stopSpeaking()
        lastServiceStatus = null
        turnStartedAtMs = System.currentTimeMillis()
        turnStartUsedTokens = _state.value.usedTokens
        synchronized(turnToolCallIds) { turnToolCallIds.clear() }
        turnThoughtChars.set(0)
        turnOutputChars.set(0)
        thoughtStartedAtMs.set(0L)
        val label = if (wasGenerating) "Steering…" else "Thinking…"
        updateTurnServiceStatus(label)
        val displayBody = SessionHistoryReconciler.buildPromptDisplayBody(trimmed, audioClip, imagesToSend, resourcesToSend)
        draftsBySession.remove(sessionId)
        _state.update {
            it.copy(
                isGenerating = true, activityLabel = label, planSteps = emptyList(), speakingItemId = null,
                composerDraft = "", pendingImages = emptyList(), pendingResources = emptyList(),
                items = it.items + TimelineItem.Chat(id = msgId, sender = "You", body = displayBody, imageCount = imagesToSend.size),
            )
        }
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
    ): Pair<Throwable?, Boolean> {
        val wireImages = imagesToSend.map { PromptImageAttachment(it.mimeType, it.dataBase64) }
        val wireAudio = listOfNotNull(audioClip?.attachment)
        val res = runCatching {
            activeClient.sendPromptWithQueueModeAndCwd(
                sessionId, trimmed, wireImages, wireAudio, resourcesToSend, queueMode, sessionCwd.takeIf { it.isNotBlank() },
            )
        }
        if (isStaleTurn(myTurnGen, myEpoch)) return null to false
        if (res.isSuccess) {
            val raw = res.getOrNull().orEmpty()
            val acceptedAsync = raw.contains("\"stopReason\":\"steered\"") || raw.contains("\"stopReason\":\"queued\"")
            return null to acceptedAsync
        }
        return res.exceptionOrNull() to false
    }

    private fun handlePromptErrorIfAny(
        lastError: Throwable?,
        sessionId: String,
        msgId: String,
        trimmed: String,
        imagesToSend: List<PendingImageAttachment>,
        resourcesToSend: List<PromptResourceAttachment>,
    ): Boolean {
        if (lastError == null) return true
        if (_state.value.sessionId != sessionId) return false
        if (SessionHistoryReconciler.isTransientBusyError(lastError.message)) {
            _state.update { cur ->
                cur.copy(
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
            _state.update {
                it.copy(items = it.items + TimelineItem.Chat(id = errId, sender = "Error", body = lastError.message ?: "Prompt failed"))
            }
        }
        return false
    }

    private suspend fun finalizePromptTurn(
        activeClient: RedstartClient,
        sessionId: String,
        succeeded: Boolean,
        myEpoch: Long,
    ) {
        activePromptSessionId = null
        if (_state.value.voiceRepliesEnabled) voice.flushResponseSpeech()
        lastServiceStatus = null
        if (TurnActionBridge.isAppInForeground || !_state.value.isConnected) {
            RedstartTurnService.stop(getApplication())
        } else {
            RedstartTurnService.startOrUpdate(getApplication(), _state.value.hostName.ifBlank { "Redstart" }, "Listening for agent replies…", false)
        }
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
        val isStillActive = _state.value.sessionId == sessionId
        if (isStillActive) {
            _state.update { SessionHistoryReconciler.applyCompletedStats(it, stats, thoughtMs) }
        }
        if (succeeded) {
            val replyText = if (isStillActive) {
                (_state.value.items.lastOrNull() as? TimelineItem.Chat)?.takeIf { it.sender == "Agent" }?.body.orEmpty()
            } else {
                "Agent finished its turn."
            }
            if (!isStillActive) _state.update { it.copy(sessionsAwaitingAttention = it.sessionsAwaitingAttention + sessionId) }
            if (replyText.isNotBlank()) {
                RedstartNotifications.notifyTurnCompleted(getApplication(), sessionTitleFor(sessionId), replyText, sessionId, isStillActive)
            }
        }
        val refreshed = runCatching { activeClient.listSessionsParsed() }.getOrDefault(emptyList())
        if (myEpoch == connectionEpoch.get() && refreshed.isNotEmpty()) {
            _state.update { cur -> cur.copy(sessions = mergeSessionsPreservingActive(refreshed, cur.sessions, cur.sessionId, cur.cwd)) }
        }
        if (succeeded && _state.value.sessionId == sessionId) refreshQueueForSession(sessionId)
    }

    fun setConfigOption(configId: String, value: String) {
        val activeClient = client ?: return
        val sessionId = _state.value.sessionId ?: return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                activeClient.setConfigOption(sessionId, configId, value)
            }.onSuccess {
                _state.update { cur ->
                    if (cur.sessionId != sessionId) cur
                    else cur.copy(configOptions = AgentDialectHelpers.applyConfigOptionValue(cur.configOptions, configId, value))
                }
            }.onFailure { err ->
                _state.update { it.copy(bannerMessage = "Failed to update setting: ${err.message}") }
            }
        }
    }

    fun cancelActiveTurn() {
        voice.stopSpeaking()
        lastServiceStatus = null
        RedstartTurnService.stop(getApplication())
        val activeClient = client ?: return
        val sessionId = _state.value.sessionId ?: return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { activeClient.cancelTurn(sessionId) }
            _state.update {
                it.copy(
                    isGenerating = false,
                    activityLabel = null,
                    activeTurns = it.activeTurns - sessionId,
                    planSteps = SessionHistoryReconciler.finalizePlanSteps(it.planSteps, "cancelled"),
                )
            }
        }
    }

    fun respondToElicitation(requestIdJson: String, action: String, contentJson: String?) {
        val activeClient = client ?: return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { activeClient.respondElicitation(requestIdJson, action, contentJson) }
                .onFailure { err ->
                    _state.update { it.copy(bannerMessage = "Failed sending response: ${formatError(err)}", bannerSessionId = null) }
                }
        }
        _state.update { ElicitationStateReducers.resolveElicitation(it, requestIdJson, action) }
    }

    fun respondToPermission(
        requestId: ULong,
        option: PermissionOption?,
        answers: Map<String, String> = emptyMap(),
    ) {
        RedstartNotifications.dismissPermissionNotification(getApplication(), requestId)
        val activeClient = client ?: return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                if (answers.isNotEmpty()) {
                    activeClient.respondPermissionWithAnswers(requestId, option?.optionId, answers)
                } else {
                    activeClient.respondPermission(requestId, option?.optionId)
                }
            }
        }
        _state.update { ElicitationStateReducers.resolvePermission(it, requestId, option, answers) }
    }

    fun respondToPermissionById(requestId: ULong, optionId: String?) {
        val existing = _state.value.items.filterIsInstance<TimelineItem.Permission>().firstOrNull { it.requestId == requestId }
        val matchedOption = optionId?.let { id -> existing?.options?.firstOrNull { it.optionId == id } }
        if (matchedOption != null || optionId == null) {
            respondToPermission(requestId, matchedOption)
            return
        }
        RedstartNotifications.dismissPermissionNotification(getApplication(), requestId)
        val activeClient = client ?: return
        viewModelScope.launch(Dispatchers.IO) { runCatching { activeClient.respondPermission(requestId, optionId) } }
        _state.update { ElicitationStateReducers.markPermissionApproved(it, requestId) }
    }

    private fun beginReplayBuffer(sessionId: String? = null) {
        synchronized(replayLock) {
            isBufferingReplay = true
            replaySessionId = sessionId
            replayItems = mutableListOf()
            replayPlanSteps = emptyList()
        }
    }

    private fun finishReplayBuffer(): Pair<List<TimelineItem>, List<PlanStep>> {
        synchronized(replayLock) {
            isBufferingReplay = false
            replaySessionId = null
            val out = replayItems.toList()
            val plan = replayPlanSteps
            replayItems = mutableListOf()
            replayPlanSteps = emptyList()
            return out to plan
        }
    }

    private fun discardReplayBuffer(onlyIfSessionId: String? = null) {
        synchronized(replayLock) {
            if (onlyIfSessionId != null && replaySessionId != onlyIfSessionId) return
            isBufferingReplay = false
            replaySessionId = null
            replayItems = mutableListOf()
            replayPlanSteps = emptyList()
        }
    }

    private inline fun mutateTimeline(
        eventSessionId: String = "",
        crossinline mutator: (MutableList<TimelineItem>) -> Unit,
        crossinline uiUpdater: (RedstartUiState, List<TimelineItem>) -> RedstartUiState = { cur, list ->
            cur.copy(items = list)
        },
    ) {
        synchronized(replayLock) {
            if (isBufferingReplay) {
                if (replaySessionId == null || eventSessionId.isBlank() || replaySessionId == eventSessionId) {
                    mutator(replayItems)
                }
                return
            }
        }
        _state.update { current ->
            val list = current.items.toMutableList()
            mutator(list)
            uiUpdater(current, list)
        }
    }

    private fun matchesActiveSession(eventSessionId: String): Boolean {
        val current = _state.value.sessionId ?: return false
        return eventSessionId.isBlank() || current == eventSessionId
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
                _state.update {
                    it.copy(
                        connectionState = if (suppressErrorDialog && !connected) "Reconnecting…" else label,
                        isConnected = connected,
                        isGenerating = if (!connected) false else it.isGenerating,
                        activityLabel = if (!connected) null else it.activityLabel,
                        errorDialogMessage = when {
                            connected -> null
                            suppressErrorDialog -> null
                            errMsg != null -> errMsg
                            else -> it.errorDialogMessage
                        },
                    )
                }
                if (event.state is ConnectionState.Disconnected) {
                    scheduleAutoReconnect()
                }
            }
            is RedstartEvent.AgentInitialized -> {
                _state.update {
                    it.copy(
                        connectionState = "${event.name} ${event.version}",
                        isConnected = true,
                    )
                }
            }
            is RedstartEvent.AgentCapabilitiesUpdated -> {
                _state.update { it.copy(agentCapabilities = event.capabilities) }
            }
            is RedstartEvent.UserTextDelta -> {
                if (captureBackgroundIndexChunk(event.sessionId, "You", event.text)) return
                if (!matchesActiveSession(event.sessionId)) return
                val newId = "u-${nextLocalId.getAndIncrement()}"
                mutateTimeline(
                    eventSessionId = event.sessionId,
                    mutator = { list ->
                        val last = list.lastOrNull()
                        if (last is TimelineItem.Chat && last.sender == "You") {
                            list[list.lastIndex] = last.copy(body = last.body + event.text)
                        } else {
                            if (isBufferingReplay) replayPlanSteps = emptyList()
                            list.add(TimelineItem.Chat(id = newId, sender = "You", body = event.text))
                        }
                    },
                )
            }
            is RedstartEvent.TextDelta -> {
                if (captureBackgroundIndexChunk(event.sessionId, "Agent", event.text)) return
                if (!matchesActiveSession(event.sessionId)) return
                val isGen = _state.value.isGenerating
                if (isGen) {
                    turnOutputChars.addAndGet(event.text.length)
                    updateTurnServiceStatus("Responding…")
                }
                if (isGen && _state.value.voiceRepliesEnabled) {
                    voice.appendResponseChunk(event.text)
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
                if (isAwaitingQuestion && !isBufferingReplay && (event.sessionId.isBlank() || event.sessionId != bgIndexSessionId)) {
                    if (notifiedQuestionToolIds.add(event.toolCallId)) {
                        val parsedQuestion = parseAskQuestionDetail(event.detail)?.firstOrNull()?.question
                        val preview = parsedQuestion ?: "Agent is waiting for your answer."
                        val titleForSession = sessionTitleFor(event.sessionId)
                        RedstartNotifications.notifyAwaitingResponse(
                            context = getApplication(),
                            sessionId = event.sessionId,
                            sessionTitle = titleForSession,
                            messagePreview = preview,
                            isQuestion = true,
                            isActiveSession = isActive,
                        )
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
                    val buffered = synchronized(replayLock) {
                        if (isBufferingReplay) {
                            replayPlanSteps = extractedPlan
                            true
                        } else {
                            false
                        }
                    }
                    if (!buffered) {
                        _state.update {
                            it.copy(
                                planSteps = extractedPlan,
                                isGenerating = true,
                                activityLabel = "Working…",
                            )
                        }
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
                    mutator = { ElicitationStateReducers.upsertToolCallItem(it, event) },
                    uiUpdater = { current, list ->
                        current.copy(items = list, isGenerating = true, activityLabel = nextToolActivity ?: current.activityLabel)
                    },
                )
            }
            is RedstartEvent.PlanUpdate -> {
                if (!matchesActiveSession(event.sessionId)) return
                val buffered = synchronized(replayLock) {
                    if (isBufferingReplay) {
                        replayPlanSteps = event.steps
                        true
                    } else {
                        false
                    }
                }
                if (!buffered) {
                    _state.update { it.copy(planSteps = event.steps) }
                }
            }
            is RedstartEvent.AvailableCommands -> {
                if (bgIndexSessionId != null) return
                _state.update { it.copy(slashCommands = ElicitationStateReducers.normalizeSlashCommands(event.commands)) }
            }
            is RedstartEvent.ConfigOptionsUpdated -> {
                if (bgIndexSessionId != null) return
                _state.update { it.copy(configOptions = event.options) }
            }
            is RedstartEvent.UsageUpdated -> {
                if (bgIndexSessionId != null) return
                _state.update { SessionLifecycleReducers.applyUsageEvent(it, event) }
            }
            is RedstartEvent.SessionInfoUpdated -> {
                _state.update { cur ->
                    cur.copy(sessions = AgentDialectHelpers.applySessionTitleUpdate(cur.sessions, event.sessionId, event.title, cur.cwd))
                }
            }
            is RedstartEvent.CurrentModeUpdated -> {
                if (bgIndexSessionId != null || !matchesActiveSession(event.sessionId)) return
                _state.update { cur ->
                    cur.copy(configOptions = AgentDialectHelpers.applyConfigOptionValue(cur.configOptions, "mode", event.modeId))
                }
            }
            is RedstartEvent.TurnFinished -> {
                if (event.sessionId.isNotBlank() && event.sessionId == bgIndexSessionId) return
                if (!matchesActiveSession(event.sessionId)) {
                    if (!isBufferingReplay && event.sessionId.isNotBlank()) {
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
                val snapshot = _state.value.items
                val sid = event.sessionId.ifBlank { _state.value.sessionId.orEmpty() }
                if (sid.isNotBlank()) {
                    viewModelScope.launch(Dispatchers.IO) { searchIndex.indexSession(sid, snapshot) }
                }
                if (_state.value.voiceRepliesEnabled) voice.flushResponseSpeech()
                refreshWorkspace()
                refreshSessions()
                syncActiveTurns()
                if (sid.isNotBlank()) refreshQueueForSession(sid)
                _state.update { current -> SessionHistoryReconciler.applyTurnFinished(current, event.stopReason) }
            }
            is RedstartEvent.PermissionRequest -> {
                if (event.sessionId.isNotBlank() && event.sessionId == bgIndexSessionId) return
                val isActive = event.sessionId.isBlank() || matchesActiveSession(event.sessionId)
                val approveOption = event.options.firstOrNull {
                    it.kind?.contains("allow", ignoreCase = true) == true
                } ?: event.options.firstOrNull()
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
                    mutator = { list -> list.add(permItem) },
                    uiUpdater = { current, list ->
                        current.copy(
                            isGenerating = true,
                            activityLabel = "Waiting for input…",
                            hapticEventSeq = current.hapticEventSeq + 1,
                            items = list,
                        )
                    },
                )
            }
            is RedstartEvent.ElicitationRequest -> handleElicitationRequest(event)
            is RedstartEvent.ElicitationCompleted -> {
                if ((event.sessionId.isNotBlank() && event.sessionId == bgIndexSessionId) || !matchesActiveSession(event.sessionId)) return
                mutateTimeline(eventSessionId = event.sessionId, mutator = { ElicitationStateReducers.markElicitationCompletedInList(it, event.elicitationId) }, uiUpdater = { cur, list -> cur.copy(items = list) })
            }
            is RedstartEvent.PromptQueueUpdated -> handlePushQueueUpdate(event)
            is RedstartEvent.SessionCompacted -> {
                if ((event.sessionId.isNotBlank() && event.sessionId == bgIndexSessionId) || !matchesActiveSession(event.sessionId)) return
                val cmpId = "cmp-${nextLocalId.getAndIncrement()}"
                mutateTimeline(eventSessionId = event.sessionId, mutator = { ElicitationStateReducers.appendCompactionDivider(it, cmpId, event.summary, event.freedTokens) }, uiUpdater = { cur, list -> cur.copy(items = list) })
            }
            is RedstartEvent.SubagentUpdated -> {
                if ((event.sessionId.isNotBlank() && event.sessionId == bgIndexSessionId) || !matchesActiveSession(event.sessionId)) return
                val saId = "sa-${event.subagentId}-${nextLocalId.getAndIncrement()}"
                mutateTimeline(eventSessionId = event.sessionId, mutator = { ElicitationStateReducers.upsertSubagentItem(it, saId, event) }, uiUpdater = { cur, list -> cur.copy(items = list) })
            }
            is RedstartEvent.AuthCapabilitiesUpdated -> _state.update { it.copy(authSupportsLogout = event.supportsLogout, authMethods = event.methods) }
            is RedstartEvent.AuthRequired -> {
                if (bgIndexSessionId != null) return
                _state.update { it.copy(pendingAuthPrompt = PendingAuthPrompt(event.message, event.methods.ifEmpty { it.authMethods }), hapticEventSeq = it.hapticEventSeq + 1) }
                if (!TurnActionBridge.isAppInForeground) {
                    RedstartNotifications.notifyTurnCompleted(getApplication(), "Authentication required", event.message)
                }
            }
            is RedstartEvent.ProtocolError -> {
                if (bgIndexSessionId != null) return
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
            mutateTimeline(eventSessionId = sid, mutator = { ElicitationReplyHelper.markInteractiveResolvedInList(it, kind, reqIdJson) })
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
                val hasLocal = activePromptJob?.isActive == true && activePromptSessionId == targetSid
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
            if (ev.interrupt) voice.stopSpeaking()
            voice.speakFullText(ev.text)
        }
        _state.update { applyPhoneBridgeEventToState(it, ev) }
    }

    private fun onRemoteTurnFinished(params: JSONObject) {
        val sid = params.optString("sessionId")
        val reason = params.optString("stopReason").takeIf { it.isNotBlank() }
        if (sid.isNotBlank() && sid == _state.value.sessionId) {
            if (_state.value.voiceRepliesEnabled) voice.flushResponseSpeech()
            _state.update { SessionHistoryReconciler.applyTurnFinished(it, reason) }
            refreshWorkspace()
            refreshQueueForSession(sid)
            refreshCurrentSessionSnapshotSilently()
        } else if (sid.isNotBlank()) {
            _state.update { it.copy(sessionsAwaitingAttention = it.sessionsAwaitingAttention + sid) }
        }
        syncActiveTurns()
        refreshSessions()
    }

    private fun onQueuedPromptDispatched(params: JSONObject) {
        val sid = params.optString("sessionId")
        if (sid.isBlank() || sid != _state.value.sessionId) return
        val body = params.optString("text").ifBlank { params.optString("displayLabel") }
        if (body.isNotBlank()) {
            val msgId = "u-${nextLocalId.getAndIncrement()}"
            mutateTimeline(
                eventSessionId = sid,
                mutator = { ElicitationStateReducers.dedupeAndAppendQueuedPrompt(it, msgId, body) },
                uiUpdater = { cur, list -> cur.copy(isGenerating = true, activityLabel = "Thinking…", planSteps = emptyList(), items = list) },
            )
        }
        refreshQueueForSession(sid)
    }

    private fun captureBackgroundIndexChunk(sessionId: String, sender: String, text: String): Boolean {
        val target = bgIndexSessionId ?: return false
        if (sessionId != target) return false
        synchronized(bgIndexLock) {
            if (bgIndexSessionId != sessionId) return false
            ElicitationStateReducers.appendTranscriptChunk(bgIndexMessages, sender, text)
        }
        return true
    }

    private fun handleElicitationRequest(event: RedstartEvent.ElicitationRequest) {
        if (event.sessionId.isNotBlank() && event.sessionId == bgIndexSessionId) return
        val isActive = event.sessionId.isBlank() || matchesActiveSession(event.sessionId)
        val sid = event.sessionId.ifBlank { _state.value.sessionId.orEmpty() }
        val title = sid.takeIf { it.isNotBlank() }?.let(::sessionTitleFor) ?: "Redstart"
        if (sid.isNotBlank()) RedstartNotifications.notifyAwaitingResponse(getApplication(), sid, title, event.message, true, isActive)
        if (!isActive && event.sessionId.isNotBlank()) {
            _state.update { ElicitationStateReducers.applyBackgroundAttention(it, event.sessionId, title, "needs input", event.message, showBgBanner()) }
            return
        }
        if (_state.value.isGenerating) updateTurnServiceStatus("Waiting for input…")
        val item = ElicitationStateReducers.buildElicitationItem("el-${event.requestIdJson}-${nextLocalId.getAndIncrement()}", event)
        mutateTimeline(
            eventSessionId = event.sessionId,
            mutator = { it.add(item) },
            uiUpdater = { cur, list -> cur.copy(isGenerating = true, activityLabel = "Waiting for input…", hapticEventSeq = cur.hapticEventSeq + 1, items = list) },
        )
    }

    private fun handlePushQueueUpdate(event: RedstartEvent.PromptQueueUpdated) {
        if (event.sessionId.isBlank()) return
        val replaced = promptQueueStore.replaceSession(event.sessionId, ElicitationStateReducers.mapQueuedSnapshots(event.items))
        if (matchesActiveSession(event.sessionId)) _state.update { it.copy(queuedPrompts = replaced) }
    }

    private fun handleComposerElicitationReply(sessionId: String?, reply: ComposerQuestionReply) {
        if (reply is ComposerQuestionReply.Blocked) {
            showBannerNotice("Agent is waiting for the input card above — submit or decline it first.")
            return
        }
        sessionId?.let { draftsBySession.remove(it) }
        _state.update { it.copy(composerDraft = "") }
        when (reply) {
            is ComposerQuestionReply.ElicitationAnswer -> respondToElicitation(reply.requestIdJson, "accept", reply.contentJson)
            is ComposerQuestionReply.PermissionAnswer -> respondToPermission(reply.requestId, reply.option, reply.answers)
            ComposerQuestionReply.Blocked -> Unit
        }
    }

    private fun showBgBanner(): Boolean = !RedstartNotifications.areAlertNotificationsEnabled(getApplication())

    private fun formatError(err: Throwable): String = formatRedstartError(err)
}
