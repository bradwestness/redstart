import Foundation
import RedstartCore

extension RedstartAppStore {
    // MARK: - Event Dispatch

    func handleEvent(_ event: RedstartEvent, epoch: UInt64) {
        switch event {
        case .connectionChanged(let state):
            if case .disconnected = state,
               case .error = connectionState,
               reconnectScheduledEpoch == epoch {
                // Preserve the preceding `.error` message and avoid duplicate reconnect scheduling.
                return
            }
            connectionState = state
            handsFreeCoordinator.onConnectionChanged()
            if case .disconnected = state, !manualDisconnect {
                scheduleReconnect(reason: "Connection closed", epoch: epoch)
            } else if case .error(let msg) = state, !manualDisconnect {
                scheduleReconnect(reason: msg, epoch: epoch)
            }
        case .agentInitialized(let name, _):
            agentName = name
        case .serverHandshakeUpdated(let handshake):
            let previousCaps = Set(serverHandshake?.capabilities ?? [])
            serverHandshake = handshake
            if let hostId = activeHostId {
                profileStore.updateHostSessionState(
                    hostId: hostId,
                    serverHostId: handshake.hostId,
                    agentId: activeAgentId,
                    sessionId: activeSessionId
                )
                reloadHostsFromStore(selectId: hostId)
            }
            let fleetCaps: Set<String> = ["fleet", "fleet_agent_hub"]
            let gainedFleetCap = !fleetCaps.isDisjoint(with: Set(handshake.capabilities).subtracting(previousCaps))
            if gainedFleetCap && isConnected {
                Task { [weak self] in
                    guard let self, self.connectionEpoch == epoch else { return }
                    await self.refreshFleetBadges()
                }
            }
        case .userTextDelta(let sid, let text):
            guard sid == activeSessionId else { return }
            timelineMutationGen &+= 1
            TimelineMutationReducer.appendUserDelta(&timeline, text: text)
        case .textDelta(let sid, let text):
            guard sid == activeSessionId else { return }
            timelineMutationGen &+= 1
            isGenerating = true
            TimelineMutationReducer.appendAssistantDelta(&timeline, text: text)
            handsFreeCoordinator.onAssistantTextDelta(text)
        case .thoughtDelta(let sid, let text):
            guard sid == activeSessionId else { return }
            timelineMutationGen &+= 1
            isGenerating = true
            TimelineMutationReducer.appendThoughtDelta(&timeline, text: text)
        case .toolCall(let sid, let callId, let title, let kind, let status, let detail):
            guard sid == activeSessionId else { return }
            timelineMutationGen &+= 1
            isGenerating = true
            TimelineMutationReducer.upsertToolCall(
                &timeline,
                toolCallId: callId,
                title: title,
                kind: kind,
                status: status,
                detail: detail
            )
        case .planUpdate(let sid, let steps):
            guard sid == activeSessionId else { return }
            timelineMutationGen &+= 1
            planSteps = steps
        case .availableCommands(let sid, let commands):
            guard sid == activeSessionId || activeSessionId == nil else { return }
            slashCommands = TimelineMutationReducer.normalizeSlashCommands(commands)
        case .configOptionsUpdated(let sid, let options):
            guard sid == nil || sid == activeSessionId else { return }
            configOptions = options
        case .usageUpdated(
            let sid, let used, let max, _, _, _, _, _,
            let costAmount, let costCurrency, _, _, let rateUtil, _
        ):
            guard sid == nil || sid == activeSessionId else { return }
            usageState = SessionUsageState(
                usedTokens: used,
                maxTokens: max,
                costAmount: costAmount,
                costCurrency: costCurrency,
                rateLimitUtilization: rateUtil
            )
        case .sessionInfoUpdated(let sid, let title):
            if sid == activeSessionId {
                activeSessionTitle = title
            }
        case .turnFinished(let sid, _):
            guard sid == activeSessionId else { return }
            isGenerating = false
            TimelineMutationReducer.finishStreamingItems(&timeline)
            handsFreeCoordinator.onTurnFinished()
            Task { [weak self] in
                await self?.refreshUnifiedSessions()
            }
        case .permissionRequest(let reqId, let reqJson, let sid, let title, let opts, let questions):
            guard sid == activeSessionId else { return }
            let item = PendingPermission(
                requestId: reqId,
                requestIdJson: reqJson,
                sessionId: sid,
                title: title,
                options: opts,
                questions: questions
            )
            if !pendingPermissions.contains(where: { $0.id == item.id }) {
                timelineMutationGen &+= 1
                pendingPermissions.append(item)
                handsFreeCoordinator.onInteractiveStateChanged()
                notificationManager.postAlert(
                    identifier: "perm:\(item.id)",
                    title: "Permission Required",
                    body: title.isEmpty ? "Agent is waiting for approval." : title,
                    route: .openSession(
                        sessionId: sid,
                        agentId: activeAgentId,
                        hostId: activeHost?.id ?? activeHostId
                    )
                )
            }
        case .elicitationRequest(let reqJson, let sid, let mode, let msg, let elicId, let url, let fields):
            guard sid == activeSessionId else { return }
            let item = PendingElicitation(
                requestIdJson: reqJson,
                sessionId: sid,
                mode: mode,
                message: msg,
                elicitationId: elicId,
                url: url,
                fields: fields
            )
            if !pendingElicitations.contains(where: { $0.id == item.id }) {
                timelineMutationGen &+= 1
                pendingElicitations.append(item)
                handsFreeCoordinator.onInteractiveStateChanged()
                notificationManager.postAlert(
                    identifier: "elic:\(item.id)",
                    title: "Input Requested",
                    body: msg.isEmpty ? "Agent requested additional information." : msg,
                    route: .openSession(
                        sessionId: sid,
                        agentId: activeAgentId,
                        hostId: activeHost?.id ?? activeHostId
                    )
                )
            }
        case .elicitationCompleted(let sid, let elicId):
            guard sid == activeSessionId else { return }
            timelineMutationGen &+= 1
            pendingElicitations.removeAll { $0.elicitationId == elicId }
            handsFreeCoordinator.onInteractiveStateChanged()
        case .interactiveResolved(let sid, let kind, let reqId, let reqJson, let elicId):
            guard sid == activeSessionId else { return }
            timelineMutationGen &+= 1
            if kind == "permission" {
                pendingPermissions.removeAll {
                    $0.requestIdJson == reqJson || (reqId != nil && $0.requestId == reqId)
                }
            } else if kind == "elicitation" {
                pendingElicitations.removeAll {
                    $0.requestIdJson == reqJson || (elicId != nil && $0.elicitationId == elicId)
                }
            }
            handsFreeCoordinator.onInteractiveStateChanged()
        case .promptQueueUpdated(let sid, let items):
            guard sid == activeSessionId else { return }
            promptQueueGen &+= 1
            queuedPrompts = items.map {
                CoreQueuedFollowUp(
                    id: $0.id,
                    text: $0.text,
                    displayLabel: $0.displayLabel,
                    attachmentCount: Int32($0.attachmentCount)
                )
            }
        case .sessionCompacted(let sid, let summary, _):
            guard sid == activeSessionId else { return }
            timelineMutationGen &+= 1
            timeline.append(.notice(text: "Context compacted: \(summary)"))
        case .protocolError(let message):
            errorNotice = message
        case .rawNotification(let rawJson):
            handleRawNotification(rawJson, epoch: epoch)
        case .agentCapabilitiesUpdated, .currentModeUpdated, .subagentUpdated,
             .authCapabilitiesUpdated, .authRequired:
            break
        }
    }

