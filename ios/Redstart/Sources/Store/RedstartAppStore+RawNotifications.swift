import Foundation
import RedstartCore
import UIKit
import UniformTypeIdentifiers

extension RedstartAppStore {
    // MARK: - Composer Attachments

    @discardableResult
    func addComposerAttachment(_ attachment: PendingComposerAttachment) -> String? {
        if pendingAttachments.count >= AttachmentEncoder.maxAttachmentsPerPrompt {
            let err = AttachmentEncodeError.limitReached(AttachmentEncoder.maxAttachmentsPerPrompt).message
            errorNotice = err
            return err
        }
        pendingAttachments.append(attachment)
        return nil
    }

    func removeComposerAttachment(id: UUID) {
        pendingAttachments.removeAll { $0.id == id }
    }

    // MARK: - Notification Center Routing

    func installNotifications() {
        notificationManager.install { [weak self] route in
            self?.handleNotificationRoute(route)
        }
    }

    func handleNotificationRoute(_ route: NotificationRoute) {
        switch route {
        case .openSession(let sessionId, let agentId, let hostId):
            showHostSetupSheet = false
            showNewSessionSheet = false
            showQRScannerSheet = false
            pendingWorkspacePreview = nil
            activeUtilitySheet = nil
            queuedUtilitySheet = nil

            let trimmedAgent = agentId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let normalizedAgent: String? = trimmedAgent.isEmpty ? nil : trimmedAgent
            let trimmedHostId = hostId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""

            let targetHost: SavedHostProfile?
            if !trimmedHostId.isEmpty {
                targetHost = savedHosts.first {
                    $0.id == trimmedHostId || $0.serverHostId == trimmedHostId
                }
                if targetHost == nil {
                    errorNotice = "Saved host for this notification is no longer configured."
                    return
                }
            } else {
                targetHost = activeHost
            }

            guard let host = targetHost else { return }
            let switchingHost = (host.id != activeHostId)
            if switchingHost
                || client == nil
                || !isConnected
                || (normalizedAgent != nil && normalizedAgent != activeAgentId)
            {
                connect(
                    to: host,
                    agentId: normalizedAgent ?? host.lastAgentId,
                    preferredSessionId: sessionId
                )
                return
            }

            _ = jumpToFleetOrLocalSession(
                hostId: host.id,
                hostName: host.name,
                hostWsUrl: host.baseUrl,
                agentId: normalizedAgent,
                sessionId: sessionId,
                cwd: nil,
                isSelf: true
            )
        case .openAttentionInbox:
            preferredAttentionScope = fleetBadges.hasRemoteOnlyAttention ? .all : .local
            presentUtilitySheetFromNotification(.attention)
        case .openVirtualBrowser:
            presentUtilitySheetFromNotification(.virtualBrowser)
        case .openPrivateShell:
            presentUtilitySheetFromNotification(.privateShell)
        }
    }

    private func presentUtilitySheetFromNotification(_ target: ActiveUtilitySheet) {
        if hasBlockingModalSheet {
            queuedUtilitySheet = target
            showHostSetupSheet = false
            showNewSessionSheet = false
            showQRScannerSheet = false
            pendingWorkspacePreview = nil
        } else {
            queuedUtilitySheet = nil
            activeUtilitySheet = target
        }
    }

    // MARK: - Raw JSON-RPC Notification Classification (`redstart/phone_action`, etc.)

