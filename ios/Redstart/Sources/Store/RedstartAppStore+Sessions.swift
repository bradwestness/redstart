import Foundation
import RedstartCore

extension RedstartAppStore {
    // MARK: - Session Selection, Snapshot Hydration & Mutations

    func restoreOrOpenInitialSession(preferredId: String?, epoch: UInt64, selectGen: UInt64) async {
        guard epoch == connectionEpoch, selectGen == sessionSelectGen, !isCreatingSession else { return }
        if let preferredId, !preferredId.isEmpty {
            let match = unifiedSessions.first { $0.sessionId == preferredId && $0.isSelf }
            await openSession(
                sessionId: preferredId,
                agentId: match?.agentId ?? activeAgentId,
                cwd: match?.cwd ?? activeCwd,
                title: match?.title
            )
            return
        }
        if let firstLocal = visibleUnifiedSessions.first(where: { $0.isSelf })
            ?? unifiedSessions.first(where: { $0.isSelf }) {
            await openSession(
                sessionId: firstLocal.sessionId,
                agentId: firstLocal.agentId,
                cwd: firstLocal.cwd ?? activeCwd,
                title: firstLocal.title
            )
        }
    }

    @discardableResult
    func selectUnifiedSession(_ session: CoreUnifiedSession) -> Bool {
        jumpToFleetOrLocalSession(
            hostId: session.hostId,
            hostName: session.hostName,
            hostWsUrl: session.hostWsUrl,
            agentId: session.agentId,
            sessionId: session.sessionId,
            cwd: session.cwd,
            title: session.title,
            isSelf: session.isSelf
        )
    }

    // MARK: - Per-Session Composer Draft Helpers

    private static let maxStoredSessionDrafts = 20
    nonisolated private static let midTurnDisconnectKeywords = [
        "disconnected",
        "connection closed",
        "connection reset",
        "broken pipe",
        "unexpected eof",
        "websocket",
        "reconnecting",
        "connection switched",
        "socket closed",
        "stream closed",
    ]

    nonisolated static func draftStorageKey(hostId: String?, sessionId: String?) -> String? {
        guard let sid = sessionId?.trimmingCharacters(in: .whitespacesAndNewlines), !sid.isEmpty else {
            return nil
        }
        let hid = (hostId ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        return "\(hid.isEmpty ? "default" : hid)\u{0000}\(sid)"
    }

    nonisolated static func shouldRestoreComposerOnSendError(_ error: Error) -> Bool {
        if error is CancellationError { return false }
        let msg = RedstartErrorFormatter.describe(error).trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if msg.isEmpty { return false }
        if msg.contains("not connected") { return true }
        return !midTurnDisconnectKeywords.contains { msg.contains($0) }
    }

    nonisolated static func isDraftAlreadySentInTimeline(
        _ draftText: String,
        timeline: [TimelineItem],
        recentUserTurns: Int = 5
    ) -> Bool {
        let needle = draftText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return false }
        var checked = 0
        for item in timeline.reversed() where item.kind == .userMessage {
            if item.text.trimmingCharacters(in: .whitespacesAndNewlines) == needle {
                return true
            }
            checked += 1
            if checked >= recentUserTurns { break }
        }
        return false
    }

