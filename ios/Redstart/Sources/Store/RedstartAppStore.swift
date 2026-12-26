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
        didSet { profileStore.themePreference = themePreference }
    }
    var chatFontFamily: ChatFontFamily = .serif {
        didSet { profileStore.chatFontFamily = chatFontFamily }
    }
    var chatTextSize: ChatTextSize = .medium {
        didSet { profileStore.chatTextSize = chatTextSize }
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
    var composerText: String = ""
    var activityBanner: String?
    var errorNotice: String?

    // MARK: - Presentation flags
    var showHostSetupSheet: Bool = false
    var showNewSessionSheet: Bool = false
    var showQRScannerSheet: Bool = false

    // MARK: - Internal runtime handles
    @ObservationIgnored var client: RedstartClient?
    @ObservationIgnored var eventBridge: RedstartEventBridge?
    @ObservationIgnored var eventTask: Task<Void, Never>?
    @ObservationIgnored var reconnectTask: Task<Void, Never>?
    @ObservationIgnored var bannerGraceTask: Task<Void, Never>?
    @ObservationIgnored var searchTask: Task<Void, Never>?
    @ObservationIgnored var connectionEpoch: UInt64 = 0
    @ObservationIgnored var sessionSelectGen: UInt64 = 0
    @ObservationIgnored var reconnectAttempt: Int = 0
    @ObservationIgnored var manualDisconnect: Bool = false

    init(profileStore: HostProfileStore = HostProfileStore()) {
        self.profileStore = profileStore
        self.savedHosts = profileStore.loadHosts()
        self.activeHostId = profileStore.activeHostId ?? savedHosts.first?.id
        self.themePreference = profileStore.themePreference
        self.chatFontFamily = profileStore.chatFontFamily
        self.chatTextSize = profileStore.chatTextSize
    }

    var activeHost: SavedHostProfile? {
        guard let activeHostId else { return savedHosts.first }
        return savedHosts.first { $0.id == activeHostId } ?? savedHosts.first
    }

    var activeToken: String? {
        guard let host = activeHost else { return nil }
        return profileStore.token(forHostId: host.id)
    }

    var isConnected: Bool {
        if case .connected = connectionState { return true }
        return false
    }

    var supportsClientSessionLease: Bool {
        serverHandshake?.capabilities.contains("client_session_lease") == true
    }

    // MARK: - Startup & Deep Links

    func bootstrapIfNeeded() {
        guard client == nil, let host = activeHost else { return }
        connect(to: host, agentId: host.lastAgentId, preferredSessionId: host.lastSessionId)
    }

    @discardableResult
    func handleIncomingUrl(_ url: URL) -> Bool {
        guard url.scheme?.lowercased() == "redstart" else { return false }
        return applyPairingUriString(url.absoluteString)
    }

    @discardableResult
    func applyPairingUriString(_ raw: String) -> Bool {
        guard let host = profileStore.applyPairingUri(raw) else {
            errorNotice = "Invalid Redstart pairing URI."
            return false
        }
        reloadHostsFromStore(selectId: host.id)
        showHostSetupSheet = false
        showQRScannerSheet = false
        connect(to: host, agentId: host.lastAgentId, preferredSessionId: host.lastSessionId)
        return true
    }

    func reloadHostsFromStore(selectId: String? = nil) {
        savedHosts = profileStore.loadHosts()
        if let selectId, savedHosts.contains(where: { $0.id == selectId }) {
            activeHostId = selectId
            profileStore.activeHostId = selectId
        } else if activeHost == nil {
            activeHostId = savedHosts.first?.id
            profileStore.activeHostId = activeHostId
        }
    }

    func saveHost(
        id: String? = nil,
        name: String,
        rawUrl: String,
        token: String,
        keepExistingTokenIfEmpty: Bool,
        defaultCwd: String,
        connectImmediately: Bool = true
    ) {
        let saved = profileStore.upsertHost(
            id: id,
            name: name,
            rawUrl: rawUrl,
            token: token,
            keepExistingTokenIfEmpty: keepExistingTokenIfEmpty,
            defaultCwd: defaultCwd
        )
        reloadHostsFromStore(selectId: saved.id)
        if connectImmediately {
            connect(to: saved, agentId: saved.lastAgentId, preferredSessionId: saved.lastSessionId)
        }
    }

    func deleteHost(id: String) {
        let deletingActive = (activeHostId == id)
        profileStore.deleteHost(id: id)
        reloadHostsFromStore()
        if deletingActive {
            disconnect(manual: true)
            if let next = activeHost {
                connect(to: next, agentId: next.lastAgentId, preferredSessionId: next.lastSessionId)
            }
        }
    }

    // MARK: - Connection Lifecycle & Auto-Reconnect

    func connect(
        to host: SavedHostProfile,
        agentId: String? = nil,
        preferredSessionId: String? = nil,
        isAutoReconnect: Bool = false
    ) {
        let switchingHost = (activeHostId != host.id)
        activeHostId = host.id
        profileStore.activeHostId = host.id
        activeAgentId = agentId ?? host.lastAgentId
        activeCwd = host.defaultCwd.isEmpty ? "." : host.defaultCwd
        manualDisconnect = false
        if !isAutoReconnect {
            reconnectAttempt = 0
            reconnectBanner = .hidden
            errorNotice = nil
        }
        if switchingHost {
            timeline = []
            planSteps = []
            pendingPermissions = []
            pendingElicitations = []
            queuedPrompts = []
            configOptions = []
            slashCommands = []
            unifiedSessions = []
            activeSessionId = preferredSessionId ?? host.lastSessionId
        } else if let preferredSessionId {
            activeSessionId = preferredSessionId
        }

        teardownConnectionTasks()
        connectionEpoch &+= 1
        let myEpoch = connectionEpoch
        connectionState = .connecting

        let wsUrl = HostUrlResolver.webSocketUrl(baseUrl: host.baseUrl, agentId: activeAgentId)
        let token = profileStore.token(forHostId: host.id)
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

        Task { [weak self] in
            guard let self else { return }
            do {
                try await newClient.connect()
                guard self.connectionEpoch == myEpoch else { return }
                _ = try await newClient.initialize()
                guard self.connectionEpoch == myEpoch else { return }
                self.reconnectAttempt = 0
                self.bannerGraceTask?.cancel()
                self.reconnectBanner = .hidden
                await self.refreshUnifiedSessions()
                guard self.connectionEpoch == myEpoch else { return }
                await self.restoreOrOpenInitialSession(
                    preferredId: preferredSessionId ?? self.activeSessionId,
                    epoch: myEpoch
                )
            } catch {
                guard self.connectionEpoch == myEpoch else { return }
                self.connectionState = .error(message: error.localizedDescription)
                self.scheduleReconnect(reason: error.localizedDescription, epoch: myEpoch)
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
        guard let host = activeHost, !manualDisconnect else { return }
        if !isConnected {
            reconnectNow()
        } else if let sid = activeSessionId {
            Task { [weak self] in
                await self?.silentRefreshActiveSession(sessionId: sid)
            }
        }
    }

    func disconnect(manual: Bool) {
        manualDisconnect = manual
        connectionEpoch &+= 1
        teardownConnectionTasks()
        connectionState = .disconnected
        if manual {
            reconnectBanner = .hidden
        }
    }

    private func teardownConnectionTasks() {
        reconnectTask?.cancel()
        reconnectTask = nil
        bannerGraceTask?.cancel()
        bannerGraceTask = nil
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

    func scheduleReconnect(reason: String, epoch: UInt64) {
        guard !manualDisconnect, let host = activeHost, epoch == connectionEpoch else { return }
        reconnectAttempt += 1
        let delaysMs: [UInt64] = [500, 1_000, 2_000, 4_000, 8_000]
        let delayMs = delaysMs[min(reconnectAttempt - 1, delaysMs.count - 1)]

        if bannerGraceTask == nil && reconnectBanner == .hidden {
            let attemptSnapshot = reconnectAttempt
            bannerGraceTask = Task { [weak self] in
                try? await Task.sleep(nanoseconds: 2_500_000_000)
                guard let self, !Task.isCancelled, self.connectionEpoch == epoch, !self.isConnected else {
                    return
                }
                self.reconnectBanner = .reconnecting(
                    attempt: attemptSnapshot,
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
            guard let self, !Task.isCancelled, self.connectionEpoch == epoch else { return }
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
