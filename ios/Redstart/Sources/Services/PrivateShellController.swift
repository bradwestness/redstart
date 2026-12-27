import Foundation
import Observation
import RedstartCore

/// Bridges `RedstartPtyClient` UniFFI callbacks onto `@MainActor` with generation fencing.
private final class PtyEventBridge: PtyEventListener, @unchecked Sendable {
    private let generation: UInt64
    private weak var controller: PrivateShellController?

    init(generation: UInt64, controller: PrivateShellController) {
        self.generation = generation
        self.controller = controller
    }

    func onConnected(shell: String, cwd: String, fingerprint: String) {
        let gen = generation
        Task { @MainActor [weak controller] in
            controller?.handleConnected(generation: gen, shell: shell, cwd: cwd, fingerprint: fingerprint)
        }
    }

    func onTabAttached(sessionId: String, label: String, persistent: Bool) {
        let gen = generation
        Task { @MainActor [weak controller] in
            controller?.handleTabAttached(
                generation: gen,
                sessionId: sessionId,
                label: label,
                persistent: persistent
            )
        }
    }

    func onReconnecting(attempt: UInt32, reason: String) {
        let gen = generation
        Task { @MainActor [weak controller] in
            controller?.handleReconnecting(generation: gen, attempt: attempt, reason: reason)
        }
    }

    func onScreenUpdated(snapshot: PtyScreenSnapshot) {
        let gen = generation
        Task { @MainActor [weak controller] in
            controller?.handleScreenUpdated(generation: gen, snapshot: snapshot)
        }
    }

    func onForegroundProcessChanged(process: String?) {
        let gen = generation
        Task { @MainActor [weak controller] in
            controller?.handleForegroundProcess(generation: gen, process: process)
        }
    }

    func onProgramStatusChanged(status: String?, detail: String?) {
        let gen = generation
        Task { @MainActor [weak controller] in
            controller?.handleProgramStatus(generation: gen, status: status, detail: detail)
        }
    }

    func onExited(exitCode: Int32) {
        let gen = generation
        Task { @MainActor [weak controller] in
            controller?.handleExited(generation: gen, exitCode: exitCode)
        }
    }

    func onError(message: String) {
        let gen = generation
        Task { @MainActor [weak controller] in
            controller?.handleError(generation: gen, message: message)
        }
    }

    func onClosed() {
        let gen = generation
        Task { @MainActor [weak controller] in
            controller?.handleClosed(generation: gen)
        }
    }
}

/// `@MainActor` controller managing E2EE `RedstartPtyClient` sessions and persistent tabs.
@MainActor
@Observable
final class PrivateShellController {
    var connectionState: PrivateShellConnectionState = .idle
    var snapshot: PtyScreenSnapshot?
    var tabs: [CorePtyTabSummary] = []
    var activeTabId: String?
    var activeTabLabel: String = "Shell"
    var activeTabPersistent: Bool = true
    var foregroundProcess: String?
    var programStatus: String?
    var statusDetail: String?
    var ctrlArmed: Bool = false
    var errorMessage: String?
    var isLoadingTabs: Bool = false

    @ObservationIgnored private let dependencies: PrivateShellDependencies
    @ObservationIgnored private var client: (any RedstartPtyClientProtocol)?
    @ObservationIgnored private var eventBridge: PtyEventBridge?
    @ObservationIgnored private var connectTask: Task<Void, Never>?
    @ObservationIgnored private var sessionFence = PrivateShellSessionFence()
    @ObservationIgnored private var tabsLoadFence = SheetLoadFence(isLoading: false)
    @ObservationIgnored private var cols: UInt16 = 80
    @ObservationIgnored private var rows: UInt16 = 24
    @ObservationIgnored private var hostBaseUrl: String = ""
    @ObservationIgnored private var hostToken: String?
    @ObservationIgnored private var defaultCwd: String = "."
    @ObservationIgnored private var isDismissed: Bool = false

    init(dependencies: PrivateShellDependencies = PrivateShellDependencies()) {
        self.dependencies = dependencies
    }

