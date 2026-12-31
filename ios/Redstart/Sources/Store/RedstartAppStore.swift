import Foundation
import Observation
import RedstartCore

/// Root `@Observable` state coordinator for the Redstart iOS/iPadOS client.
@MainActor
@Observable
final class RedstartAppStore {
    // MARK: - Persisted hosts & preferences
    let profileStore: HostProfileStore
    var savedHosts: [SavedHostProfile] = []
    var activeHostId: String?
    var themePreference: ThemePreference = .system {
        didSet {
            profileStore.themePreference = themePreference
            pushSyncedPrefIfNeeded(key: "theme", value: themePreference.rawValue)
        }
    }
    var chatFontFamily: ChatFontFamily = .serif {
        didSet { profileStore.chatFontFamily = chatFontFamily }
    }
    var chatTextSize: ChatTextSize = .medium {
        didSet { profileStore.chatTextSize = chatTextSize }
    }
    var busySendMode: BusySendMode = .queue {
        didSet { handleSyncedPrefChanged(key: "busy_send_mode", value: busySendMode.rawValue) }
    }
    var autoArchiveDays: AutoArchiveDays = .off {
        didSet { handleSyncedPrefChanged(key: "auto_archive_days", value: autoArchiveDays.wireValue) }
    }
    var conciseMode: Bool = false {
        didSet { handleSyncedPrefChanged(key: "concise_mode", value: conciseMode ? "true" : "false") }
    }
    var pttAutoSend: Bool = true {
        didSet { handleSyncedPrefChanged(key: "ptt_auto_send", value: pttAutoSend ? "true" : "false") }
    }
    var pttRawAudio: Bool = false {
        didSet { handleSyncedPrefChanged(key: "ptt_raw_audio", value: pttRawAudio ? "true" : "false") }
    }
    var ttsVoiceIdentifier: String = "" {
        didSet {
            syncVoiceControllerSettings()
            handleSyncedPrefChanged(key: "tts_voice", value: ttsVoiceIdentifier)
        }
    }
    var ttsSpeechRate: Double = 1.0 {
        didSet {
            let clamped = SyncedPrefsCodec.clampSpeechRateMultiplier(ttsSpeechRate)
            if clamped != ttsSpeechRate { ttsSpeechRate = clamped; return }
            syncVoiceControllerSettings()
            handleSyncedPrefChanged(
                key: "tts_rate",
                value: SyncedPrefsCodec.formatSpeechRateWireValue(ttsSpeechRate)
            )
        }
    }

    // MARK: - Live connection & handshake
    var connectionState: ConnectionState = .disconnected
    var reconnectBanner: ReconnectBannerState = .hidden
    var serverHandshake: ServerHandshakeEventInfo?
    var agentName: String = ""
    var activeAgentId: String?
    var activeSessionId: String?
    var activeCwd: String = "."
    var activeSessionTitle: String = ""

    // MARK: - Unified sidebar & search state
    var unifiedSessions: [CoreUnifiedSession] = []
    var unifiedHosts: [CoreFleetSessionHost] = []
    var unifiedAgents: [CoreFleetSessionAgent] = []
    var hasMultipleHosts: Bool = false
    var sidebarTab: CoreUnifiedFilterTab = .recent
    var filterHostId: String?
    var filterAgentId: String?
    var includeArchived: Bool = false
    var searchQuery: String = ""
    var searchSnippets: [String: String] = [:]
    var remoteSearchHits: [CoreFleetSearchHit] = []
    var isRefreshingSessions: Bool = false

    // MARK: - Active session timeline & interactive state
    var timeline: [TimelineItem] = []
    var isGenerating: Bool = false
    var isLoadingSession: Bool = false
    var planSteps: [PlanStep] = []
    var configOptions: [ConfigOptionInfo] = []
    var slashCommands: [SlashCommandInfo] = []
    var pendingPermissions: [PendingPermission] = []
    var pendingElicitations: [PendingElicitation] = []
    var queuedPrompts: [CoreQueuedFollowUp] = []
    var usageState = SessionUsageState()
    var turnChangesSummary: TurnChangesSummary?
    var composerText: String = ""
    @ObservationIgnored var sessionDrafts: [String: String] = [:]
    var pendingAttachments: [PendingComposerAttachment] = []
    var activityBanner: String?
    var errorNotice: String?
    var phoneActionBanner: PhoneActionBanner?
    var pendingExternalUrl: String?
    var pendingWorkspacePreview: PendingWorkspacePreview?