    func handleRawNotification(_ rawJson: String, epoch: UInt64) {
        guard connectionEpoch == epoch else { return }
        switch coreClassifyRawNotification(rawJson: rawJson) {
        case .attentionChanged:
            Task { [weak self] in
                guard let self, self.connectionEpoch == epoch else { return }
                await self.refreshFleetBadges()
            }

        case .refreshSessions, .sessionCatalogChanged:
            Task { [weak self] in
                guard let self, self.connectionEpoch == epoch else { return }
                await self.refreshUnifiedSessions()
            }

        case .notify(let title, let body, let sessionId, let rawAgentId):
            let cleanTitle = title.isEmpty ? "Redstart" : title
            let route: NotificationRoute = {
                if let sessionId, !sessionId.isEmpty {
                    let agent = rawAgentId.trimmingCharacters(in: .whitespacesAndNewlines)
                    return .openSession(
                        sessionId: sessionId,
                        agentId: agent.isEmpty ? nil : agent,
                        hostId: activeHost?.id ?? activeHostId
                    )
                }
                return .openAttentionInbox
            }()
            notificationManager.postAlert(
                identifier: "notify:\(sessionId ?? "global"):\(Int(Date().timeIntervalSince1970))",
                title: cleanTitle,
                body: body,
                route: route
            )
            phoneActionBanner = PhoneActionBanner(
                title: cleanTitle,
                subtitle: body,
                actionLabel: nil,
                kind: .none
            )

        case .virtualDisplayTakeover(_, let title, let body):
            let cleanTitle = title.isEmpty ? "Virtual Browser Takeover Requested" : title
            notificationManager.postAlert(
                identifier: "vdisplay-takeover:\(Int(Date().timeIntervalSince1970))",
                title: cleanTitle,
                body: body,
                route: .openVirtualBrowser
            )
            phoneActionBanner = PhoneActionBanner(
                title: cleanTitle,
                subtitle: body,
                actionLabel: "Open Browser",
                kind: .openVirtualBrowser
            )

        case .ptyTabsChanged(let sessionId, _, let status, let detail, let label, let needsAttention):
            guard needsAttention else { return }
            let tabName = (label?.isEmpty == false ? label : nil) ?? "Private Shell"
            let body = detail ?? status ?? "Terminal requires attention."
            notificationManager.postAlert(
                identifier: "pty:\(sessionId)",
                title: tabName,
                body: body,
                route: .openPrivateShell
            )

        case .suggestTerminalCommand(_, let reason, _, let sessionId):
            guard PhoneBridgeParser.matchesActiveSession(
                actionSessionId: sessionId,
                activeSessionId: activeSessionId
            ) else { return }
            guard let rawCommand = PhoneBridgeParser.extractRawSuggestedCommand(fromRawNotificationJson: rawJson),
                  let safeCmd = PanelActionFeedback.validateSuggestedCommand(rawCommand).validated
            else {
                return
            }
            let cleanReason = reason?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            phoneActionBanner = PhoneActionBanner(
                title: "Suggested Terminal Command",
                subtitle: cleanReason.isEmpty ? safeCmd : "\(cleanReason) — \(safeCmd)",
                actionLabel: "Copy Cmd",
                kind: .openPrivateShell(suggestedCommand: safeCmd)
            )

        case .steerFailed(let sessionId, let error):
            guard sessionId == activeSessionId else { return }
            errorNotice = error

        case .turnFinished(let sessionId, _):
            let trimmedSid = sessionId.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmedSid.isEmpty else { return }
            if trimmedSid == activeSessionId {
                isGenerating = false
                TimelineMutationReducer.finishStreamingItems(&timeline)
                handsFreeCoordinator.onTurnFinished()
                let myMutationGen = timelineMutationGen
                Task { [weak self] in
                    guard let self, self.connectionEpoch == epoch else { return }
                    await self.silentRefreshActiveSession(
                        sessionId: trimmedSid,
                        expectedMutationGen: myMutationGen
                    )
                    guard self.connectionEpoch == epoch else { return }
                    await self.refreshUnifiedSessions()
                }
            } else {
                Task { [weak self] in
                    guard let self, self.connectionEpoch == epoch else { return }
                    await self.refreshUnifiedSessions()
                }
            }

        case .queuedDispatched(let sessionId, let body, let attachmentsJson):
            let trimmedSid = sessionId.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmedSid.isEmpty, trimmedSid == activeSessionId else { return }
            if let displayText = TimelineMutationReducer.queuedDispatchedDisplayText(
                body: body,
                attachmentsJson: attachmentsJson
            ) {
                TimelineMutationReducer.finishStreamingItems(&timeline)
                TimelineMutationReducer.appendQueuedDispatchedUserMessage(&timeline, text: displayText)
                planSteps = []
                isGenerating = true
                timelineMutationGen &+= 1
            }
            refreshPromptQueue(sessionId: trimmedSid, epoch: epoch)

        case .refreshQueue(let sessionId):
            let trimmedSid = sessionId.trimmingCharacters(in: .whitespacesAndNewlines)
            guard let activeSid = activeSessionId, !activeSid.isEmpty else { return }
            if trimmedSid.isEmpty || trimmedSid == activeSid {
                refreshPromptQueue(sessionId: activeSid, epoch: epoch)
            }

        case .phoneBridge(let rawParamsJson):
            handlePhoneBridgePayload(rawParamsJson)

        case .interactiveResolved, .turnTelemetry, .activeTurnsChanged,
             .refreshSchedules, .refreshState,
             .panelsChanged, .virtualDisplayChanged, .ignored:
            break
        }
    }