    func configure(baseUrl: String, token: String?, cwd: String) {
        if baseUrl != hostBaseUrl || token != hostToken {
            _ = sessionFence.advance()
            teardownClient(sendExplicitClose: false)
            tabsLoadFence.invalidatePending()
            tabsLoadFence.isLoading = false
            isLoadingTabs = false
            tabs = []
            activeTabId = nil
            activeTabLabel = "Shell"
            activeTabPersistent = true
            foregroundProcess = nil
            programStatus = nil
            statusDetail = nil
            connectionState = .idle
            snapshot = nil
            errorMessage = nil
        }
        hostBaseUrl = baseUrl
        hostToken = token
        updateDefaultCwd(cwd)
    }

    func updateDefaultCwd(_ cwd: String) {
        let trimmed = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        defaultCwd = trimmed.isEmpty ? "." : trimmed
    }

    func bootstrap(baseUrl: String, token: String?, cwd: String) async {
        isDismissed = false
        let hostChanged = (baseUrl != hostBaseUrl) || (token != hostToken)
        configure(baseUrl: baseUrl, token: token, cwd: cwd)
        if case .rejected(let reason) = PrivateShellSecurity.resolveSecurePtyUrl(from: hostBaseUrl) {
            clearSessionState(sendExplicitClose: false)
            errorMessage = reason
            connectionState = .insecureTransport(reason)
            return
        }
        let bootGen = sessionFence.generation
        await refreshTabs()
        guard !Task.isCancelled, !isDismissed, sessionFence.isCurrent(bootGen) else { return }
        if !hostChanged && hasActiveOrPendingSession {
            return
        }
        if let preferred = selectBootstrapTab() {
            attachTab(preferred)
        } else {
            connectNewTab(label: nil, persistent: true)
        }
    }

    private var hasActiveOrPendingSession: Bool {
        switch connectionState {
        case .connecting, .connected, .reconnecting:
            client != nil || connectTask != nil
        case .idle, .exited, .failed, .insecureTransport:
            false
        }
    }

    private func selectBootstrapTab() -> CorePtyTabSummary? {
        if let sid = activeTabId, let matching = tabs.first(where: { $0.sessionId == sid }) {
            return matching
        }
        return tabs.first(where: { $0.persistent }) ?? tabs.first
    }

    func refreshTabs() async {
        guard !hostBaseUrl.isEmpty, !isDismissed else { return }
        let seq = tabsLoadFence.beginLoad()
        isLoadingTabs = true
        let wsUrl = hostBaseUrl
        let token = hostToken
        let fetchTabs = dependencies.fetchTabs
        let fetched = await Task.detached {
            fetchTabs(wsUrl, token)
        }.value
        guard !Task.isCancelled, !isDismissed else {
            tabsLoadFence.abortIfCurrent(seq: seq)
            isLoadingTabs = tabsLoadFence.isLoading
            return
        }
        guard tabsLoadFence.finishIfCurrent(seq: seq) else { return }
        isLoadingTabs = false
        if let fetched {
            tabs = fetched
        }
    }

    func connectNewTab(label: String?, persistent: Bool) {
        let sanitizedLabel = label.flatMap { coreSanitizePtyLabel(raw: $0) }
        startConnection(
            label: sanitizedLabel,
            persistent: persistent,
            resumeSessionId: nil,
            cwd: defaultCwd
        )
    }

    func attachTab(_ tab: CorePtyTabSummary) {
        startConnection(
            label: tab.label.isEmpty ? nil : tab.label,
            persistent: tab.persistent,
            resumeSessionId: tab.sessionId,
            cwd: tab.cwd.isEmpty ? defaultCwd : tab.cwd
        )
    }

    func closeTab(_ tab: CorePtyTabSummary) async {
        let wsUrl = hostBaseUrl
        let token = hostToken
        let sid = tab.sessionId
        let closeTabFn = dependencies.closeTab
        if activeTabId == sid {
            disconnectAndClear()
        }
        let closed = await Task.detached {
            closeTabFn(wsUrl, token, sid)
        }.value
        guard !Task.isCancelled, !isDismissed, hostBaseUrl == wsUrl else { return }
        if !closed {
            errorMessage = "Could not close shell tab."
        }
        await refreshTabs()
    }