    // MARK: - Voice & Notifications
    let voiceController = VoiceDictationController()
    let audioClipRecorder = AudioClipRecorder()
    let handsFreeCoordinator: HandsFreeCockpitCoordinator
    let notificationManager: LocalNotificationManager
    var spokenRepliesEnabled: Bool = true {
        didSet {
            persistLocalSyncedPrefs()
            pushSyncedPrefIfNeeded(
                key: "voice_replies",
                value: spokenRepliesEnabled ? "true" : "false"
            )
        }
    }
    @ObservationIgnored var isApplyingRemotePrefs: Bool = false

    // MARK: - Presentation flags
    var showHostSetupSheet: Bool = false
    var showNewSessionSheet: Bool = false
    var showQRScannerSheet: Bool = false
    var activeUtilitySheet: ActiveUtilitySheet?
    var pendingPairingConfirmation: PendingPairingRequest?
    var fleetBadges = FleetBadgeSummary()
    var preferredAttentionScope: FleetScopeChoice = .local

    // MARK: - Internal runtime handles
    let diagramRenderer: HostDiagramRenderer
    @ObservationIgnored var client: RedstartClient?
    @ObservationIgnored var eventBridge: RedstartEventBridge?
    @ObservationIgnored var connectTask: Task<Void, Never>?
    @ObservationIgnored var eventTask: Task<Void, Never>?
    @ObservationIgnored var reconnectTask: Task<Void, Never>?
    @ObservationIgnored var bannerGraceTask: Task<Void, Never>?
    @ObservationIgnored var searchTask: Task<Void, Never>?
    @ObservationIgnored var connectedHostId: String?
    @ObservationIgnored var connectedHostKey: String?
    @ObservationIgnored var queuedPairingConfirmation: PendingPairingRequest?
    @ObservationIgnored var queuedUtilitySheet: ActiveUtilitySheet?
    var connectionEpoch: UInt64 = 0
    var diagramCacheEpoch: UInt64 = 0
    @ObservationIgnored var diagramCacheClearGen: UInt64 = 0
    @ObservationIgnored var diagramCacheClearTask: Task<Void, Never>?
    @ObservationIgnored var sessionSelectGen: UInt64 = 0
    @ObservationIgnored var timelineMutationGen: UInt64 = 0
    @ObservationIgnored var promptQueueGen: UInt64 = 0
    @ObservationIgnored var composerAttachmentGen: UInt64 = 0
    @ObservationIgnored var refreshSessionsGen: UInt64 = 0
    @ObservationIgnored var fleetBadgesGen: UInt64 = 0
    @ObservationIgnored var reconnectScheduledEpoch: UInt64?
    @ObservationIgnored var reconnectAttempt: Int = 0
    @ObservationIgnored var manualDisconnect: Bool = false
    @ObservationIgnored var isCreatingSession: Bool = false

    init(
        profileStore: HostProfileStore = HostProfileStore(),
        notificationManager: LocalNotificationManager? = nil,
        diagramRenderer: HostDiagramRenderer = .shared,
        handsFreeCoordinator: HandsFreeCockpitCoordinator? = nil
    ) {
        self.profileStore = profileStore
        self.notificationManager = notificationManager ?? LocalNotificationManager()
        self.diagramRenderer = diagramRenderer
        self.handsFreeCoordinator = handsFreeCoordinator
            ?? HandsFreeCockpitCoordinator(audio: LiveHandsFreeAudioDriver(voiceController: voiceController))
        self.savedHosts = profileStore.loadHosts()
        self.activeHostId = profileStore.activeHostId ?? savedHosts.first?.id
        self.themePreference = profileStore.themePreference
        self.chatFontFamily = profileStore.chatFontFamily
        self.chatTextSize = profileStore.chatTextSize
        loadPersistedSyncedPreferences()
        attachHandsFreeBridge()
    }

    var activeHost: SavedHostProfile? {
        guard let activeHostId else { return savedHosts.first }
        return savedHosts.first { $0.id == activeHostId } ?? savedHosts.first
    }

    var activeToken: String? {
        guard let host = activeHost else { return nil }
        return profileStore.safeToken(for: host)
    }

    var isConnected: Bool {
        if case .connected = connectionState { return true }
        return false
    }

    var supportsClientSessionLease: Bool {
        serverHandshake?.capabilities.contains("client_session_lease") == true
    }

    var hasBlockingModalSheet: Bool {
        showHostSetupSheet
            || showNewSessionSheet
            || showQRScannerSheet
            || pendingWorkspacePreview != nil
            || isHandsFreeMode
    }

    var hasPresentedSheet: Bool {
        hasBlockingModalSheet || activeUtilitySheet != nil
    }

