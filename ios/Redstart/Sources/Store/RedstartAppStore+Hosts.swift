import Foundation
import RedstartCore

extension RedstartAppStore {
    // MARK: - Startup, Deep Links & Host Management

    func bootstrapIfNeeded() {
        guard client == nil, let host = activeHost else { return }
        connect(
            to: host,
            agentId: activeAgentId ?? host.lastAgentId,
            preferredSessionId: activeSessionId ?? host.lastSessionId
        )
    }

    /// Stages an external `redstart://` deep link for explicit user confirmation rather than
    /// immediately mutating saved hosts or opening a network connection.
    ///
    /// If a modal sheet is currently presented on `RootNavigationView`, dismisses the sheet(s)
    /// first and queues the request so `promoteQueuedPairingIfReady()` presents the alert once
    /// UIKit finishes sheet dismissal (preventing UIKit from silently dropping the alert).
    @discardableResult
    func handleIncomingUrl(_ url: URL) -> Bool {
        guard url.scheme?.lowercased() == "redstart" else { return false }
        guard let req = profileStore.buildExternalPairingRequest(url.absoluteString) else {
            errorNotice = "Invalid or insecure Redstart pairing URI."
            return false
        }
        if hasPresentedSheet {
            pendingPairingConfirmation = nil
            queuedPairingConfirmation = req
            queuedUtilitySheet = nil
            showHostSetupSheet = false
            showNewSessionSheet = false
            showQRScannerSheet = false
            pendingWorkspacePreview = nil
            activeUtilitySheet = nil
        } else {
            queuedPairingConfirmation = nil
            pendingPairingConfirmation = req
        }
        return true
    }

    /// Promotes a queued external deep-link confirmation or notification-routed utility sheet once
    /// blocking modal sheets have finished dismissing.
    func promoteQueuedPairingIfReady() {
        if !hasPresentedSheet,
           pendingPairingConfirmation == nil,
           let queued = queuedPairingConfirmation
        {
            queuedPairingConfirmation = nil
            pendingPairingConfirmation = queued
            return
        }
        if !hasBlockingModalSheet,
           pendingPairingConfirmation == nil,
           let queuedSheet = queuedUtilitySheet
        {
            queuedUtilitySheet = nil
            activeUtilitySheet = queuedSheet
        }
    }

    func confirmPendingPairing() {
        guard let req = pendingPairingConfirmation else { return }
        pendingPairingConfirmation = nil
        switch profileStore.upsertHostValidated(
            serverHostId: req.serverHostId,
            name: req.name,
            rawUrl: req.url,
            token: req.token,
            keepExistingTokenIfEmpty: req.token == nil,
            defaultCwd: req.cwd
        ) {
        case .success(let host):
            invalidateDiagramCache()
            reloadHostsFromStore(selectId: host.id)
            showHostSetupSheet = false
            showQRScannerSheet = false
            connect(to: host, agentId: host.lastAgentId, preferredSessionId: host.lastSessionId)
        case .failure(let error):
            errorNotice = error.localizedDescription
        }
    }

    func dismissPendingPairing() {
        pendingPairingConfirmation = nil
    }

    /// Applies an explicitly user-initiated pairing URI (QR camera scan or manual paste).
    @discardableResult
    func applyPairingUriString(_ raw: String, dismissSheets: Bool = true) -> Bool {
        guard let host = profileStore.applyPairingUri(raw) else {
            errorNotice = "Invalid or insecure Redstart pairing URI."
            return false
        }
        invalidateDiagramCache()
        reloadHostsFromStore(selectId: host.id)
        if dismissSheets {
            showHostSetupSheet = false
            showQRScannerSheet = false
        }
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

    /// Saves or updates a host profile; returns a validation error message on failure, or `nil` on success.
    @discardableResult
    func saveHost(
        id: String? = nil,
        name: String,
        rawUrl: String,
        token: String,
        keepExistingTokenIfEmpty: Bool,
        defaultCwd: String,
        connectImmediately: Bool = true
    ) -> String? {
        switch profileStore.upsertHostValidated(
            id: id,
            name: name,
            rawUrl: rawUrl,
            token: token,
            keepExistingTokenIfEmpty: keepExistingTokenIfEmpty,
            defaultCwd: defaultCwd
        ) {
        case .failure(let error):
            let message = error.localizedDescription
            errorNotice = message
            return message
        case .success(let saved):
            invalidateDiagramCache()
            reloadHostsFromStore(selectId: saved.id)
            if connectImmediately {
                connect(to: saved, agentId: saved.lastAgentId, preferredSessionId: saved.lastSessionId)
            }
            return nil
        }
    }

    func deleteHost(id: String) {
        let deletingActive = (activeHostId == id || connectedHostId == id)
        profileStore.deleteHost(id: id)
        invalidateDiagramCache()
        reloadHostsFromStore()
        if deletingActive {
            disconnect(manual: true)
            connectedHostId = nil
            connectedHostKey = nil
            resetHostScopedState(nextSessionId: nil)
            if let next = activeHost {
                connect(to: next, agentId: next.lastAgentId, preferredSessionId: next.lastSessionId)
            }
        }
    }

    /// Clears `HostDiagramRenderer` caches serially and increments `diagramCacheEpoch`
    /// strictly afterward so any `HostDiagramCardView` whose render raced with `clearCache()`
    /// automatically re-runs with the latest host/token state.
    func invalidateDiagramCache() {
        diagramCacheClearGen &+= 1
        let targetGen = diagramCacheClearGen
        let previousTask = diagramCacheClearTask
        let renderer = diagramRenderer
        diagramCacheClearTask = Task { @MainActor [weak self] in
            await previousTask?.value
            await renderer.clearCache()
            guard let self, self.diagramCacheClearGen == targetGen else { return }
            self.diagramCacheClearTask = nil
            self.diagramCacheEpoch &+= 1
        }
    }
}
