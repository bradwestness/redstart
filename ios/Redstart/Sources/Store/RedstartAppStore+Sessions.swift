import Foundation
import RedstartCore

extension RedstartAppStore {
    // MARK: - Unified Sidebar Filtering & Sorting

    var visibleUnifiedSessions: [CoreUnifiedSession] {
        let inputs = unifiedSessions.map { s in
            CoreUnifiedMenuSessionInput(
                hostId: s.hostId,
                hostName: s.hostName,
                isSelf: s.isSelf,
                agentId: s.agentId,
                agentLabel: s.agentLabel,
                sessionId: s.sessionId,
                title: s.title,
                cwd: s.cwd,
                updatedAt: s.updatedAt,
                pinned: s.pinned,
                archived: s.archived,
                hasActiveTurn: s.activeTurnLabel != nil,
                liveState: s.liveState
            )
        }
        let filters = CoreUnifiedFilterState(
            tab: sidebarTab,
            hostId: filterHostId,
            agentId: filterAgentId,
            includeArchived: includeArchived,
            activeSessionId: activeSessionId,
            activeAgentId: activeAgentId,
            recentLimit: 5
        )
        let indices = coreFilterAndSortUnifiedSessions(
            sessions: inputs,
            filters: filters,
            query: searchQuery,
            searchSnippetSessionIds: Array(searchSnippets.keys)
        )
        return indices.compactMap { idx in
            let i = Int(idx)
            return unifiedSessions.indices.contains(i) ? unifiedSessions[i] : nil
        }
    }

    var emptySidebarMessage: String {
        coreUnifiedEmptyListMessage(searchQuery: searchQuery, tab: sidebarTab)
    }

    // MARK: - Unified Session Refresh & Search

    func refreshUnifiedSessions() async {
        guard let host = activeHost else { return }
        let wsUrl = host.baseUrl
        let token = activeToken
        let includeArch = includeArchived
        let agentId = activeAgentId
        let hostNameFallback = host.name
        let hostIdFallback = serverHandshake?.hostId ?? host.id

        isRefreshingSessions = true
        defer { isRefreshingSessions = false }

        let fleetSnap: CoreFleetSessionsSnapshot? = await Task.detached {
            coreFetchFleetSessions(wsUrl: wsUrl, token: token, includeArchived: includeArch)
        }.value

        if let fleetSnap {
            unifiedSessions = fleetSnap.sessions
            unifiedHosts = fleetSnap.hosts
            unifiedAgents = fleetSnap.agents
            hasMultipleHosts = fleetSnap.hasMultipleHosts
            return
        }

        // Legacy fallback when the host doesn't expose `/api/fleet/sessions`.
        let catalog: CoreSessionCatalog? = await Task.detached {
            coreFetchSessionCatalog(wsUrl: wsUrl, token: token, agentId: agentId)
        }.value

        if let catalog {
            unifiedSessions = catalog.sessions.map { entry in
                CoreUnifiedSession(
                    hostId: hostIdFallback,
                    hostName: hostNameFallback,
                    hostWebUrl: wsUrl,
                    hostWsUrl: wsUrl,
                    isSelf: true,
                    agentId: catalog.agentId,
                    agentLabel: catalog.agentId,
                    sessionId: entry.id,
                    title: entry.title,
                    cwd: entry.cwd,
                    updatedAt: entry.updatedAt,
                    pinned: entry.pinned,
                    archived: entry.archived,
                    activeTurnLabel: entry.activeTurn?.label,
                    liveState: entry.liveState
                )
            }
            hasMultipleHosts = false
        }
    }