    // MARK: - Composer, Turns, Config & Interactive Responses

    func sendPrompt(queueMode: String? = nil) {
        if voiceController.state.isListening {
            voiceController.finishDictation()
        }
        let originalComposer = composerText
        let originalAttachments = pendingAttachments
        let text = originalComposer.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (!text.isEmpty || !originalAttachments.isEmpty), let activeClient = client else { return }

        let needsNewSession = (activeSessionId?.isEmpty ?? true)
        if needsNewSession {
            guard !isCreatingSession else { return }
            isCreatingSession = true
            // Advance `sessionSelectGen` synchronously so any in-flight `restoreOrOpenInitialSession`
            // or stale `openSession` cannot clobber the new session or active turn state.
            sessionSelectGen &+= 1
        }

        let effectiveQueueMode = queueMode ?? (isGenerating ? busySendMode.wireQueueMode : nil)
        let concisePrompt = conciseSystemPromptIfEnabled()
        let myEpoch = connectionEpoch
        let mySelectGen = sessionSelectGen
        let cwdSnapshot = activeCwd
        let initialSessionId = activeSessionId
        let encoded = AttachmentEncoder.splitForPrompt(originalAttachments)
        clearSessionDraft(hostId: activeHostId, sessionId: initialSessionId)
        composerText = ""
        pendingAttachments = []
        composerAttachmentGen &+= 1
        timelineMutationGen &+= 1
        errorNotice = nil

        Task { [weak self] in
            guard let self else { return }
            defer {
                if needsNewSession && self.connectionEpoch == myEpoch {
                    self.isCreatingSession = false
                }
            }
            var targetSessionId: String? = initialSessionId
            do {
                if let existing = initialSessionId, !existing.isEmpty {
                    targetSessionId = existing
                } else {
                    let created = try await activeClient.newSessionWithSystemPrompt(
                        cwd: cwdSnapshot,
                        additionalDirs: [],
                        mcpServers: [],
                        systemPromptAppend: concisePrompt
                    )
                    guard self.connectionEpoch == myEpoch, self.sessionSelectGen == mySelectGen else {
                        return
                    }
                    self.activeSessionId = created
                    self.activeSessionTitle = "New Session"
                    self.persistActiveSessionLease(sessionId: created)
                    targetSessionId = created
                }

                guard let sid = targetSessionId,
                      self.connectionEpoch == myEpoch,
                      self.activeSessionId == sid
                else {
                    return
                }

                if effectiveQueueMode == nil && !self.isGenerating {
                    let displayText: String = {
                        if !text.isEmpty { return text }
                        let count = originalAttachments.count
                        return "[Attached \(count) item\(count == 1 ? "" : "s")]"
                    }()
                    TimelineMutationReducer.appendUserDelta(&self.timeline, text: displayText)
                    self.isGenerating = true
                    self.timelineMutationGen &+= 1
                }
                _ = try await activeClient.sendPromptWithQueueModeAndCwd(
                    sessionId: sid,
                    prompt: text,
                    images: encoded.images,
                    audio: [],
                    resources: encoded.resources,
                    queueMode: effectiveQueueMode,
                    cwd: cwdSnapshot
                )
            } catch {
                guard self.connectionEpoch == myEpoch else { return }
                let stillSameSession = (targetSessionId == nil && self.sessionSelectGen == mySelectGen)
                    || (targetSessionId != nil && self.activeSessionId == targetSessionId)
                guard stillSameSession else { return }
                if effectiveQueueMode == nil {
                    self.isGenerating = false
                }
                let shouldRestore = RedstartAppStore.shouldRestoreComposerOnSendError(error)
                if shouldRestore && self.composerText.isEmpty {
                    self.composerText = originalComposer
                }
                if shouldRestore && self.pendingAttachments.isEmpty && !originalAttachments.isEmpty {
                    self.pendingAttachments = originalAttachments
                }
                self.errorNotice = RedstartErrorFormatter.describe(error)
            }
        }
    }

