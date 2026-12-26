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
        let myEpoch = connectionEpoch
        let hostId = host.id
        let wsUrl = host.baseUrl
        let token = activeToken
        let includeArch = includeArchived
        let agentId = activeAgentId
        let hostNameFallback = host.name
        let hostIdFallback = serverHandshake?.hostId ?? host.id

        refreshSessionsGen &+= 1
        let myRefreshGen = refreshSessionsGen
        isRefreshingSessions = true
        defer {
            if refreshSessionsGen == myRefreshGen {
                isRefreshingSessions = false
            }
        }

        let fleetSnap: CoreFleetSessionsSnapshot? = await Task.detached {
            coreFetchFleetSessions(wsUrl: wsUrl, token: token, includeArchived: includeArch)
        }.value

        guard connectionEpoch == myEpoch, activeHostId == hostId else { return }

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

        guard connectionEpoch == myEpoch, activeHostId == hostId else { return }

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
        let myEpoch = connectionEpoch
        let hostId = host.id
        let wsUrl = host.baseUrl
        let token = activeToken
        searchTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 220_000_000)
            guard let self,
                  !Task.isCancelled,
                  self.connectionEpoch == myEpoch,
                  self.activeHostId == hostId
            else {
                return
            }
            let fleetRes = await Task.detached {
                coreSearchFleet(wsUrl: wsUrl, token: token, query: trimmed)
            }.value
            guard !Task.isCancelled,
                  self.connectionEpoch == myEpoch,
                  self.activeHostId == hostId,
                  self.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines) == trimmed
            else {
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
                guard !Task.isCancelled,
                      self.connectionEpoch == myEpoch,
                      self.activeHostId == hostId,
                      self.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines) == trimmed
                else {
                    return
                }
                self.searchSnippets = Dictionary(
                    localHits.map { ($0.key, $0.value) },
                    uniquingKeysWith: { first, _ in first }
                )
                self.remoteSearchHits = []
            }
        }
    }
}
