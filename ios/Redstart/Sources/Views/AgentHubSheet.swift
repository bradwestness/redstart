import RedstartCore
import SwiftUI

struct AgentHubSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    @State private var filter: AgentHubFilterChoice = .active
    @State private var scope: FleetScopeChoice
    @State private var reloadState = AgentHubReloadState()
    @State private var refreshNonce: UInt64 = 0
    @State private var isDismissed = false
    @State private var actionError: String?
    @State private var busyNodeIds: Set<String> = []
    @State private var steerTarget: CoreAgentHubNode?
    @State private var steerText = ""

    @MainActor
    init(store: RedstartAppStore) {
        _store = Bindable(wrappedValue: store)
        let initialScope: FleetScopeChoice =
            (store.supportsFleetAgentHub && store.hasMultipleHosts) ? .all : .local
        _scope = State(initialValue: initialScope)
    }

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var canToggleHosts: Bool {
        store.supportsFleetAgentHub
            && (scope == .all || reloadState.knownHostCount > 1 || store.hasMultipleHosts)
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                controlsHeader

                if let actionError {
                    HStack(spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(palette.errText)
                        Text(actionError)
                            .font(.caption)
                            .foregroundStyle(palette.errText)
                        Spacer()
                        Button { self.actionError = nil } label: {
                            Image(systemName: "xmark").font(.caption2)
                        }
                        .buttonStyle(.plain)
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
                    .background(palette.errText.opacity(0.10))
                }

                nodeList
            }
            .background(palette.canvas)
            .navigationTitle("Agent Hub")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        refreshNonce &+= 1
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                    .disabled(reloadState.isLoading)
                }
            }
            .alert(
                "Steer Session",
                isPresented: Binding(
                    get: { steerTarget != nil },
                    set: { if !$0 { steerTarget = nil } }
                ),
                presenting: steerTarget
            ) { node in
                TextField("Send steering guidance…", text: $steerText)
                Button("Send") {
                    let text = steerText.trimmingCharacters(in: .whitespacesAndNewlines)
                    steerText = ""
                    steerTarget = nil
                    guard !text.isEmpty else { return }
                    runSteer(node: node, text: text)
                }
                Button("Cancel", role: .cancel) {
                    steerText = ""
                    steerTarget = nil
                }
            } message: { node in
                Text(node.title)
            }
        }
        .onAppear {
            isDismissed = false
        }
        .onDisappear {
            isDismissed = true
            reloadState.invalidatePending()
        }
        .task(id: "\(store.activeHost?.id ?? ""):\(store.connectionEpoch):\(filter.rawValue):\(scope.rawValue):\(refreshNonce)") {
            await loadSnapshot()
        }
    }

    private var controlsHeader: some View {
        VStack(spacing: 8) {
            HStack(spacing: 10) {
                Picker("Filter", selection: $filter) {
                    ForEach(AgentHubFilterChoice.allCases) { choice in
                        Text(choice.label).tag(choice)
                    }
                }
                .pickerStyle(.segmented)

                if canToggleHosts {
                    Button {
                        scope = (scope == .all) ? .local : .all
                    } label: {
                        Text(scope == .all ? "All hosts" : "This host")
                            .font(.caption.weight(.semibold))
                            .padding(.horizontal, 10)
                            .padding(.vertical, 6)
                            .background(
                                scope == .all ? palette.primaryContainer : palette.tonalFill,
                                in: Capsule()
                            )
                            .foregroundStyle(scope == .all ? palette.primary : palette.secondaryText)
                    }
                    .buttonStyle(.plain)
                }
            }

            if let counts = reloadState.snapshot?.counts {
                HStack(spacing: 12) {
                    statChip("Active", count: Int(counts.active), tint: palette.okText)
                    statChip("Waiting", count: Int(counts.waitingChildren), tint: palette.warnText)
                    if counts.interrupted > 0 {
                        statChip("Interrupted", count: Int(counts.interrupted), tint: palette.errText)
                    }
                    Spacer()
                    if let snap = reloadState.snapshot, snap.hostCount > 1 {
                        Text("\(snap.reachableHosts)/\(snap.hostCount) hosts")
                            .font(.caption2.monospaced())
                            .foregroundStyle(palette.secondaryText)
                    }
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(palette.chromeSurface)
        .overlay(alignment: .bottom) {
            Divider().overlay(palette.hairline)
        }
    }

    private func statChip(_ label: String, count: Int, tint: Color) -> some View {
        HStack(spacing: 4) {
            Circle().fill(tint).frame(width: 6, height: 6)
            Text("\(count) \(label)")
                .font(.caption2.weight(.medium))
                .foregroundStyle(palette.secondaryText)
        }
    }

    @ViewBuilder
    private var nodeList: some View {
        let nodes = reloadState.snapshot?.nodes ?? []
        if reloadState.isLoading && nodes.isEmpty {
            ProgressView("Loading Agent Hub…")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if nodes.isEmpty && reloadState.loadFailed {
            ContentUnavailableView {
                Label("Unable to Load Agent Hub", systemImage: "exclamationmark.triangle")
            } description: {
                Text("Check your connection and try again.")
            } actions: {
                Button("Retry") { refreshNonce &+= 1 }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
            }
        } else if nodes.isEmpty {
            ContentUnavailableView(
                filter == .active ? "No Active Agents" : "No Agent Sessions",
                systemImage: "point.3.connected.trianglepath.dotted",
                description: Text(
                    filter == .active
                        ? "Switch to All to view recent sessions and completed tasks."
                        : "Start a session to see live agent activity here."
                )
            )
        } else {
            let selfIdentity = store.agentHubSelfIdentity
            List {
                ForEach(nodes, id: \.nodeId) { node in
                    let isLocal = selfIdentity.isSelfNode(node)
                    AgentHubNodeCard(
                        node: node,
                        showHostBadge: scope == .all || !isLocal,
                        isBusy: busyNodeIds.contains(node.nodeId),
                        palette: palette,
                        onJump: {
                            guard let sid = node.sessionId, !sid.isEmpty else { return }
                            _ = reloadState.bumpNavEpoch()
                            store.jumpToFleetOrLocalSession(
                                hostId: node.hostId,
                                hostName: node.hostName,
                                hostWsUrl: node.hostWsUrl,
                                agentId: node.agentId,
                                sessionId: sid,
                                cwd: node.cwd,
                                title: node.title,
                                isSelf: isLocal
                            )
                        },
                        onSteer: { steerTarget = node },
                        onFork: { runFork(node: node, isLocal: isLocal) },
                        onCancel: { runCancel(node: node) },
                        onWake: { runWake(node: node) },
                        onRewindRetry: { runRewindRetry(node: node) }
                    )
                    .padding(.leading, CGFloat(min(node.depth, 4)) * 12)
                    .listRowSeparator(.hidden)
                    .listRowBackground(Color.clear)
                }
            }
            .listStyle(.plain)
            .refreshable {
                await loadSnapshot()
            }
        }
    }

    private func loadSnapshot() async {
        guard let host = store.activeHost else {
            let seq = reloadState.beginLoad()
            _ = reloadState.applyLoadResult(seq: seq, fetched: nil, actionError: &actionError)
            return
        }
        let mySeq = reloadState.beginLoad()
        let myEpoch = store.connectionEpoch
        let myHostId = host.id
        let wsUrl = host.baseUrl
        let token = store.activeToken
        let filterWire = filter.rawValue
        let scopeWire = scope.wireValue

        let fetched = await Task.detached {
            coreFetchAgentHub(
                wsUrl: wsUrl,
                token: token,
                filter: filterWire,
                cwd: nil,
                scope: scopeWire
            )
        }.value

        guard !Task.isCancelled,
              !isDismissed,
              store.connectionEpoch == myEpoch,
              store.activeHost?.id == myHostId
        else {
            reloadState.abortLoadIfCurrent(seq: mySeq)
            return
        }
        if reloadState.applyLoadResult(seq: mySeq, fetched: fetched, actionError: &actionError) {
            await store.refreshFleetBadges()
        }
    }

    private func runSteer(node: CoreAgentHubNode, text: String) {
        guard let host = store.activeHost, let sid = node.sessionId else { return }
        let myEpoch = store.connectionEpoch
        let myHostId = host.id
        let wsUrl = host.baseUrl
        let token = store.activeToken
        let agentId = node.agentId
        let cwd = node.cwd
        let targetHostId = store.agentHubSelfIdentity.remoteHostId(for: node)
        busyNodeIds.insert(node.nodeId)
        actionError = nil
        Task {
            let mode = await Task.detached {
                coreSteerAgentHubSession(
                    wsUrl: wsUrl, token: token, sessionId: sid,
                    agentId: agentId, cwd: cwd, text: text, hostId: targetHostId
                )
            }.value
            busyNodeIds.remove(node.nodeId)
            guard !isDismissed, store.connectionEpoch == myEpoch, store.activeHost?.id == myHostId else { return }
            if let err = FleetHealthFormatters.steerErrorMessage(forDeliveryMode: mode) {
                actionError = err
            } else {
                await loadSnapshot()
            }
        }
    }

    private func runFork(node: CoreAgentHubNode, isLocal: Bool) {
        guard let host = store.activeHost, let sid = node.sessionId else { return }
        let myNavEpoch = reloadState.bumpNavEpoch()
        let myEpoch = store.connectionEpoch
        let myHostId = host.id
        let wsUrl = host.baseUrl
        let token = store.activeToken
        let agentId = node.agentId
        let cwd = node.cwd
        let targetHostId = isLocal ? nil : store.agentHubSelfIdentity.remoteHostId(for: node)
        busyNodeIds.insert(node.nodeId)
        actionError = nil
        Task {
            let res = await Task.detached {
                coreForkAgentHubSession(
                    wsUrl: wsUrl, token: token, sessionId: sid,
                    agentId: agentId, cwd: cwd, title: nil, hostId: targetHostId
                )
            }.value
            busyNodeIds.remove(node.nodeId)
            guard !isDismissed, reloadState.navEpoch == myNavEpoch,
                  store.connectionEpoch == myEpoch, store.activeHost?.id == myHostId
            else { return }
            if let res {
                store.jumpToFleetOrLocalSession(
                    hostId: node.hostId, hostName: node.hostName, hostWsUrl: node.hostWsUrl,
                    agentId: res.agentId, sessionId: res.sessionId,
                    cwd: res.cwd, title: res.title, isSelf: isLocal
                )
            } else {
                actionError = "Unable to fork session."
            }
        }
    }

    private func runNodeMutation(
        node: CoreAgentHubNode,
        failureMessage: String,
        work: @escaping @Sendable (String, String?, String?) -> Bool
    ) {
        guard let host = store.activeHost else { return }
        let myEpoch = store.connectionEpoch
        let myHostId = host.id
        let wsUrl = host.baseUrl
        let token = store.activeToken
        let targetHostId = store.agentHubSelfIdentity.remoteHostId(for: node)
        busyNodeIds.insert(node.nodeId)
        actionError = nil
        Task {
            let ok = await Task.detached { work(wsUrl, token, targetHostId) }.value
            busyNodeIds.remove(node.nodeId)
            guard !isDismissed, store.connectionEpoch == myEpoch, store.activeHost?.id == myHostId else {
                return
            }
            if !ok { actionError = failureMessage }
            await loadSnapshot()
        }
    }

    private func runCancel(node: CoreAgentHubNode) {
        let sid = node.sessionId
        let rid = node.runId
        let aid = node.agentId
        runNodeMutation(node: node, failureMessage: "Unable to cancel target.") { wsUrl, token, targetHostId in
            coreCancelAgentHubTarget(
                wsUrl: wsUrl, token: token, sessionId: sid, runId: rid, agentId: aid, hostId: targetHostId
            )
        }
    }

    private func runWake(node: CoreAgentHubNode) {
        guard let runId = node.runId else { return }
        runNodeMutation(node: node, failureMessage: "Unable to resume task early.") { wsUrl, token, targetHostId in
            coreWakeAgentHubDag(wsUrl: wsUrl, token: token, runId: runId, hostId: targetHostId)
        }
    }

    private func runRewindRetry(node: CoreAgentHubNode) {
        guard let runId = node.runId else { return }
        runNodeMutation(node: node, failureMessage: "Unable to rewind & retry run.") { wsUrl, token, targetHostId in
            coreRewindRetryAgentHubRun(wsUrl: wsUrl, token: token, runId: runId, hostId: targetHostId)
        }
    }
}

private struct AgentHubNodeCard: View {
    let node: CoreAgentHubNode
    let showHostBadge: Bool
    let isBusy: Bool
    let palette: RedstartPalette
    let onJump: () -> Void
    let onSteer: () -> Void
    let onFork: () -> Void
    let onCancel: () -> Void
    let onWake: () -> Void
    let onRewindRetry: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Circle().fill(statusTint).frame(width: 7, height: 7)
                Text(node.title)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.primaryText)
                    .lineLimit(1)
                Spacer()
                Text(FleetHealthFormatters.friendlyHubStatus(node.status))
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(statusTint)
            }

            HStack(spacing: 6) {
                if showHostBadge, let hostName = node.hostName, !hostName.isEmpty {
                    Text("@\(hostName)")
                        .font(.caption2.monospaced())
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(palette.tonalFill, in: Capsule())
                        .foregroundStyle(palette.secondaryText)
                }
                if let agent = node.agentId, !agent.isEmpty {
                    Text(agent)
                        .font(.caption2.monospaced())
                        .foregroundStyle(palette.secondaryText)
                }
                if let compact = node.telemetry?.compactLabel, !compact.isEmpty {
                    Text("· \(compact)")
                        .font(.caption2.monospaced())
                        .foregroundStyle(palette.secondaryText)
                        .lineLimit(1)
                }
            }

            if let subtitle = node.subtitle, !subtitle.isEmpty {
                Text(subtitle)
                    .font(.caption)
                    .foregroundStyle(palette.secondaryText)
                    .lineLimit(2)
            }

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    if node.actions.canJump {
                        Button("Open", action: onJump).buttonStyle(.borderedProminent).controlSize(.mini)
                    }
                    if node.actions.canSteer {
                        Button("Steer", action: onSteer).buttonStyle(.bordered).controlSize(.mini)
                    }
                    if node.actions.canFork {
                        Button("Fork", action: onFork).buttonStyle(.bordered).controlSize(.mini)
                    }
                    if node.actions.canWakeDag {
                        Button("Resume Early", action: onWake).buttonStyle(.bordered).controlSize(.mini)
                    }
                    if node.actions.canRewindRetry {
                        Button("Rewind & Retry", action: onRewindRetry).buttonStyle(.bordered).controlSize(.mini)
                    }
                    if node.actions.canCancel {
                        Button("Stop", role: .destructive, action: onCancel)
                            .buttonStyle(.bordered)
                            .controlSize(.mini)
                    }
                }
            }
            .disabled(isBusy)
        }
        .padding(12)
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(palette.hairline, lineWidth: 1)
        )
    }

    private var statusTint: Color {
        switch node.status.lowercased() {
        case "active_turn", "running": palette.okText
        case "waiting_children", "waiting_human": palette.warnText
        case "interrupted", "failed": palette.errText
        default: palette.secondaryText
        }
    }
}
