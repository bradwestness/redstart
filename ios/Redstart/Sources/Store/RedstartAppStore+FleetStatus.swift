import Foundation
import RedstartCore

extension RedstartAppStore {
    var supportsFleetAgentHub: Bool {
        serverHandshake?.capabilities.contains("fleet_agent_hub") == true
    }

    var supportsFleetCapability: Bool {
        serverHandshake?.capabilities.contains("fleet") == true
    }

    var agentHubSelfIdentity: AgentHubSelfHostIdentity {
        AgentHubSelfHostIdentity(
            activeHostId: activeHost?.id ?? activeHostId,
            activeServerHostId: serverHandshake?.hostId ?? activeHost?.serverHostId,
            activeWsUrl: activeHost?.baseUrl
        )
    }

    // MARK: - Fleet-Aware Topbar Badge Polling

    @discardableResult
    func applyFleetBadgesIfCurrent(
        epoch: UInt64,
        generation: UInt64,
        summary: FleetBadgeSummary
    ) -> Bool {
        guard connectionEpoch == epoch, fleetBadgesGen == generation else { return false }
        fleetBadges = summary
        return true
    }

    func refreshFleetBadges() async {
        guard let host = activeHost, isConnected else { return }
        let myEpoch = connectionEpoch
        fleetBadgesGen &+= 1
        let myGen = fleetBadgesGen
        let wsUrl = host.baseUrl
        let token = activeToken
        let useFleetHub = supportsFleetAgentHub
        let useFleetInbox = supportsFleetCapability

        async let localInboxTask: CoreAttentionInbox? = Task.detached {
            coreFetchAttentionInbox(wsUrl: wsUrl, token: token)
        }.value
        async let fleetInboxTask: CoreFleetInboxResult? = Task.detached {
            guard useFleetInbox else { return nil }
            return coreFetchFleetInbox(wsUrl: wsUrl, token: token)
        }.value
        async let hubTask: CoreAgentHubSnapshot? = Task.detached {
            coreFetchAgentHub(
                wsUrl: wsUrl,
                token: token,
                filter: "active",
                cwd: nil,
                scope: useFleetHub ? "all" : "local"
            )
        }.value

        let (localInbox, fleetInbox, hub) = await (localInboxTask, fleetInboxTask, hubTask)
        guard !Task.isCancelled else { return }
        _ = applyFleetBadgesIfCurrent(
            epoch: myEpoch,
            generation: myGen,
            summary: FleetBadgeSummary.compute(
                localInbox: localInbox,
                fleetInbox: fleetInbox,
                hub: hub
            )
        )
    }

    func openAttentionInbox() {
        preferredAttentionScope = fleetBadges.hasRemoteOnlyAttention ? .all : .local
        activeUtilitySheet = .attention
    }

    // MARK: - Cross-Host Session Jump Helper

    @discardableResult
    func jumpToFleetOrLocalSession(
        hostId: String?,
        hostName: String?,
        hostWsUrl: String?,
        agentId: String?,
        sessionId: String,
        cwd: String?,
        title: String? = nil,
        isSelf: Bool
    ) -> Bool {
        _ = hostName
        activeUtilitySheet = nil
        let trimmedAgent = agentId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let normalizedAgent: String? = trimmedAgent.isEmpty ? nil : trimmedAgent

        if !isSelf {
            switch FleetHostJumpResolver.resolveRemoteTarget(
                savedHosts: savedHosts,
                activeHostId: activeHostId,
                hostId: hostId,
                hostWsUrl: hostWsUrl
            ) {
            case .connectSavedHost(let saved):
                connect(to: saved, agentId: normalizedAgent, preferredSessionId: sessionId)
                return true
            case .rejected(let message):
                errorNotice = message
                return false
            }
        }

        guard let currentHost = activeHost else { return false }
        if let normalizedAgent, normalizedAgent != activeAgentId {
            connect(to: currentHost, agentId: normalizedAgent, preferredSessionId: sessionId)
            return true
        }
        Task { [weak self] in
            await self?.openSession(
                sessionId: sessionId,
                agentId: normalizedAgent ?? self?.activeAgentId,
                cwd: cwd ?? self?.activeCwd ?? ".",
                title: title
            )
        }
        return true
    }

    // MARK: - Attention Inbox Actions

    func respondAttentionPermission(
        hostId: String?,
        isSelf: Bool,
        agentId: String,
        sessionId: String,
        requestIdJson: String,
        optionId: String?,
        cancelled: Bool
    ) async -> String? {
        guard let host = activeHost else { return "No active host." }
        let wsUrl = host.baseUrl
        let token = activeToken

        switch AttentionActionRouter.resolve(hostId: hostId, isSelf: isSelf) {
        case .invalid(let message):
            return message
        case .local:
            let outcome = await Task.detached {
                coreAttentionRespondPermission(
                    wsUrl: wsUrl,
                    token: token,
                    agentId: agentId,
                    sessionId: sessionId,
                    requestIdJson: requestIdJson,
                    optionId: optionId,
                    cancelled: cancelled
                )
            }.value
            await refreshFleetBadges()
            return outcome == .failed ? "Failed to send permission response." : nil
        case .remote(let targetHostId):
            let payload = CoreFleetPermissionPayload(
                hostId: targetHostId,
                agentId: agentId,
                sessionId: sessionId,
                requestIdJson: requestIdJson,
                optionId: optionId,
                cancelled: cancelled
            )
            do {
                try await Task.detached {
                    try coreRespondFleetPermission(wsUrl: wsUrl, token: token, payload: payload)
                }.value
                await refreshFleetBadges()
                return nil
            } catch {
                return RedstartErrorFormatter.describe(error)
            }
        }
    }