    func cancelActiveTurn() {
        guard let activeClient = client, let sid = activeSessionId else { return }
        let effectiveQueueMode = queueMode ?? (isGenerating ? busySendMode.wireQueueMode : nil)
        let concisePrompt = conciseSystemPromptIfEnabled()
        let myEpoch = connectionEpoch
        Task { [weak self] in
            do {
                try await activeClient.cancelTurn(sessionId: sid)
            } catch {
                guard let self, self.connectionEpoch == myEpoch else { return }
                self.errorNotice = RedstartErrorFormatter.describe(error)
            }
        }
    }

    func setConfigOption(configId: String, value: String) {
        guard let activeClient = client, let sid = activeSessionId else { return }
        let effectiveQueueMode = queueMode ?? (isGenerating ? busySendMode.wireQueueMode : nil)
        let concisePrompt = conciseSystemPromptIfEnabled()
        let myEpoch = connectionEpoch
        let mySelectGen = sessionSelectGen
        Task { [weak self] in
            do {
                try await activeClient.setConfigOption(sessionId: sid, configId: configId, value: value)
                guard let self,
                      self.connectionEpoch == myEpoch,
                      self.sessionSelectGen == mySelectGen,
                      self.activeSessionId == sid
                else {
                    return
                }
                if let idx = self.configOptions.firstIndex(where: { $0.id == configId }) {
                    self.configOptions[idx].currentValue = value
                }
            } catch {
                guard let self, self.connectionEpoch == myEpoch, self.activeSessionId == sid else { return }
                self.errorNotice = RedstartErrorFormatter.describe(error)
            }
        }
    }