    func sendText(_ text: String) {
        guard let client, !text.isEmpty else { return }
        let armed = ctrlArmed
        ctrlArmed = false
        _ = client.sendTextNow(text: text, ctrlArmed: armed)
    }

    func sendExtraKey(_ key: PtyExtraKey) {
        guard let client else { return }
        ctrlArmed = false
        _ = client.sendBytesNow(data: key.bytes)
    }

    func updateViewportSize(cols newCols: UInt16, rows newRows: UInt16) {
        guard newCols != cols || newRows != rows else { return }
        cols = newCols
        rows = newRows
        client?.updateSizeNow(cols: newCols, rows: newRows)
    }

    func setScrollback(_ offset: UInt32) {
        guard let client else { return }
        snapshot = client.setScrollback(offset: offset)
    }

    func reconnectNow() {
        guard !connectionState.isInsecureTransport else { return }
        isDismissed = false
        if case .reconnecting = connectionState, let client {
            client.reconnectNow()
            return
        }
        if let sid = activeTabId, let tab = tabs.first(where: { $0.sessionId == sid }) {
            attachTab(tab)
        } else {
            let label = activeTabLabel == "Shell" ? nil : activeTabLabel
            connectNewTab(label: label, persistent: activeTabPersistent)
        }
    }

    /// Detaches on sheet dismissal without sending `PtyFrame::Close` so host tabs stay alive.
    func dismissCleanup() {
        isDismissed = true
        _ = sessionFence.advance()
        tabsLoadFence.invalidatePending()
        tabsLoadFence.isLoading = false
        isLoadingTabs = false
        teardownClient(sendExplicitClose: false)
        if !connectionState.isInsecureTransport {
            connectionState = .idle
        }
    }

    func disconnectAndClear() {
        clearSessionState(sendExplicitClose: true)
    }

    private func clearSessionState(sendExplicitClose: Bool) {
        _ = sessionFence.advance()
        teardownClient(sendExplicitClose: sendExplicitClose)
        activeTabId = nil
        activeTabPersistent = true
        foregroundProcess = nil
        programStatus = nil
        statusDetail = nil
        connectionState = .idle
        snapshot = nil
    }

    private func teardownClient(sendExplicitClose: Bool) {
        connectTask?.cancel()
        connectTask = nil
        if sendExplicitClose {
            client?.disconnect()
        } else {
            client?.detach()
        }
        client = nil
        eventBridge = nil
    }