    var currentComposerAttachmentFence: ComposerAttachmentFence {
        ComposerAttachmentFence(
            hostId: activeHostId,
            sessionId: activeSessionId,
            connectionEpoch: connectionEpoch,
            attachmentGen: composerAttachmentGen
        )
    }

    // MARK: - Connection Lifecycle & Auto-Reconnect

    func prepareConnectionState(
        to host: SavedHostProfile,
        resolvedAgent: String?,
        preferredSessionId: String?,
        isAutoReconnect: Bool
    ) {
        let hostKey = HostUrlResolver.canonicalHostKey(host.baseUrl)
        let switchingHost = (connectedHostId != host.id) || (connectedHostKey != hostKey)
        let switchingAgent = (!switchingHost && resolvedAgent != activeAgentId)
        activeHostId = host.id
        profileStore.activeHostId = host.id
        connectedHostId = host.id
        connectedHostKey = hostKey
        activeAgentId = resolvedAgent
        activeCwd = host.defaultCwd.isEmpty ? "." : host.defaultCwd
        manualDisconnect = false
        if !isAutoReconnect {
            reconnectAttempt = 0
            reconnectBanner = .hidden
            errorNotice = nil
        }
        if switchingHost {
            resetHostScopedState(nextSessionId: preferredSessionId ?? host.lastSessionId)
        } else if switchingAgent || (preferredSessionId != nil && preferredSessionId != activeSessionId) {
            resetSessionScopedState()
            activeSessionId = preferredSessionId ?? (switchingAgent ? nil : activeSessionId)
        }
    }

    func connect(
        to host: SavedHostProfile,
        agentId: String? = nil,
        preferredSessionId: String? = nil,
        isAutoReconnect: Bool = false
    ) {
        let resolvedAgent = agentId ?? host.lastAgentId
        let wsUrl = HostUrlResolver.webSocketUrl(baseUrl: host.baseUrl, agentId: resolvedAgent)
        guard !wsUrl.isEmpty else {
            errorNotice = HostUpsertError.invalidUrl.localizedDescription
            return
        }

        prepareConnectionState(
            to: host,
            resolvedAgent: resolvedAgent,
            preferredSessionId: preferredSessionId,
            isAutoReconnect: isAutoReconnect
        )

        teardownConnectionTasks(preserveBannerGrace: isAutoReconnect)
        connectionEpoch &+= 1
        let myEpoch = connectionEpoch
        let initialSelectGen = sessionSelectGen
        connectionState = .connecting
        handsFreeCoordinator.onConnectionChanged()

        let token = profileStore.safeToken(for: host)
        let bridge = RedstartEventBridge()
        let newClient = RedstartClient(url: wsUrl, token: token, listener: bridge)
        self.eventBridge = bridge
        self.client = newClient

        eventTask = Task { [weak self] in
            for await event in bridge.stream {
                guard let self, self.connectionEpoch == myEpoch else { break }
                self.handleEvent(event, epoch: myEpoch)
            }
        }

        connectTask = Task { [weak self] in
            guard let self else {
                await newClient.disconnect()
                return
            }
            do {
                try await newClient.connect()
                guard self.connectionEpoch == myEpoch else {
                    await newClient.disconnect()
                    return
                }
                _ = try await newClient.initialize()
                guard self.connectionEpoch == myEpoch else {
                    await newClient.disconnect()
                    return
                }
                self.reconnectAttempt = 0
                self.reconnectScheduledEpoch = nil
                self.bannerGraceTask?.cancel()
                self.bannerGraceTask = nil
                self.reconnectBanner = .hidden
                await self.refreshUnifiedSessions()
                guard self.connectionEpoch == myEpoch else { return }
                Task { [weak self] in
                    await self?.refreshFleetBadges()
                    await self?.refreshSyncedPreferencesFromHost()
                }
                await self.restoreOrOpenInitialSession(
                    preferredId: preferredSessionId ?? self.activeSessionId,
                    epoch: myEpoch,
                    selectGen: initialSelectGen
                )
            } catch {
                await newClient.disconnect()
                guard self.connectionEpoch == myEpoch else { return }
                let reason = RedstartErrorFormatter.describe(error)
                self.connectionState = .error(message: reason)
                self.handsFreeCoordinator.onConnectionChanged()
                self.scheduleReconnect(reason: reason, epoch: myEpoch)
            }
        }
    }

    func reconnectNow() {
        guard let host = activeHost else { return }
        reconnectAttempt = 0
        connect(
            to: host,
            agentId: activeAgentId,
            preferredSessionId: activeSessionId,
            isAutoReconnect: false
        )
    }