    func respondToPermission(
        _ permission: PendingPermission,
        optionId: String?,
        answers: [String: String] = [:]
    ) {
        guard let activeClient = client else { return }
        let effectiveQueueMode = queueMode ?? (isGenerating ? busySendMode.wireQueueMode : nil)
        let concisePrompt = conciseSystemPromptIfEnabled()
        let myEpoch = connectionEpoch
        let mySelectGen = sessionSelectGen
        let originalIndex = pendingPermissions.firstIndex { $0.id == permission.id }
        timelineMutationGen &+= 1
        pendingPermissions.removeAll { $0.id == permission.id }
        Task { [weak self] in
            do {
                if answers.isEmpty {
                    try await activeClient.respondPermissionRawId(
                        requestIdJson: permission.requestIdJson,
                        optionId: optionId
                    )
                } else {
                    try await activeClient.respondPermissionRawIdWithAnswers(
                        requestIdJson: permission.requestIdJson,
                        optionId: optionId,
                        answers: answers
                    )
                }
            } catch {
                guard let self else { return }
                self.rollbackPermissionOnFailure(
                    permission,
                    originalIndex: originalIndex,
                    epoch: myEpoch,
                    selectGen: mySelectGen,
                    errorMessage: RedstartErrorFormatter.describe(error)
                )
            }
        }
    }

    func respondToElicitation(
        _ elicitation: PendingElicitation,
        action: String,
        contentJson: String? = nil
    ) {
        guard let activeClient = client else { return }
        let effectiveQueueMode = queueMode ?? (isGenerating ? busySendMode.wireQueueMode : nil)
        let concisePrompt = conciseSystemPromptIfEnabled()
        let myEpoch = connectionEpoch
        let mySelectGen = sessionSelectGen
        let originalIndex = pendingElicitations.firstIndex { $0.id == elicitation.id }
        timelineMutationGen &+= 1
        pendingElicitations.removeAll { $0.id == elicitation.id }
        Task { [weak self] in
            do {
                try await activeClient.respondElicitation(
                    requestIdJson: elicitation.requestIdJson,
                    action: action,
                    contentJson: contentJson
                )
            } catch {
                guard let self else { return }
                self.rollbackElicitationOnFailure(
                    elicitation,
                    originalIndex: originalIndex,
                    epoch: myEpoch,
                    selectGen: mySelectGen,
                    errorMessage: RedstartErrorFormatter.describe(error)
                )
            }
        }
    }

    func rollbackPermissionOnFailure(
        _ permission: PendingPermission,
        originalIndex: Int?,
        epoch: UInt64,
        selectGen: UInt64,
        errorMessage: String
    ) {
        guard connectionEpoch == epoch,
              sessionSelectGen == selectGen,
              activeSessionId == permission.sessionId
        else {
            return
        }
        if !pendingPermissions.contains(where: { $0.id == permission.id }) {
            timelineMutationGen &+= 1
            let idx = min(originalIndex ?? pendingPermissions.count, pendingPermissions.count)
            pendingPermissions.insert(permission, at: idx)
        }
        errorNotice = errorMessage
        handsFreeCoordinator.onInteractiveRollback()
    }

    func rollbackElicitationOnFailure(
        _ elicitation: PendingElicitation,
        originalIndex: Int?,
        epoch: UInt64,
        selectGen: UInt64,
        errorMessage: String
    ) {
        guard connectionEpoch == epoch,
              sessionSelectGen == selectGen,
              activeSessionId == elicitation.sessionId
        else {
            return
        }
        if !pendingElicitations.contains(where: { $0.id == elicitation.id }) {
            timelineMutationGen &+= 1
            let idx = min(originalIndex ?? pendingElicitations.count, pendingElicitations.count)
            pendingElicitations.insert(elicitation, at: idx)
        }
        errorNotice = errorMessage
        handsFreeCoordinator.onInteractiveRollback()
    }

    func deleteQueuedPrompt(id: String) {
        guard let host = activeHost else { return }
        let wsUrl = host.baseUrl
        let token = activeToken
        promptQueueGen &+= 1
        queuedPrompts.removeAll { $0.id == id }
        Task.detached {
            _ = coreDeleteQueuedPrompt(wsUrl: wsUrl, token: token, id: id)
        }
    }

    func persistActiveSessionLease(sessionId: String?) {
        if let hostId = activeHostId {
            profileStore.updateHostSessionState(
                hostId: hostId,
                serverHostId: serverHandshake?.hostId,
                agentId: activeAgentId,
                sessionId: sessionId
            )
        }
        guard supportsClientSessionLease, let activeClient = client else { return }
        Task {
            try? await activeClient.notifyViewingSession(sessionId: sessionId)
        }
    }
}
