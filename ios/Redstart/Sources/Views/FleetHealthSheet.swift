import RedstartCore
import SwiftUI

struct FleetHealthSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    @State private var hosts: [CoreFleetHostHealth] = []
    @State private var loadFence = SheetLoadFence()
    @State private var isBusyAction = false
    @State private var statusMessage: String?
    @State private var isDismissed = false
    @State private var showScanner = false
    @State private var showAddHost = false
    @State private var editingHost: SavedHostProfile?
    @State private var hostPendingDelete: SavedHostProfile?

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var unifiedEntries: [UnifiedHostEntry] {
        UnifiedHostListBuilder.merge(
            healthHosts: hosts,
            savedHosts: store.savedHosts,
            activeHostId: store.activeHostId
        )
    }

    private var updatableHosts: [CoreFleetHostHealth] {
        FleetHealthFormatters.outdatedUpdatableHosts(in: hosts)
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                actionHeader

                if let statusMessage {
                    HStack(spacing: 8) {
                        Image(systemName: "info.circle.fill")
                            .foregroundStyle(palette.infoText)
                        Text(statusMessage)
                            .font(.caption)
                            .foregroundStyle(palette.primaryText)
                        Spacer()
                        Button { self.statusMessage = nil } label: {
                            Image(systemName: "xmark").font(.caption2)
                        }
                        .buttonStyle(.plain)
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
                    .background(palette.infoText.opacity(0.10))
                }

                hostList
                footerActions
            }
            .background(palette.canvas)
            .navigationTitle("Hosts")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        Task { await loadHealth(checkUpdates: false) }
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                    .disabled(loadFence.isLoading || isBusyAction)
                }
            }
        }
        .sheet(isPresented: $showScanner) {
            QRCodeScannerSheet { scanned in
                if !store.applyPairingUriString(scanned, dismissSheets: false) {
                    statusMessage = "QR code is not a valid redstart://connect pairing URI."
                } else {
                    dismiss()
                }
            }
        }
        .sheet(isPresented: $showAddHost) {
            HostSetupSheet(store: store)
        }
        .sheet(item: $editingHost) { target in
            HostSetupSheet(store: store, initialEditingHost: target)
        }
        .alert(
            "Remove \(hostPendingDelete?.name ?? "Host")?",
            isPresented: Binding(
                get: { hostPendingDelete != nil },
                set: { if !$0 { hostPendingDelete = nil } }
            ),
            presenting: hostPendingDelete
        ) { target in
            Button("Remove", role: .destructive) {
                store.deleteHost(id: target.id)
                hostPendingDelete = nil
                Task { await loadHealth(checkUpdates: false) }
            }
            Button("Cancel", role: .cancel) {
                hostPendingDelete = nil
            }
        } message: { _ in
            Text("Removes this saved host and its stored Keychain token from this device. Sessions on the server itself are untouched.")
        }
        .onAppear {
            isDismissed = false
        }
        .onDisappear {
            isDismissed = true
            loadFence.invalidatePending()
        }
        .task(id: "\(store.activeHost?.id ?? ""):\(store.connectionEpoch)") {
            await loadHealth(checkUpdates: false)
        }
    }

    private var actionHeader: some View {
        HStack(spacing: 10) {
            Button {
                Task { await loadHealth(checkUpdates: true) }
            } label: {
                Label("Check Updates", systemImage: "arrow.triangle.2.circlepath")
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .disabled(loadFence.isLoading || isBusyAction || store.activeHost == nil)

            if !updatableHosts.isEmpty {
                Button {
                    triggerUpdate(hostId: nil, includeSelf: true, label: "all outdated hosts")
                } label: {
                    Label("Update \(updatableHosts.count)", systemImage: "arrow.down.circle.fill")
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .disabled(loadFence.isLoading || isBusyAction)
            }

            if store.activeHost != nil {
                Button {
                    store.activeUtilitySheet = .fleetPowerTools
                } label: {
                    Label("Power Tools", systemImage: "paperplane.circle")
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
            }

            Spacer()
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(palette.chromeSurface)
        .overlay(alignment: .bottom) {
            Divider().overlay(palette.hairline)
        }
    }

    private var footerActions: some View {
        HStack(spacing: 10) {
            Button {
                showScanner = true
            } label: {
                Label("Scan QR", systemImage: "qrcode.viewfinder")
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.regular)

            Button {
                showAddHost = true
            } label: {
                Label("Add Host", systemImage: "plus")
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.bordered)
            .controlSize(.regular)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .background(palette.chromeSurface)
        .overlay(alignment: .top) {
            Divider().overlay(palette.hairline)
        }
    }

    @ViewBuilder
    private var hostList: some View {
        if loadFence.isLoading && unifiedEntries.isEmpty {
            ProgressView("Loading hosts…")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if unifiedEntries.isEmpty {
            ContentUnavailableView(
                "No Saved Hosts",
                systemImage: "server.rack",
                description: Text("Scan a Redstart pairing QR code or add a host URL below.")
            )
        } else {
            List {
                ForEach(unifiedEntries) { entry in
                    FleetHostHealthCard(
                        entry: entry,
                        isBusy: isBusyAction,
                        palette: palette,
                        onSwitch: entry.canSwitch ? { switchToHost(entry) } : nil,
                        onEdit: entry.savedProfile.map { saved in { editingHost = saved } },
                        onDelete: entry.savedProfile.map { saved in { hostPendingDelete = saved } },
                        onUpdate: entry.health.map { host in
                            {
                                triggerUpdate(
                                    hostId: host.hostId,
                                    includeSelf: host.isSelf,
                                    label: host.hostName
                                )
                            }
                        },
                        onWake: entry.health.map { host in
                            { triggerWake(peerId: host.peerId, hostName: host.hostName) }
                        }
                    )
                    .listRowSeparator(.hidden)
                    .listRowBackground(Color.clear)
                }
            }
            .listStyle(.plain)
            .refreshable {
                await loadHealth(checkUpdates: false)
            }
        }
    }

    private func switchToHost(_ entry: UnifiedHostEntry) {
        if let saved = entry.savedProfile {
            store.connect(
                to: saved,
                agentId: saved.lastAgentId,
                preferredSessionId: saved.lastSessionId
            )
            dismiss()
            return
        }
        guard let host = entry.health else { return }
        let rawUrl = host.wsUrl.isEmpty ? host.webUrl : host.wsUrl
        if let err = store.saveHost(
            id: nil,
            name: host.hostName,
            rawUrl: rawUrl,
            token: "",
            keepExistingTokenIfEmpty: false,
            defaultCwd: ".",
            connectImmediately: true
        ) {
            statusMessage = err
        } else {
            dismiss()
        }
    }

    private func loadHealth(checkUpdates: Bool) async {
        guard let active = store.activeHost else {
            let seq = loadFence.beginLoad()
            _ = loadFence.finishIfCurrent(seq: seq)
            hosts = []
            return
        }
        let mySeq = loadFence.beginLoad()
        let myEpoch = store.connectionEpoch
        let myHostId = active.id
        let wsUrl = active.baseUrl
        let token = store.activeToken
        let fetched = await Task.detached {
            coreFetchFleetHealth(wsUrl: wsUrl, token: token, checkUpdates: checkUpdates)
        }.value
        guard !Task.isCancelled,
              !isDismissed,
              store.connectionEpoch == myEpoch,
              store.activeHost?.id == myHostId
        else {
            loadFence.abortIfCurrent(seq: mySeq)
            return
        }
        guard loadFence.finishIfCurrent(seq: mySeq) else { return }
        if let fetched {
            hosts = fetched
            if checkUpdates {
                let count = FleetHealthFormatters.outdatedUpdatableHosts(in: fetched).count
                statusMessage = count > 0
                    ? "\(count) host(s) have an update available."
                    : "All reachable hosts are up to date."
            }
        } else {
            statusMessage = "Unable to refresh live telemetry; showing saved hosts."
        }
    }

    private func triggerUpdate(hostId: String?, includeSelf: Bool, label: String) {
        guard let active = store.activeHost else { return }
        let myEpoch = store.connectionEpoch
        let myHostId = active.id
        let wsUrl = active.baseUrl
        let token = store.activeToken
        isBusyAction = true
        statusMessage = "Starting update on \(label)…"
        Task {
            let nextMessage: String
            do {
                let result = try await Task.detached {
                    try coreTriggerFleetUpdate(
                        wsUrl: wsUrl,
                        token: token,
                        hostId: hostId,
                        includeSelf: includeSelf
                    )
                }.value
                nextMessage = result.summary.isEmpty ? "Update triggered." : result.summary
            } catch {
                nextMessage = RedstartErrorFormatter.describe(error)
            }
            isBusyAction = false
            guard !isDismissed, store.connectionEpoch == myEpoch, store.activeHost?.id == myHostId else {
                return
            }
            statusMessage = nextMessage
            await loadHealth(checkUpdates: false)
        }
    }

    private func triggerWake(peerId: String, hostName: String) {
        guard let active = store.activeHost else { return }
        let myEpoch = store.connectionEpoch
        let myHostId = active.id
        let wsUrl = active.baseUrl
        let token = store.activeToken
        isBusyAction = true
        statusMessage = "Sending Wake-on-LAN to \(hostName)…"
        Task {
            let nextMessage: String
            do {
                let res = try await Task.detached {
                    try coreWakeFleetPeer(wsUrl: wsUrl, token: token, peerId: peerId)
                }.value
                nextMessage = res.detail
            } catch {
                nextMessage = RedstartErrorFormatter.describe(error)
            }
            isBusyAction = false
            guard !isDismissed, store.connectionEpoch == myEpoch, store.activeHost?.id == myHostId else {
                return
            }
            statusMessage = nextMessage
        }
    }
}
