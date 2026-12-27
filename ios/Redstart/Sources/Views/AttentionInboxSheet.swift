import RedstartCore
import SwiftUI

struct AttentionInboxSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    @State private var scope: FleetScopeChoice
    @State private var reloadState = AttentionInboxReloadState()
    @State private var isDismissed = false
    @State private var isMarkingAllRead = false
    @State private var actionError: String?
    @State private var busyItemIds: Set<String> = []

    @MainActor
    init(store: RedstartAppStore) {
        _store = Bindable(wrappedValue: store)
        _scope = State(initialValue: store.preferredAttentionScope)
    }

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var showScopeToggle: Bool {
        store.supportsFleetCapability
            && (store.hasMultipleHosts || (reloadState.fleetInbox?.hostCount ?? 1) > 1 || scope == .all)
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                if showScopeToggle {
                    Picker("Scope", selection: $scope) {
                        ForEach(FleetScopeChoice.allCases) { choice in
                            Text(choice.label).tag(choice)
                        }
                    }
                    .pickerStyle(.segmented)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                }

                if let actionError {
                    HStack(spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(palette.errText)
                        Text(actionError)
                            .font(.caption)
                            .foregroundStyle(palette.errText)
                        Spacer()
                        Button {
                            self.actionError = nil
                        } label: {
                            Image(systemName: "xmark")
                                .font(.caption2)
                        }
                        .buttonStyle(.plain)
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
                    .background(palette.errText.opacity(0.10))
                }

                contentList
            }
            .background(palette.canvas)
            .navigationTitle("Needs Attention")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    if scope == .local && (reloadState.localInbox?.counts.unreadTurns ?? 0) > 0 {
                        Button("Mark All Read") {
                            let myEpoch = store.connectionEpoch
                            let myHostId = store.activeHost?.id
                            isMarkingAllRead = true
                            actionError = nil
                            Task {
                                let err = await store.markAttentionRead(
                                    hostId: nil,
                                    isSelf: true,
                                    sessionId: nil
                                )
                                isMarkingAllRead = false
                                guard !isDismissed,
                                      store.connectionEpoch == myEpoch,
                                      store.activeHost?.id == myHostId
                                else {
                                    return
                                }
                                if let err {
                                    actionError = err
                                } else {
                                    await loadInbox(refreshBadges: false)
                                }
                            }
                        }
                        .font(.caption.weight(.semibold))
                        .disabled(isMarkingAllRead || reloadState.isLoading)
                    }
                }
            }
        }
        .onAppear {
            isDismissed = false
        }
        .onDisappear {
            isDismissed = true
            reloadState.invalidatePending()
        }
        .task(id: "\(store.activeHost?.id ?? ""):\(store.connectionEpoch):\(scope.rawValue)") {
            await loadInbox()
        }
    }

    @ViewBuilder
    private var contentList: some View {
        let entries = displayedEntries
        if reloadState.isLoading && entries.isEmpty {
            ProgressView("Checking inbox…")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if entries.isEmpty && reloadState.loadFailed {
            ContentUnavailableView {
                Label("Unable to Load Inbox", systemImage: "exclamationmark.triangle")
            } description: {
                Text("Check your connection and try again.")
            } actions: {
                Button("Retry") {
                    Task { await loadInbox() }
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
            }
        } else if entries.isEmpty {
            ContentUnavailableView(
                "All Caught Up",
                systemImage: "bell.slash",
                description: Text(
                    scope == .all
                        ? "No pending approvals, questions, or unread turns across your fleet."
                        : "No pending approvals, questions, or unread turns on this host."
                )
            )
        } else {
            List {
                ForEach(entries) { entry in
                    AttentionEntryCard(
                        entry: entry,
                        showHostBadge: scope == .all,
                        isBusy: busyItemIds.contains(entry.id),
                        palette: palette,
                        onJump: {
                            store.jumpToFleetOrLocalSession(
                                hostId: entry.hostId,
                                hostName: entry.hostName,
                                hostWsUrl: entry.hostWsUrl,
                                agentId: entry.item.agentId,
                                sessionId: entry.item.sessionId,
                                cwd: entry.item.cwd,
                                title: entry.item.sessionTitle,
                                isSelf: entry.isSelf
                            )
                        },
                        onPermission: { optionId, cancelled in
                            guard let perm = entry.item.permission else { return }
                            performAction(id: entry.id) {
                                await store.respondAttentionPermission(
                                    hostId: entry.hostId,
                                    isSelf: entry.isSelf,
                                    agentId: entry.item.agentId,
                                    sessionId: entry.item.sessionId,
                                    requestIdJson: perm.requestIdJson,
                                    optionId: optionId,
                                    cancelled: cancelled
                                )
                            }
                        },
                        onElicitation: { action in
                            guard let elic = entry.item.elicitation else { return }
                            performAction(id: entry.id) {
                                await store.respondAttentionElicitation(
                                    hostId: entry.hostId,
                                    isSelf: entry.isSelf,
                                    agentId: entry.item.agentId,
                                    sessionId: entry.item.sessionId,
                                    requestIdJson: elic.requestIdJson,
                                    action: action
                                )
                            }
                        },
                        onResolveInterruptedRun: { action in
                            guard let run = entry.item.interruptedRun else { return }
                            performAction(id: entry.id) {
                                await store.resolveAttentionInterruptedRun(
                                    hostId: entry.hostId,
                                    isSelf: entry.isSelf,
                                    runId: run.runId,
                                    action: action
                                )
                            }
                        },
                        onResolveParkedWait: { request in
                            guard let wait = entry.item.parkedWait else { return }
                            performAction(id: entry.id) {
                                await store.resolveAttentionParkedWait(
                                    hostId: entry.hostId,
                                    isSelf: entry.isSelf,
                                    waitId: wait.waitId,
                                    request: request
                                )
                            }
                        },
                        onMarkRead: {
                            performAction(id: entry.id) {
                                await store.markAttentionRead(
                                    hostId: entry.hostId,
                                    isSelf: entry.isSelf,
                                    sessionId: entry.item.sessionId
                                )
                            }
                        }
                    )
                    .listRowSeparator(.hidden)
                    .listRowBackground(Color.clear)
                }
            }
            .listStyle(.plain)
            .refreshable {
                await loadInbox()
            }
        }
    }

    private var displayedEntries: [DisplayAttentionEntry] {
        switch scope {
        case .local:
            let hostName = store.activeHost?.name ?? "This host"
            let hostId = store.serverHandshake?.hostId ?? store.activeHost?.serverHostId
            return (reloadState.localInbox?.items ?? []).map {
                DisplayAttentionEntry(
                    id: "local:\($0.id)",
                    hostId: hostId,
                    hostName: hostName,
                    hostWsUrl: store.activeHost?.baseUrl,
                    isSelf: true,
                    item: $0
                )
            }
        case .all:
            return (reloadState.fleetInbox?.items ?? []).map {
                DisplayAttentionEntry(
                    id: "\($0.hostId):\($0.item.id)",
                    hostId: $0.hostId,
                    hostName: $0.hostName,
                    hostWsUrl: $0.hostWsUrl,
                    isSelf: $0.isSelf,
                    item: $0.item
                )
            }
        }
    }

    private func performAction(id: String, op: @escaping () async -> String?) {
        let myEpoch = store.connectionEpoch
        let myHostId = store.activeHost?.id
        busyItemIds.insert(id)
        actionError = nil
        Task {
            let err = await op()
            busyItemIds.remove(id)
            guard !isDismissed, store.connectionEpoch == myEpoch, store.activeHost?.id == myHostId else {
                return
            }
            if let err {
                actionError = err
            } else {
                await loadInbox(refreshBadges: false)
            }
        }
    }

    private func loadInbox(refreshBadges: Bool = true) async {
        guard let host = store.activeHost else {
            let seq = reloadState.beginLoad()
            _ = reloadState.applyLocalResult(seq: seq, fetched: nil, actionError: &actionError)
            return
        }
        let mySeq = reloadState.beginLoad()
        let myEpoch = store.connectionEpoch
        let myHostId = host.id
        let wsUrl = host.baseUrl
        let token = store.activeToken
        let fetchAll = (scope == .all)

        let applied: Bool
        if fetchAll {
            let fetched = await Task.detached {
                coreFetchFleetInbox(wsUrl: wsUrl, token: token)
            }.value
            guard !Task.isCancelled,
                  !isDismissed,
                  store.connectionEpoch == myEpoch,
                  store.activeHost?.id == myHostId
            else {
                reloadState.abortLoadIfCurrent(seq: mySeq)
                return
            }
            applied = reloadState.applyFleetResult(seq: mySeq, fetched: fetched, actionError: &actionError)
        } else {
            let fetched = await Task.detached {
                coreFetchAttentionInbox(wsUrl: wsUrl, token: token)
            }.value
            guard !Task.isCancelled,
                  !isDismissed,
                  store.connectionEpoch == myEpoch,
                  store.activeHost?.id == myHostId
            else {
                reloadState.abortLoadIfCurrent(seq: mySeq)
                return
            }
            applied = reloadState.applyLocalResult(seq: mySeq, fetched: fetched, actionError: &actionError)
        }

        if applied && refreshBadges {
            await store.refreshFleetBadges()
        }
    }
}