    func saveCurrentSessionDraft() {
        guard let key = Self.draftStorageKey(hostId: activeHostId, sessionId: activeSessionId) else { return }
        if composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            sessionDrafts.removeValue(forKey: key)
        } else {
            sessionDrafts[key] = composerText
            if sessionDrafts.count > Self.maxStoredSessionDrafts,
               let dropKey = sessionDrafts.keys.first(where: { $0 != key }) {
                sessionDrafts.removeValue(forKey: dropKey)
            }
        }
    }

    func clearSessionDraft(hostId: String?, sessionId: String?) {
        guard let key = Self.draftStorageKey(hostId: hostId, sessionId: sessionId) else { return }
        sessionDrafts.removeValue(forKey: key)
    }

    func pruneAlreadySentDraftIfNeeded(sessionId: String) {
        guard activeSessionId == sessionId, pendingAttachments.isEmpty else { return }
        let key = Self.draftStorageKey(hostId: activeHostId, sessionId: sessionId)
        if let key, let saved = sessionDrafts[key],
           Self.isDraftAlreadySentInTimeline(saved, timeline: timeline) {
            sessionDrafts.removeValue(forKey: key)
        }
        if !composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
           Self.isDraftAlreadySentInTimeline(composerText, timeline: timeline) {
            composerText = ""
            if let key { sessionDrafts.removeValue(forKey: key) }
        }
    }

    func openSession(sessionId: String, agentId: String?, cwd: String, title: String?) async {
        guard let host = activeHost else { return }
        let myEpoch = connectionEpoch
        let hostId = host.id
        let switchingSession = activeSessionId != sessionId
        if switchingSession {
            saveCurrentSessionDraft()
        }
        sessionSelectGen &+= 1
        let myGen = sessionSelectGen
        let wsUrl = host.baseUrl
        let token = activeToken
        let targetAgent = agentId ?? activeAgentId

        resetSessionScopedState()
        activeSessionId = sessionId
        activeCwd = cwd
        activeSessionTitle = coreUnifiedFormatDisplayTitle(title: title, cwd: cwd, sessionId: sessionId)
        if switchingSession {
            let nextKey = Self.draftStorageKey(hostId: hostId, sessionId: sessionId)
            composerText = nextKey.flatMap { sessionDrafts[$0] } ?? ""
            pendingAttachments = []
        }
        isLoadingSession = true
        persistActiveSessionLease(sessionId: sessionId)

        let snap: CoreSessionSnapshot? = await Task.detached {
            coreOpenSession(
                wsUrl: wsUrl,
                token: token,
                sessionId: sessionId,
                agentId: targetAgent,
                cwd: cwd,
                mcpServers: []
            )
        }.value

        guard myEpoch == connectionEpoch, myGen == sessionSelectGen, activeHostId == hostId else {
            return
        }
        isLoadingSession = false

        if let snap {
            applySessionSnapshot(snap)
        } else if let activeClient = client {
            timeline = []
            _ = try? await activeClient.loadSession(sessionId: sessionId, cwd: cwd)
            guard myEpoch == connectionEpoch, myGen == sessionSelectGen, activeHostId == hostId else {
                return
            }
            handsFreeCoordinator.onSessionHydrated()
        }

        promptQueueGen &+= 1
        let myQueueGen = promptQueueGen
        let queue = await Task.detached {
            coreFetchPromptQueue(wsUrl: wsUrl, token: token, sessionId: sessionId)
        }.value
        if myEpoch == connectionEpoch,
           myGen == sessionSelectGen,
           myQueueGen == promptQueueGen,
           activeHostId == hostId,
           let queue
        {
            queuedPrompts = queue
        }
    }

    func silentRefreshActiveSession(sessionId: String, expectedMutationGen: UInt64? = nil) async {
        guard let host = activeHost, activeSessionId == sessionId else { return }
        let myEpoch = connectionEpoch
        let myGen = sessionSelectGen
        let myMutationGen = expectedMutationGen ?? timelineMutationGen
        guard myMutationGen == timelineMutationGen else { return }
        let hostId = host.id
        let wsUrl = host.baseUrl
        let token = activeToken
        let targetAgent = activeAgentId
        let snap = await Task.detached {
            coreFetchSessionSnapshot(
                wsUrl: wsUrl,
                token: token,
                sessionId: sessionId,
                agentId: targetAgent
            )
        }.value
        guard let snap else { return }
        _ = applySilentSessionSnapshotIfCurrent(
            sessionId: sessionId,
            hostId: hostId,
            epoch: myEpoch,
            selectGen: myGen,
            mutationGen: myMutationGen,
            snapshot: snap
        )
    }

    @discardableResult
    func applySilentSessionSnapshotIfCurrent(
        sessionId: String,
        hostId: String,
        epoch: UInt64,
        selectGen: UInt64,
        mutationGen: UInt64,
        snapshot: CoreSessionSnapshot
    ) -> Bool {
        guard epoch == connectionEpoch,
              selectGen == sessionSelectGen,
              mutationGen == timelineMutationGen,
              activeHostId == hostId,
              activeSessionId == sessionId
        else {
            return false
        }
        applySessionSnapshot(snapshot)
        return true
    }

    func applySessionSnapshot(_ snap: CoreSessionSnapshot) {
        timelineMutationGen &+= 1
        timeline = TimelineMutationReducer.mapSnapshotItems(snap.items)
        planSteps = snap.plan
        pendingPermissions = InteractiveSnapshotParser.parsePendingPermissions(
            snap.pendingPermissionsJson,
            sessionId: snap.sessionId
        )
        pendingElicitations = InteractiveSnapshotParser.parsePendingElicitations(
            snap.pendingElicitationsJson,
            sessionId: snap.sessionId
        )
        if !snap.configOptions.isEmpty {
            configOptions = snap.configOptions
        }
        if !snap.availableCommands.isEmpty {
            slashCommands = TimelineMutationReducer.normalizeSlashCommands(snap.availableCommands)
        }
        isGenerating = (snap.activeTurn != nil)
        if let usage = snap.usage {
            usageState = SessionUsageState(
                usedTokens: usage.usedTokens,
                maxTokens: usage.maxTokens,
                costAmount: usage.costAmount,
                costCurrency: usage.costCurrency,
                rateLimitUtilization: usage.rateLimitUtilization
            )
        } else {
            usageState = SessionUsageState()
        }
        pruneAlreadySentDraftIfNeeded(sessionId: snap.sessionId)
        handsFreeCoordinator.onSessionHydrated()
    }

    func togglePin(_ session: CoreUnifiedSession) {
        guard let host = activeHost, session.isSelf else { return }
        let myEpoch = connectionEpoch
        let hostId = host.id
        let wsUrl = host.baseUrl
        let token = activeToken
        let nextPinned = !session.pinned
        Task { [weak self] in
            let ok = await Task.detached {
                coreUpsertSessionMeta(
                    wsUrl: wsUrl,
                    token: token,
                    sessionId: session.sessionId,
                    pinned: nextPinned,
                    archived: nil,
                    title: nil
                )
            }.value
            guard let self, ok, self.connectionEpoch == myEpoch, self.activeHostId == hostId else { return }
            await self.refreshUnifiedSessions()
        }
    }

    func toggleArchive(_ session: CoreUnifiedSession) {
        guard let host = activeHost, session.isSelf else { return }
        let myEpoch = connectionEpoch
        let hostId = host.id
        let wsUrl = host.baseUrl
        let token = activeToken
        let nextArchived = !session.archived
        Task { [weak self] in
            let ok = await Task.detached {
                coreUpsertSessionMeta(
                    wsUrl: wsUrl,
                    token: token,
                    sessionId: session.sessionId,
                    pinned: nil,
                    archived: nextArchived,
                    title: nil
                )
            }.value
            guard let self, ok, self.connectionEpoch == myEpoch, self.activeHostId == hostId else { return }
            await self.refreshUnifiedSessions()
        }
    }

    /// Launches a new session on the local or a remote fleet host.
    /// Returns a user-facing error or status message if the sheet should remain open, or `nil` on success.
    @discardableResult
    func launchNewSession(
        hostId: String?,
        isSelfHost: Bool = true,
        agentId: String?,
        cwd: String
    ) async -> String? {
        guard let host = activeHost else { return "No active host configured." }
        let myEpoch = connectionEpoch
        let originHostId = host.id
        let wsUrl = host.baseUrl
        let token = activeToken
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        let effectiveCwd = trimmedCwd.isEmpty ? host.defaultCwd : trimmedCwd
        errorNotice = nil

        do {
            let result = try await Task.detached {
                try coreLaunchFleetSession(
                    wsUrl: wsUrl,
                    token: token,
                    hostId: hostId,
                    agentId: agentId,
                    cwd: effectiveCwd
                )
            }.value

            guard connectionEpoch == myEpoch, activeHostId == originHostId else { return nil }
            if result.waking {
                let hostLabel = result.hostName.isEmpty ? "remote host" : result.hostName
                return "Sent Wake-on-LAN to \(hostLabel). Retry once online."
            }
            if !result.isSelf {
                guard let targetHost = profileStore.upsertHost(
                    serverHostId: result.hostId,
                    name: result.hostName,
                    rawUrl: result.hostWsUrl,
                    token: nil,
                    keepExistingTokenIfEmpty: true,
                    defaultCwd: result.cwd
                ) else {
                    return "Invalid remote host URL."
                }
                showNewSessionSheet = false
                reloadHostsFromStore(selectId: targetHost.id)
                connect(to: targetHost, agentId: result.agentId, preferredSessionId: result.sessionId)
                return nil
            }
            guard let sid = result.sessionId, !sid.isEmpty else {
                return "Server did not return a session ID."
            }
            showNewSessionSheet = false
            if !result.agentId.isEmpty && result.agentId != activeAgentId {
                connect(to: host, agentId: result.agentId, preferredSessionId: sid)
            } else {
                sessionSelectGen &+= 1
                let launchGen = sessionSelectGen
                await refreshUnifiedSessions()
                guard connectionEpoch == myEpoch,
                      activeHostId == originHostId,
                      sessionSelectGen == launchGen
                else {
                    return nil
                }
                await openSession(sessionId: sid, agentId: result.agentId, cwd: result.cwd, title: nil)
            }
            return nil
        } catch {
            guard connectionEpoch == myEpoch, activeHostId == originHostId else { return nil }
            let canFallback = SessionLaunchPolicy.shouldFallbackToLocalNewSession(
                isSelfHost: isSelfHost,
                requestedHostId: hostId,
                currentServerHostId: serverHandshake?.hostId ?? host.serverHostId,
                requestedAgentId: agentId,
                activeAgentId: activeAgentId,
                error: error
            )
            if canFallback, let activeClient = client {
                do {
                    let created = try await activeClient.newSession(cwd: effectiveCwd)
                    guard connectionEpoch == myEpoch, activeHostId == originHostId else { return nil }
                    showNewSessionSheet = false
                    commitCreatedLocalSession(sessionId: created, cwd: effectiveCwd)
                    await refreshUnifiedSessions()
                    return nil
                } catch {
                    guard connectionEpoch == myEpoch, activeHostId == originHostId else { return nil }
                    let message = RedstartErrorFormatter.describe(error)
                    errorNotice = message
                    return message
                }
            }
            let message = RedstartErrorFormatter.describe(error)
            errorNotice = message
            return message
        }
    }

    func commitCreatedLocalSession(sessionId: String, cwd: String) {
        sessionSelectGen &+= 1
        resetSessionScopedState()
        activeCwd = cwd
        activeSessionId = sessionId
        activeSessionTitle = "New Session"
        persistActiveSessionLease(sessionId: sessionId)
        handsFreeCoordinator.onSessionHydrated()
    }
}
