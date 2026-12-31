import RedstartCore
import SwiftUI

struct SidebarView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore
    let onSelectSession: () -> Void

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    var body: some View {
        VStack(spacing: 0) {
            filterHeader
            sessionList
            footerBar
        }
        .background(palette.chromeSurface)
        .navigationTitle(store.activeHost?.name ?? "Redstart")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    store.showNewSessionSheet = true
                } label: {
                    Image(systemName: "plus")
                }
                .accessibilityLabel("New Session")
            }
        }
        .searchable(
            text: Binding(
                get: { store.searchQuery },
                set: { store.updateSearchQuery($0) }
            ),
            prompt: "Search sessions"
        )
    }

    private var filterHeader: some View {
        VStack(spacing: 8) {
            Picker("Filter", selection: $store.sidebarTab) {
                Text("Recent").tag(CoreUnifiedFilterTab.recent)
                Text("All").tag(CoreUnifiedFilterTab.all)
                Text("Pinned").tag(CoreUnifiedFilterTab.pinned)
            }
            .pickerStyle(.segmented)
            .padding(.horizontal, 12)
            .padding(.top, 8)

            if store.hasMultipleHosts || store.unifiedAgents.count > 1 {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        if store.hasMultipleHosts {
                            FilterChip(
                                title: "All hosts",
                                isActive: store.filterHostId == nil,
                                palette: palette
                            ) {
                                store.filterHostId = nil
                            }
                            ForEach(store.unifiedHosts, id: \.hostId) { host in
                                FilterChip(
                                    title: host.hostName,
                                    isActive: store.filterHostId == host.hostId,
                                    palette: palette
                                ) {
                                    store.filterHostId = (store.filterHostId == host.hostId) ? nil : host.hostId
                                }
                            }
                        }
                        if store.unifiedAgents.count > 1 {
                            ForEach(store.unifiedAgents, id: \.id) { agent in
                                FilterChip(
                                    title: agent.label,
                                    isActive: store.filterAgentId == agent.id,
                                    palette: palette
                                ) {
                                    store.filterAgentId = (store.filterAgentId == agent.id) ? nil : agent.id
                                }
                            }
                        }
                    }
                    .padding(.horizontal, 12)
                }
            }
        }
        .padding(.bottom, 8)
    }

    private var sessionList: some View {
        let sessions = store.visibleUnifiedSessions
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)

        return List {
            if sessions.isEmpty && store.remoteSearchHits.isEmpty {
                ContentUnavailableView(
                    "No Sessions",
                    systemImage: "bubble.left.and.bubble.right",
                    description: Text(store.emptySidebarMessage)
                )
                .listRowBackground(Color.clear)
            } else {
                ForEach(sessions, id: \.uniqueKey) { session in
                    let isSelected = session.sessionId == store.activeSessionId && session.isSelf
                    SessionRowView(
                        session: session,
                        isSelected: isSelected,
                        showHostTag: store.hasMultipleHosts,
                        showAgentTag: store.unifiedAgents.count > 1,
                        snippet: store.searchSnippets[session.sessionId],
                        nowMs: nowMs,
                        palette: palette
                    )
                    .contentShape(Rectangle())
                    .onTapGesture {
                        store.jumpToFleetOrLocalSession(
                            hostId: session.hostId,
                            hostName: session.hostName,
                            hostWsUrl: session.hostWsUrl,
                            agentId: session.agentId,
                            sessionId: session.sessionId,
                            cwd: session.cwd,
                            title: session.title,
                            isSelf: session.isSelf
                        )
                        onSelectSession()
                    }
                    .swipeActions(edge: .leading, allowsFullSwipe: true) {
                        if session.isSelf {
                            Button {
                                store.togglePin(session)
                            } label: {
                                Label(
                                    session.pinned ? "Unpin" : "Pin",
                                    systemImage: session.pinned ? "pin.slash" : "pin"
                                )
                            }
                            .tint(palette.primary)
                        }
                    }
                    .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                        if session.isSelf {
                            Button {
                                store.toggleArchive(session)
                            } label: {
                                Label(
                                    session.archived ? "Restore" : "Archive",
                                    systemImage: session.archived ? "tray.and.arrow.up" : "archivebox"
                                )
                            }
                            .tint(.orange)
                        }
                    }
                    .listRowBackground(
                        isSelected ? palette.primaryContainer.opacity(0.65) : Color.clear
                    )
                }

                if !store.remoteSearchHits.isEmpty {
                    Section("Other Hosts") {
                        ForEach(store.remoteSearchHits, id: \.uniqueKey) { hit in
                            VStack(alignment: .leading, spacing: 4) {
                                HStack(spacing: 6) {
                                    Text(hit.hostName)
                                        .font(.caption2.monospaced().weight(.semibold))
                                        .padding(.horizontal, 6)
                                        .padding(.vertical, 2)
                                        .background(palette.tonalFill, in: Capsule())
                                    Text(coreUnifiedFormatDisplayTitle(
                                        title: hit.sessionTitle,
                                        cwd: hit.cwd,
                                        sessionId: hit.sessionId
                                    ))
                                    .font(.subheadline.weight(.medium))
                                    .lineLimit(1)
                                }
                                if !hit.snippet.isEmpty {
                                    Text(hit.snippet)
                                        .font(.caption)
                                        .foregroundStyle(palette.secondaryText)
                                        .lineLimit(2)
                                }
                            }
                            .contentShape(Rectangle())
                            .onTapGesture {
                                store.jumpToFleetOrLocalSession(
                                    hostId: hit.hostId,
                                    hostName: hit.hostName,
                                    hostWsUrl: hit.hostWsUrl,
                                    agentId: hit.agentId,
                                    sessionId: hit.sessionId,
                                    cwd: hit.cwd,
                                    title: hit.sessionTitle,
                                    isSelf: hit.isSelf
                                )
                                onSelectSession()
                            }
                        }
                    }
                }
            }
        }
        .listStyle(.plain)
        .refreshable {
            await store.refreshUnifiedSessions()
        }
    }

    private var footerBar: some View {
        HStack(spacing: 12) {
            Button {
                store.activeUtilitySheet = .fleetHealth
            } label: {
                HStack(spacing: 8) {
                    Circle()
                        .fill(connectionDotColor)
                        .frame(width: 8, height: 8)
                    Text(store.activeHost?.name ?? "Configure Host")
                        .font(.footnote.weight(.medium))
                        .lineLimit(1)
                }
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Manage Hosts")

            Spacer()

            Button {
                store.activeUtilitySheet = .fleetHealth
            } label: {
                Image(systemName: "server.rack")
                    .foregroundStyle(palette.secondaryText)
            }
            .accessibilityLabel("Hosts")

            Button {
                store.activeUtilitySheet = .mcpHub
            } label: {
                Image(systemName: "puzzlepiece.extension")
                    .foregroundStyle(palette.secondaryText)
            }
            .accessibilityLabel("MCP Hub")

            Button {
                store.activeUtilitySheet = .schedules
            } label: {
                Image(systemName: "calendar.badge.clock")
                    .foregroundStyle(palette.secondaryText)
            }
            .accessibilityLabel("Scheduled Tasks")

            Button {
                store.activeUtilitySheet = .preferences
            } label: {
                Image(systemName: "gearshape")
                    .foregroundStyle(palette.secondaryText)
            }
            .accessibilityLabel("Preferences")
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .overlay(alignment: .top) {
            Divider().overlay(palette.hairline)
        }
    }

    private var connectionDotColor: Color {
        switch store.connectionState {
        case .connected: palette.okText
        case .connecting: palette.warnText
        case .disconnected: palette.secondaryText
        case .error: palette.errText
        }
    }
}

private struct SessionRowView: View {
    let session: CoreUnifiedSession
    let isSelected: Bool
    let showHostTag: Bool
    let showAgentTag: Bool
    let snippet: String?
    let nowMs: Int64
    let palette: RedstartPalette

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                if session.activeTurnLabel != nil || session.liveState == "live_redstart" {
                    Circle()
                        .fill(palette.okText)
                        .frame(width: 7, height: 7)
                }
                if session.pinned {
                    Image(systemName: "pin.fill")
                        .font(.caption2)
                        .foregroundStyle(palette.primary)
                }
                Text(coreUnifiedFormatDisplayTitle(
                    title: session.title,
                    cwd: session.cwd,
                    sessionId: session.sessionId
                ))
                .font(.subheadline.weight(isSelected ? .semibold : .regular))
                .foregroundStyle(palette.primaryText)
                .lineLimit(1)
            }

            let meta = coreUnifiedFormatRowMetaLine(
                agentLabel: session.agentLabel,
                hostName: session.hostName,
                cwd: session.cwd,
                updatedAt: session.updatedAt,
                nowMs: nowMs,
                showHostTag: showHostTag,
                showAgentTag: showAgentTag
            )
            if !meta.isEmpty {
                Text(meta)
                    .font(.caption)
                    .foregroundStyle(palette.secondaryText)
                    .lineLimit(1)
            }

            if let snippet, !snippet.isEmpty {
                Text(snippet)
                    .font(.caption2)
                    .foregroundStyle(palette.secondaryText)
                    .lineLimit(2)
            }
        }
        .padding(.vertical, 2)
    }
}

private struct FilterChip: View {
    let title: String
    let isActive: Bool
    let palette: RedstartPalette
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(title)
                .font(.caption.weight(.medium))
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(
                    isActive ? palette.primaryContainer : palette.tonalFill,
                    in: Capsule()
                )
                .foregroundStyle(isActive ? palette.primary : palette.secondaryText)
        }
        .buttonStyle(.plain)
    }
}

private extension CoreUnifiedSession {
    var uniqueKey: String { "\(hostId):\(agentId):\(sessionId)" }
}

private extension CoreFleetSearchHit {
    var uniqueKey: String { "\(hostId):\(sessionId)" }
}
