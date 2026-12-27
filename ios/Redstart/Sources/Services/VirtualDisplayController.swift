import CoreGraphics
import Foundation
import Observation
import RedstartCore
import UIKit

/// Bridges `RedstartVirtualDisplayClient` UniFFI callbacks onto `@MainActor` with generation fencing.
private final class VirtualDisplayEventBridge: VirtualDisplayEventListener, @unchecked Sendable {
    private let generation: UInt64
    private weak var controller: VirtualDisplayController?

    init(generation: UInt64, controller: VirtualDisplayController) {
        self.generation = generation
        self.controller = controller
    }

    func onConnected(fingerprint: String, summary: CoreVirtualDisplaySummary) {
        let gen = generation
        Task { @MainActor [weak controller] in
            controller?.handleConnected(generation: gen, fingerprint: fingerprint, summary: summary)
        }
    }

    func onFrame(width: UInt16, height: UInt16, seq: UInt32, mimeType: String, imageBytes: Data) {
        let gen = generation
        // Decode UIImage off the main actor so high-FPS JPEG frames never stall UI gestures.
        guard let decoded = UIImage(data: imageBytes) else { return }
        Task { @MainActor [weak controller] in
            controller?.handleFrame(
                generation: gen,
                width: Int(width),
                height: Int(height),
                seq: seq,
                image: decoded
            )
        }
    }

    func onStateChanged(summary: CoreVirtualDisplaySummary) {
        let gen = generation
        Task { @MainActor [weak controller] in
            controller?.handleStateChanged(generation: gen, summary: summary)
        }
    }

    func onReticle(reticle: CoreDisplayReticle) {
        let gen = generation
        Task { @MainActor [weak controller] in
            controller?.handleReticle(generation: gen, reticle: reticle)
        }
    }

    func onError(message: String) {
        let gen = generation
        Task { @MainActor [weak controller] in
            controller?.handleError(generation: gen, message: message)
        }
    }

    func onClosed(reason: String) {
        let gen = generation
        Task { @MainActor [weak controller] in
            controller?.handleClosed(generation: gen, reason: reason)
        }
    }
}

/// `@MainActor` controller managing sandboxed E2EE Virtual Browser sessions and frame rendering.
@MainActor
@Observable
final class VirtualDisplayController {
    var isLoading: Bool = false
    var browserAvailable: Bool = true
    var computerUseEnabled: Bool = false
    var sessions: [CoreVirtualDisplaySummary] = []
    var activeSummary: CoreVirtualDisplaySummary?
    var fingerprint: String?
    var frameImage: UIImage?
    var frameWidth: Int = 1280
    var frameHeight: Int = 800
    var reticle: CoreDisplayReticle?
    var errorMessage: String?

    @ObservationIgnored private let dependencies: VirtualDisplayDependencies
    @ObservationIgnored private var client: (any RedstartVirtualDisplayClientProtocol)?
    @ObservationIgnored private var eventBridge: VirtualDisplayEventBridge?
    @ObservationIgnored private var connectTask: Task<Void, Never>?
    @ObservationIgnored private var reticleTask: Task<Void, Never>?
    @ObservationIgnored private var sessionFence = VirtualDisplaySessionFence()
    @ObservationIgnored private var listLoadFence = SheetLoadFence(isLoading: false)
    @ObservationIgnored private var mutationSeq: UInt64 = 0
    @ObservationIgnored private var isMutating: Bool = false
    @ObservationIgnored private var lastFrameSeq: UInt32 = 0
    @ObservationIgnored private var hostBaseUrl: String = ""
    @ObservationIgnored private var hostToken: String?
    @ObservationIgnored private var isDismissed: Bool = false

    init(dependencies: VirtualDisplayDependencies = VirtualDisplayDependencies()) {
        self.dependencies = dependencies
    }

    var isHumanControl: Bool {
        activeSummary?.controlMode == VirtualDisplayControlMode.humanControl.rawValue
    }

    private func syncLoadingState() {
        isLoading = listLoadFence.isLoading || isMutating
    }

    func bootstrap(baseUrl: String, token: String?) async {
        isDismissed = false
        if baseUrl != hostBaseUrl || token != hostToken {
            listLoadFence.invalidatePending()
            listLoadFence.isLoading = false
            mutationSeq &+= 1
            isMutating = false
            syncLoadingState()
            disconnectStreamOnly()
            sessions = []
            activeSummary = nil
            errorMessage = nil
        }
        hostBaseUrl = baseUrl
        hostToken = token
        await refreshSessions(autoAttach: true)
    }