    func updateSearchQuery(_ query: String) {
        searchQuery = query
        searchTask?.cancel()
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count >= 2, let host = activeHost else {
            searchSnippets = [:]
            remoteSearchHits = []
            return
        }
        let wsUrl = host.baseUrl
        let token = activeToken
        searchTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 220_000_000)
            guard let self, !Task.isCancelled else { return }
            let fleetRes = await Task.detached {
                coreSearchFleet(wsUrl: wsUrl, token: token, query: trimmed)
            }.value
            guard !Task.isCancelled, self.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines) == trimmed else {
                return
            }
            if let fleetRes {
                var snippets: [String: String] = [:]
                var remote: [CoreFleetSearchHit] = []
                for hit in fleetRes.hits {
                    if hit.isSelf {
                        snippets[hit.sessionId] = hit.snippet
                    } else {
                        remote.append(hit)
                    }
                }
                self.searchSnippets = snippets
                self.remoteSearchHits = remote
            } else {
                let localHits = await Task.detached {
                    coreSearchServerSessions(wsUrl: wsUrl, token: token, query: trimmed)
                }.value ?? []
                guard !Task.isCancelled else { return }
                self.searchSnippets = Dictionary(
                    localHits.map { ($0.key, $0.value) },
                    uniquingKeysWith: { first, _ in first }
                )
                self.remoteSearchHits = []
            }
        }
    }

    // MARK: - Session Selection, Snapshot Hydration & Mutations

    func restoreOrOpenInitialSession(preferredId: String?, epoch: UInt64) async {
        guard epoch == connectionEpoch else { return }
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

    func selectUnifiedSession(_ session: CoreUnifiedSession) {
        if !session.isSelf {
            let saved = profileStore.upsertHost(
                serverHostId: session.hostId,
                name: session.hostName,
                rawUrl: session.hostWsUrl,
                token: nil,
                keepExistingTokenIfEmpty: true,
                defaultCwd: session.cwd
            )
            reloadHostsFromStore(selectId: saved.id)
            connect(to: saved, agentId: session.agentId, preferredSessionId: session.sessionId)
            return
        }

        if let currentHost = activeHost,
           !session.agentId.isEmpty,
           session.agentId != activeAgentId {
            connect(to: currentHost, agentId: session.agentId, preferredSessionId: session.sessionId)
            return
        }

        Task { [weak self] in
            await self?.openSession(
                sessionId: session.sessionId,
                agentId: session.agentId,
                cwd: session.cwd ?? self?.activeCwd ?? ".",
                title: session.title
            )
        }
    }

    func openSession(sessionId: String, agentId: String?, cwd: String, title: String?) async {
        guard let host = activeHost else { return }
        sessionSelectGen &+= 1
        let myGen = sessionSelectGen
        let wsUrl = host.baseUrl
        let token = activeToken
        let targetAgent = agentId ?? activeAgentId

        activeSessionId = sessionId
        activeCwd = cwd
        activeSessionTitle = coreUnifiedFormatDisplayTitle(title: title, cwd: cwd, sessionId: sessionId)
        isLoadingSession = true
        pendingPermissions = []
        pendingElicitations = []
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

        guard myGen == sessionSelectGen else { return }
        isLoadingSession = false

        if let snap {
            applySessionSnapshot(snap)
        } else if let activeClient = client {
            timeline = []
            _ = try? await activeClient.loadSession(sessionId: sessionId, cwd: cwd)
        }

        let queue = await Task.detached {
            coreFetchPromptQueue(wsUrl: wsUrl, token: token, sessionId: sessionId)
        }.value
        if myGen == sessionSelectGen, let queue {
            queuedPrompts = queue
        }
    }

    func silentRefreshActiveSession(sessionId: String) async {
        guard let host = activeHost, activeSessionId == sessionId else { return }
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
        guard activeSessionId == sessionId, let snap else { return }
        applySessionSnapshot(snap)
    }

    private func applySessionSnapshot(_ snap: CoreSessionSnapshot) {
        timeline = TimelineMutationReducer.mapSnapshotItems(snap.items)
        planSteps = snap.plan
        if !snap.configOptions.isEmpty {
            configOptions = snap.configOptions
        }
        if !snap.availableCommands.isEmpty {
            slashCommands = snap.availableCommands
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
        }
    }

    func togglePin(_ session: CoreUnifiedSession) {
        guard let host = activeHost, session.isSelf else { return }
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
            if ok {
                await self?.refreshUnifiedSessions()
            }
        }
    }

    func toggleArchive(_ session: CoreUnifiedSession) {
        guard let host = activeHost, session.isSelf else { return }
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
            if ok {
                await self?.refreshUnifiedSessions()
            }
        }
    }

    func launchNewSession(hostId: String?, agentId: String?, cwd: String) async {
        guard let host = activeHost else { return }
        let wsUrl = host.baseUrl
        let token = activeToken
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        let effectiveCwd = trimmedCwd.isEmpty ? host.defaultCwd : trimmedCwd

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

            showNewSessionSheet = false
            if !result.isSelf {
                let targetHost = profileStore.upsertHost(
                    serverHostId: result.hostId,
                    name: result.hostName,
                    rawUrl: result.hostWsUrl,
                    token: nil,
                    keepExistingTokenIfEmpty: true,
                    defaultCwd: result.cwd
                )
                reloadHostsFromStore(selectId: targetHost.id)
                connect(to: targetHost, agentId: result.agentId, preferredSessionId: result.sessionId)
            } else if let sid = result.sessionId, !sid.isEmpty {
                if !result.agentId.isEmpty && result.agentId != activeAgentId {
                    connect(to: host, agentId: result.agentId, preferredSessionId: sid)
                } else {
                    await refreshUnifiedSessions()
                    await openSession(sessionId: sid, agentId: result.agentId, cwd: result.cwd, title: nil)
                }
            }
        } catch {
            // Fall back to direct WebSocket `session/new` for local single-host servers.
            if let activeClient = client {
                do {
                    let created = try await activeClient.newSession(cwd: effectiveCwd)
                    showNewSessionSheet = false
                    activeCwd = effectiveCwd
                    activeSessionId = created
                    activeSessionTitle = "New Session"
                    timeline = []
                    planSteps = []
                    persistActiveSessionLease(sessionId: created)
                    await refreshUnifiedSessions()
                } catch {
                    errorNotice = error.localizedDescription
                }
            } else {
                errorNotice = error.localizedDescription
            }
        }
    }
}