    func respondAttentionElicitation(
        hostId: String?,
        isSelf: Bool,
        agentId: String,
        sessionId: String,
        requestIdJson: String,
        action: String
    ) async -> String? {
        guard let host = activeHost else { return "No active host." }
        let wsUrl = host.baseUrl
        let token = activeToken

        switch AttentionActionRouter.resolve(hostId: hostId, isSelf: isSelf) {
        case .invalid(let message):
            return message
        case .local:
            let outcome = await Task.detached {
                coreAttentionRespondElicitation(
                    wsUrl: wsUrl,
                    token: token,
                    agentId: agentId,
                    sessionId: sessionId,
                    requestIdJson: requestIdJson,
                    action: action
                )
            }.value
            await refreshFleetBadges()
            return outcome == .failed ? "Failed to send elicitation response." : nil
        case .remote(let targetHostId):
            do {
                try await Task.detached {
                    try coreRespondFleetElicitation(
                        wsUrl: wsUrl,
                        token: token,
                        hostId: targetHostId,
                        agentId: agentId,
                        sessionId: sessionId,
                        requestIdJson: requestIdJson,
                        action: action
                    )
                }.value
                await refreshFleetBadges()
                return nil
            } catch {
                return RedstartErrorFormatter.describe(error)
            }
        }
    }

    func resolveAttentionInterruptedRun(
        hostId: String?,
        isSelf: Bool,
        runId: String,
        action: String
    ) async -> String? {
        guard let host = activeHost else { return "No active host." }
        let wsUrl = host.baseUrl
        let token = activeToken

        switch AttentionActionRouter.resolve(hostId: hostId, isSelf: isSelf) {
        case .invalid(let message):
            return message
        case .local:
            let outcome = await Task.detached {
                coreAttentionResolveInterruptedRun(
                    wsUrl: wsUrl,
                    token: token,
                    runId: runId,
                    action: action
                )
            }.value
            await refreshFleetBadges()
            return outcome == .failed ? "Failed to resolve interrupted run." : nil
        case .remote(let targetHostId):
            do {
                try await Task.detached {
                    try coreResolveFleetRun(
                        wsUrl: wsUrl,
                        token: token,
                        hostId: targetHostId,
                        runId: runId,
                        action: action
                    )
                }.value
                await refreshFleetBadges()
                return nil
            } catch {
                return RedstartErrorFormatter.describe(error)
            }
        }
    }

    func resolveAttentionParkedWait(
        hostId: String?,
        isSelf: Bool,
        waitId: String,
        request: CoreParkedWaitActionRequest
    ) async -> String? {
        guard let host = activeHost else { return "No active host." }
        let wsUrl = host.baseUrl
        let token = activeToken

        switch AttentionActionRouter.resolve(hostId: hostId, isSelf: isSelf) {
        case .invalid(let message):
            return message
        case .local:
            let outcome = await Task.detached {
                coreAttentionResolveParkedWait(
                    wsUrl: wsUrl,
                    token: token,
                    waitId: waitId,
                    request: request
                )
            }.value
            await refreshFleetBadges()
            return outcome == .failed ? "Failed to resolve parked wait." : nil
        case .remote(let targetHostId):
            do {
                try await Task.detached {
                    try coreResolveFleetWait(
                        wsUrl: wsUrl,
                        token: token,
                        hostId: targetHostId,
                        waitId: waitId,
                        request: request
                    )
                }.value
                await refreshFleetBadges()
                return nil
            } catch {
                return RedstartErrorFormatter.describe(error)
            }
        }
    }

    func markAttentionRead(hostId: String?, isSelf: Bool, sessionId: String?) async -> String? {
        guard let host = activeHost else { return "No active host." }
        let wsUrl = host.baseUrl
        let token = activeToken

        switch AttentionActionRouter.resolve(hostId: hostId, isSelf: isSelf) {
        case .invalid(let message):
            return message
        case .local:
            let ok = await Task.detached {
                if let sessionId {
                    return coreAttentionMarkSessionRead(wsUrl: wsUrl, token: token, sessionId: sessionId)
                }
                return coreAttentionMarkAllRead(wsUrl: wsUrl, token: token)
            }.value
            await refreshFleetBadges()
            return ok ? nil : "Unable to mark read."
        case .remote(let targetHostId):
            do {
                try await Task.detached {
                    try coreMarkFleetRead(wsUrl: wsUrl, token: token, hostId: targetHostId, sessionId: sessionId)
                }.value
                await refreshFleetBadges()
                return nil
            } catch {
                return RedstartErrorFormatter.describe(error)
            }
        }
    }
}