    func refreshSessions(autoAttach: Bool = false) async {
        guard !hostBaseUrl.isEmpty, !isDismissed else { return }
        let seq = listLoadFence.beginLoad()
        syncLoadingState()
        let wsUrl = hostBaseUrl
        let token = hostToken
        let fetchDisplays = dependencies.fetchDisplays
        let fetched = await Task.detached {
            fetchDisplays(wsUrl, token)
        }.value

        guard !Task.isCancelled, !isDismissed else {
            listLoadFence.abortIfCurrent(seq: seq)
            syncLoadingState()
            return
        }
        guard listLoadFence.finishIfCurrent(seq: seq) else { return }
        syncLoadingState()

        guard let fetched else {
            errorMessage = "Unable to load Virtual Browser sessions."
            return
        }
        browserAvailable = fetched.browserAvailable
        computerUseEnabled = fetched.computerUseEnabled
        sessions = fetched.sessions
        errorMessage = nil

        if let currentId = activeSummary?.id, client != nil {
            if let updated = fetched.sessions.first(where: { $0.id == currentId }) {
                activeSummary = updated
            } else {
                disconnectStreamOnly()
                activeSummary = nil
            }
        } else {
            activeSummary = nil
        }
        if autoAttach, !isMutating, activeSummary == nil, let first = fetched.sessions.first {
            attach(summary: first)
        }
    }

    func createAndConnect(initialUrl: String? = nil) async {
        guard !hostBaseUrl.isEmpty, !isDismissed else { return }
        let validatedUrl: String?
        if let raw = initialUrl?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty {
            guard let normalized = VirtualDisplayMath.normalizeUserUrl(raw) else {
                errorMessage = "Only http://, https://, or about:blank URLs are allowed."
                return
            }
            validatedUrl = normalized
        } else {
            validatedUrl = nil
        }

        mutationSeq &+= 1
        let myMutSeq = mutationSeq
        let startGen = sessionFence.generation
        isMutating = true
        syncLoadingState()
        errorMessage = nil
        let wsUrl = hostBaseUrl
        let token = hostToken
        let createDisplay = dependencies.createDisplay
        let created = await Task.detached {
            createDisplay(wsUrl, token, validatedUrl, 1280, 800)
        }.value

        guard !Task.isCancelled, !isDismissed, hostBaseUrl == wsUrl, mutationSeq == myMutSeq else {
            if mutationSeq == myMutSeq {
                isMutating = false
                syncLoadingState()
            }
            return
        }
        isMutating = false
        syncLoadingState()

        guard let created else {
            errorMessage = "Failed to launch sandboxed Virtual Browser on host."
            return
        }
        if !sessions.contains(where: { $0.id == created.id }) {
            sessions.insert(created, at: 0)
        }
        guard sessionFence.isCurrent(startGen) else { return }
        attach(summary: created)
    }

    func attach(summary: CoreVirtualDisplaySummary) {
        guard !isDismissed else { return }
        guard let vdisplayWsUrl = dependencies.deriveWsUrl(hostBaseUrl) else {
            disconnectStreamOnly()
            activeSummary = nil
            errorMessage = "Unable to derive Virtual Browser WebSocket URL."
            return
        }
        disconnectStreamOnly()

        let gen = sessionFence.advance()
        activeSummary = summary
        frameWidth = max(1, Int(summary.width))
        frameHeight = max(1, Int(summary.height))
        lastFrameSeq = 0
        errorMessage = nil

        let bridge = VirtualDisplayEventBridge(generation: gen, controller: self)
        let vdClient = dependencies.makeClient(vdisplayWsUrl, hostToken, bridge)
        eventBridge = bridge
        client = vdClient

        let displayId = summary.id
        connectTask = Task { [weak self] in
            do {
                try await vdClient.connect(displayId: displayId, maxFps: 10, quality: 72)
            } catch {
                guard !Task.isCancelled else { return }
                await MainActor.run { [weak self] in
                    guard let self, !self.isDismissed else { return }
                    self.handleConnectFailed(
                        generation: gen,
                        message: RedstartErrorFormatter.describe(error)
                    )
                }
            }
        }
    }

    func closeActiveSession() async {
        guard let summary = activeSummary else { return }
        let displayId = summary.id
        let wsUrl = hostBaseUrl
        let token = hostToken
        let closeDisplay = dependencies.closeDisplay
        mutationSeq &+= 1
        let myMutSeq = mutationSeq
        isMutating = true
        syncLoadingState()

        _ = client?.closeRemote(reason: "Closed by user on iOS")
        disconnectStreamOnly()
        activeSummary = nil
        sessions.removeAll { $0.id == displayId }

        _ = await Task.detached {
            closeDisplay(wsUrl, token, displayId)
        }.value

        guard !Task.isCancelled, !isDismissed, hostBaseUrl == wsUrl, mutationSeq == myMutSeq else {
            if mutationSeq == myMutSeq {
                isMutating = false
                syncLoadingState()
            }
            return
        }
        isMutating = false
        syncLoadingState()
        await refreshSessions(autoAttach: false)
    }

    func setControlMode(_ mode: VirtualDisplayControlMode) {
        guard let client else { return }
        if !client.setControlMode(mode: mode.rawValue) {
            errorMessage = "Unable to switch control mode while disconnected."
        }
    }