    func handleSceneBecameActive() {
        guard activeHost != nil, !manualDisconnect else { return }
        if case .connecting = connectionState { return }
        if !isConnected {
            reconnectNow()
        } else {
            let myMutationGen = timelineMutationGen
            Task { [weak self] in
                await self?.refreshFleetBadges()
                if let sid = self?.activeSessionId {
                    await self?.silentRefreshActiveSession(
                        sessionId: sid,
                        expectedMutationGen: myMutationGen
                    )
                }
            }
        }
    }

    func disconnect(manual: Bool) {
        manualDisconnect = manual
        connectionEpoch &+= 1
        teardownConnectionTasks(preserveBannerGrace: false)
        connectionState = .disconnected
        handsFreeCoordinator.onConnectionChanged()
        if manual {
            reconnectBanner = .hidden
        }
    }

    func resetSessionScopedState() {
        timelineMutationGen &+= 1
        promptQueueGen &+= 1
        timeline = []
        planSteps = []
        pendingPermissions = []
        pendingElicitations = []
        queuedPrompts = []
        usageState = SessionUsageState()
        turnChangesSummary = nil
        isGenerating = false
        activeSessionTitle = ""
        phoneActionBanner = nil
        pendingExternalUrl = nil
        pendingWorkspacePreview = nil
        handsFreeCoordinator.onSessionContextReset()
    }

    func resetHostScopedState(nextSessionId: String?) {
        resetSessionScopedState()
        pendingAttachments = []
        composerAttachmentGen &+= 1
        voiceController.finishDictation()
        voiceController.stopSpeaking()
        audioClipRecorder.cancelRecording()
        configOptions = []
        slashCommands = []
        unifiedSessions = []
        unifiedHosts = []
        unifiedAgents = []
        hasMultipleHosts = false
        filterHostId = nil
        filterAgentId = nil
        searchSnippets = [:]
        remoteSearchHits = []
        serverHandshake = nil
        agentName = ""
        isLoadingSession = false
        fleetBadgesGen &+= 1
        fleetBadges = FleetBadgeSummary()
        preferredAttentionScope = .local
        activeSessionId = nextSessionId
    }

    private func teardownConnectionTasks(preserveBannerGrace: Bool) {
        sessionSelectGen &+= 1
        fleetBadgesGen &+= 1
        reconnectScheduledEpoch = nil
        isCreatingSession = false
        isLoadingSession = false
        connectTask?.cancel()
        connectTask = nil
        reconnectTask?.cancel()
        reconnectTask = nil
        searchTask?.cancel()
        searchTask = nil
        if !preserveBannerGrace {
            bannerGraceTask?.cancel()
            bannerGraceTask = nil
        }
        eventTask?.cancel()
        eventTask = nil
        eventBridge?.finish()
        eventBridge = nil
        if let oldClient = client {
            client = nil
            Task.detached {
                await oldClient.disconnect()
            }
        }
    }

    static let reconnectBannerGraceNanoseconds: UInt64 = 6_000_000_000

    func scheduleReconnect(reason: String, epoch: UInt64) {
        guard !manualDisconnect,
              let host = activeHost,
              epoch == connectionEpoch,
              reconnectScheduledEpoch != epoch
        else {
            return
        }
        reconnectScheduledEpoch = epoch
        reconnectAttempt += 1
        let delaysMs: [UInt64] = [500, 1_000, 2_000, 4_000, 8_000]
        let delayMs = delaysMs[min(reconnectAttempt - 1, delaysMs.count - 1)]

        if bannerGraceTask == nil && reconnectBanner == .hidden {
            let attemptSnapshot = reconnectAttempt
            bannerGraceTask = Task { [weak self] in
                try? await Task.sleep(nanoseconds: Self.reconnectBannerGraceNanoseconds)
                guard let self, !Task.isCancelled, !self.manualDisconnect, !self.isConnected else {
                    return
                }
                self.reconnectBanner = .reconnecting(
                    attempt: max(attemptSnapshot, self.reconnectAttempt),
                    message: "Connection lost — reconnecting…"
                )
            }
        } else if case .reconnecting = reconnectBanner {
            reconnectBanner = .reconnecting(
                attempt: reconnectAttempt,
                message: "Reconnecting (attempt \(reconnectAttempt))…"
            )
        }

        reconnectTask?.cancel()
        reconnectTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: delayMs * 1_000_000)
            guard let self, !Task.isCancelled, self.connectionEpoch == epoch, !self.manualDisconnect else {
                return
            }
            self.connect(
                to: host,
                agentId: self.activeAgentId,
                preferredSessionId: self.activeSessionId,
                isAutoReconnect: true
            )
        }
        _ = reason
    }
}