    private func startConnection(
        label: String?,
        persistent: Bool,
        resumeSessionId: String?,
        cwd: String
    ) {
        guard !isDismissed else { return }
        switch PrivateShellSecurity.resolveSecurePtyUrl(from: hostBaseUrl) {
        case .rejected(let reason):
            clearSessionState(sendExplicitClose: false)
            errorMessage = reason
            connectionState = .insecureTransport(reason)
            return
        case .valid(let ptyUrl):
            // Detach previous client cleanly without killing host shell tabs.
            teardownClient(sendExplicitClose: false)

            let gen = sessionFence.advance()
            errorMessage = nil
            snapshot = nil
            foregroundProcess = nil
            programStatus = nil
            statusDetail = nil
            activeTabId = resumeSessionId
            activeTabLabel = label ?? "Shell"
            activeTabPersistent = persistent
            connectionState = .connecting

            let wsUrl = hostBaseUrl
            let token = hostToken
            let deps = dependencies

            connectTask = Task { @MainActor [weak self] in
                guard let self else { return }
                var resolvedSessionId: String?
                var resolvedResumeToken: String?
                var resolvedLabel = label
                var resolvedPersistent = persistent
                var resolvedCwd = cwd

                if let sid = resumeSessionId {
                    let handoff = await Task.detached {
                        deps.requestHandoff(wsUrl, token, sid)
                    }.value
                    guard !Task.isCancelled, !self.isDismissed, self.sessionFence.isCurrent(gen) else {
                        return
                    }
                    guard let handoff else {
                        self.errorMessage = "Shell tab is no longer available."
                        self.connectionState = .failed("Shell tab is no longer available.")
                        await self.refreshTabs()
                        return
                    }
                    resolvedSessionId = handoff.sessionId
                    resolvedResumeToken = handoff.resumeToken
                    if !handoff.label.isEmpty {
                        resolvedLabel = handoff.label
                    }
                    resolvedPersistent = handoff.persistent
                    if !handoff.cwd.isEmpty {
                        resolvedCwd = handoff.cwd
                    }
                    self.activeTabId = handoff.sessionId
                    self.activeTabLabel = resolvedLabel ?? "Shell"
                    self.activeTabPersistent = handoff.persistent
                }

                guard !Task.isCancelled, !self.isDismissed, self.sessionFence.isCurrent(gen) else {
                    return
                }

                let bridge = PtyEventBridge(generation: gen, controller: self)
                let ptyClient = deps.makeClient(
                    ptyUrl,
                    token,
                    self.cols,
                    self.rows,
                    resolvedCwd,
                    bridge
                )
                self.eventBridge = bridge
                self.client = ptyClient

                do {
                    try await ptyClient.connectTab(
                        label: resolvedLabel,
                        persistent: resolvedPersistent,
                        resumeSessionId: resolvedSessionId,
                        resumeToken: resolvedResumeToken
                    )
                } catch {
                    guard !Task.isCancelled, !self.isDismissed, self.sessionFence.isCurrent(gen) else {
                        return
                    }
                    self.client = nil
                    self.eventBridge = nil
                    self.handleError(
                        generation: gen,
                        message: RedstartErrorFormatter.describe(error)
                    )
                }
            }
        }
    }

    // MARK: - Fenced Listener Handlers

    fileprivate func handleConnected(generation: UInt64, shell: String, cwd: String, fingerprint: String) {
        guard sessionFence.isCurrent(generation) else { return }
        connectionState = .connected(shell: shell, cwd: cwd, fingerprint: fingerprint)
        errorMessage = nil
        if let snap = client?.snapshot() {
            snapshot = snap
        }
    }

    fileprivate func handleTabAttached(
        generation: UInt64,
        sessionId: String,
        label: String,
        persistent: Bool
    ) {
        guard sessionFence.isCurrent(generation) else { return }
        activeTabId = sessionId
        activeTabLabel = label.isEmpty ? "Shell" : label
        activeTabPersistent = persistent
        Task { [weak self] in await self?.refreshTabs() }
    }

    fileprivate func handleReconnecting(generation: UInt64, attempt: UInt32, reason: String) {
        guard sessionFence.isCurrent(generation) else { return }
        connectionState = .reconnecting(attempt: attempt, reason: reason)
    }

    fileprivate func handleScreenUpdated(generation: UInt64, snapshot newSnapshot: PtyScreenSnapshot) {
        guard sessionFence.isCurrent(generation) else { return }
        snapshot = newSnapshot
    }

    fileprivate func handleForegroundProcess(generation: UInt64, process: String?) {
        guard sessionFence.isCurrent(generation) else { return }
        foregroundProcess = process
    }

    fileprivate func handleProgramStatus(generation: UInt64, status: String?, detail: String?) {
        guard sessionFence.isCurrent(generation) else { return }
        programStatus = status
        statusDetail = detail
    }

    fileprivate func handleExited(generation: UInt64, exitCode: Int32) {
        guard sessionFence.isCurrent(generation) else { return }
        connectionState = .exited(exitCode: exitCode)
        Task { [weak self] in await self?.refreshTabs() }
    }

    fileprivate func handleError(generation: UInt64, message: String) {
        guard sessionFence.isCurrent(generation) else { return }
        client = nil
        eventBridge = nil
        errorMessage = message
        connectionState = .failed(message)
    }

    fileprivate func handleClosed(generation: UInt64) {
        guard sessionFence.isCurrent(generation) else { return }
        client = nil
        eventBridge = nil
        if case .exited = connectionState { return }
        if case .failed = connectionState { return }
        connectionState = .idle
    }
}