    func navigate(rawUrl: String) {
        guard let normalized = VirtualDisplayMath.normalizeUserUrl(rawUrl) else {
            errorMessage = "Blocked URL: only http://, https://, and about:blank are allowed."
            return
        }
        guard let client else { return }
        errorMessage = nil
        if !isHumanControl {
            _ = client.setControlMode(mode: VirtualDisplayControlMode.humanControl.rawValue)
        }
        _ = client.navigate(url: normalized)
    }

    func history(_ direction: String) {
        guard let client else { return }
        if !isHumanControl {
            _ = client.setControlMode(mode: VirtualDisplayControlMode.humanControl.rawValue)
        }
        _ = client.history(direction: direction)
    }

    func tapAt(point: CGPoint, in boxSize: CGSize) {
        guard isHumanControl, let client else { return }
        let coords = VirtualDisplayMath.mapTouchToViewport(
            touch: point,
            boxSize: boxSize,
            viewportWidth: frameWidth,
            viewportHeight: frameHeight
        )
        _ = client.sendPointer(action: "click", x: coords.x, y: coords.y, button: "left")
    }

    func scrollAt(point: CGPoint, in boxSize: CGSize, deltaX: Double, deltaY: Double) {
        guard isHumanControl, let client else { return }
        let coords = VirtualDisplayMath.mapTouchToViewport(
            touch: point,
            boxSize: boxSize,
            viewportWidth: frameWidth,
            viewportHeight: frameHeight
        )
        _ = client.sendWheel(x: coords.x, y: coords.y, deltaX: deltaX, deltaY: deltaY)
    }

    func sendText(_ text: String) {
        guard isHumanControl, !text.isEmpty, let client else { return }
        _ = client.sendText(text: text)
    }

    func sendKey(_ keyName: String) {
        guard isHumanControl, let client else { return }
        _ = client.sendKey(key: keyName, down: true, shift: false, ctrl: false, alt: false, meta: false)
        _ = client.sendKey(key: keyName, down: false, shift: false, ctrl: false, alt: false, meta: false)
    }

    func dismissCleanup() {
        isDismissed = true
        listLoadFence.invalidatePending()
        listLoadFence.isLoading = false
        mutationSeq &+= 1
        isMutating = false
        syncLoadingState()
        disconnectStreamOnly()
        activeSummary = nil
    }

    private func disconnectStreamOnly() {
        _ = sessionFence.advance()
        connectTask?.cancel()
        connectTask = nil
        reticleTask?.cancel()
        reticleTask = nil
        client?.disconnect()
        client = nil
        eventBridge = nil
        fingerprint = nil
        frameImage = nil
        reticle = nil
    }

    // MARK: - Fenced Listener Handlers

    fileprivate func handleConnected(
        generation: UInt64,
        fingerprint newFingerprint: String,
        summary: CoreVirtualDisplaySummary
    ) {
        guard sessionFence.isCurrent(generation) else { return }
        fingerprint = newFingerprint
        activeSummary = summary
        frameWidth = max(1, Int(summary.width))
        frameHeight = max(1, Int(summary.height))
        errorMessage = nil
    }

    fileprivate func handleFrame(
        generation: UInt64,
        width: Int,
        height: Int,
        seq: UInt32,
        image: UIImage
    ) {
        guard sessionFence.isCurrent(generation) else { return }
        if seq != 0 && seq < lastFrameSeq {
            return
        }
        lastFrameSeq = seq
        frameWidth = max(1, width)
        frameHeight = max(1, height)
        frameImage = image
    }

    fileprivate func handleStateChanged(generation: UInt64, summary: CoreVirtualDisplaySummary) {
        guard sessionFence.isCurrent(generation) else { return }
        activeSummary = summary
        if let idx = sessions.firstIndex(where: { $0.id == summary.id }) {
            sessions[idx] = summary
        }
    }

    fileprivate func handleReticle(generation: UInt64, reticle newReticle: CoreDisplayReticle) {
        guard sessionFence.isCurrent(generation) else { return }
        reticle = newReticle
        reticleTask?.cancel()
        let durationMs = max(250, min(Int(newReticle.expiresMs), 4000))
        reticleTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(durationMs))
            guard !Task.isCancelled else { return }
            await MainActor.run { [weak self] in
                guard let self, self.sessionFence.isCurrent(generation) else { return }
                self.reticle = nil
            }
        }
    }

    private func handleConnectFailed(generation: UInt64, message: String) {
        guard sessionFence.isCurrent(generation) else { return }
        disconnectStreamOnly()
        activeSummary = nil
        errorMessage = message
    }

    fileprivate func handleError(generation: UInt64, message: String) {
        guard sessionFence.isCurrent(generation) else { return }
        errorMessage = message
    }

    fileprivate func handleClosed(generation: UInt64, reason: String) {
        guard sessionFence.isCurrent(generation) else { return }
        disconnectStreamOnly()
        activeSummary = nil
        if !reason.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            errorMessage = reason
        }
    }
}