    func refreshPromptQueue(sessionId: String, epoch: UInt64) {
        guard let host = activeHost,
              connectionEpoch == epoch,
              activeSessionId == sessionId
        else {
            return
        }
        let hostId = host.id
        let mySelectGen = sessionSelectGen
        promptQueueGen &+= 1
        let myQueueGen = promptQueueGen
        let wsUrl = host.baseUrl
        let token = activeToken
        Task { [weak self] in
            let queue = await Task.detached {
                coreFetchPromptQueue(wsUrl: wsUrl, token: token, sessionId: sessionId)
            }.value
            guard let self,
                  self.connectionEpoch == epoch,
                  self.sessionSelectGen == mySelectGen,
                  self.promptQueueGen == myQueueGen,
                  self.activeHostId == hostId,
                  self.activeSessionId == sessionId,
                  let queue
            else {
                return
            }
            self.queuedPrompts = queue
        }
    }

    func handlePhoneBridgePayload(_ rawParamsJson: String) {
        switch PhoneBridgeParser.parse(rawParamsJson: rawParamsJson) {
        case .speak(let text, let sessionId):
            guard PhoneBridgeParser.matchesActiveSession(
                actionSessionId: sessionId,
                activeSessionId: activeSessionId
            ) else { return }
            if spokenRepliesEnabled {
                if isHandsFreeMode {
                    handsFreeCoordinator.onPhoneBridgeSpeak(text)
                } else {
                    voiceController.speakText(text)
                }
            }
            phoneActionBanner = PhoneActionBanner(
                title: "Agent Message",
                subtitle: text,
                actionLabel: nil,
                kind: .none
            )

        case .copyClipboard(let text, let label, let sensitive, let sessionId):
            guard PhoneBridgeParser.matchesActiveSession(
                actionSessionId: sessionId,
                activeSessionId: activeSessionId
            ) else { return }
            phoneActionBanner = PhoneActionBanner(
                title: label ?? "Copy to Clipboard",
                subtitle: sensitive ? "•••••••••••• (sensitive)" : text,
                actionLabel: "Copy",
                kind: .copyText(text, sensitive: sensitive)
            )

        case .openUrl(let url, let label, let sessionId):
            guard PhoneBridgeParser.matchesActiveSession(
                actionSessionId: sessionId,
                activeSessionId: activeSessionId
            ) else { return }
            phoneActionBanner = PhoneActionBanner(
                title: label ?? "Open Link",
                subtitle: url,
                actionLabel: "Open…",
                kind: .openSafeUrl(url)
            )

        case .sharedFile(let path, let title, let cwd, let sessionId):
            guard PhoneBridgeParser.matchesActiveSession(
                actionSessionId: sessionId,
                activeSessionId: activeSessionId
            ) else { return }
            phoneActionBanner = PhoneActionBanner(
                title: title ?? "Shared Workspace File",
                subtitle: path,
                actionLabel: "Preview",
                kind: .previewWorkspaceFile(path: path, cwd: cwd)
            )

        case .ignored:
            break
        }
    }

    func executePhoneActionBanner(_ banner: PhoneActionBanner) {
        phoneActionBanner = nil
        switch banner.kind {
        case .openVirtualBrowser:
            activeUtilitySheet = .virtualBrowser
        case .copyText(let text, let sensitive):
            if sensitive {
                UIPasteboard.general.setItems(
                    [[UTType.plainText.identifier: text]],
                    options: [.localOnly: true]
                )
            } else {
                UIPasteboard.general.string = text
            }
        case .openSafeUrl(let url):
            if isSafeWebLinkUrl(url: url) {
                pendingExternalUrl = url
            }
        case .openPrivateShell(let cmd):
            UIPasteboard.general.string = cmd
            activeUtilitySheet = .privateShell
        case .previewWorkspaceFile(let path, let cwd):
            pendingWorkspacePreview = PendingWorkspacePreview(target: .file(path: path), cwd: cwd)
        case .none:
            break
        }
    }
}
