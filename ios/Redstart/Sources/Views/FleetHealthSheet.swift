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

    private var palette: RedstartPalette { .forScheme(colorScheme) }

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
            }
            .background(palette.canvas)
            .navigationTitle("Fleet Hosts")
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
            .disabled(loadFence.isLoading || isBusyAction)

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

            Spacer()
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(palette.chromeSurface)
        .overlay(alignment: .bottom) {
            Divider().overlay(palette.hairline)
        }
    }

    @ViewBuilder
    private var hostList: some View {
        if loadFence.isLoading && hosts.isEmpty {
            ProgressView("Loading fleet health…")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if hosts.isEmpty {
            ContentUnavailableView(
                "No Fleet Hosts",
                systemImage: "server.rack",
                description: Text("Unable to fetch host health from the active server.")
            )
        } else {
            List {
                ForEach(hosts, id: \.hostId) { host in
                    FleetHostHealthCard(
                        host: host,
                        isBusy: isBusyAction,
                        palette: palette,
                        onUpdate: {
                            triggerUpdate(
                                hostId: host.hostId,
                                includeSelf: host.isSelf,
                                label: host.hostName
                            )
                        },
                        onWake: {
                            triggerWake(peerId: host.peerId, hostName: host.hostName)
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

    private func loadHealth(checkUpdates: Bool) async {
        guard let active = store.activeHost else {
            let seq = loadFence.beginLoad()
            _ = loadFence.finishIfCurrent(seq: seq)
            statusMessage = "Failed to load fleet host health."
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
            statusMessage = "Failed to load fleet host health."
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

private struct FleetHostHealthCard: View {
    let host: CoreFleetHostHealth
    let isBusy: Bool
    let palette: RedstartPalette
    let onUpdate: () -> Void
    let onWake: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Circle()
                    .fill(host.online ? palette.okText : palette.errText)
                    .frame(width: 8, height: 8)
                Text(host.hostName)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.primaryText)
                if host.isSelf {
                    Text("This host")
                        .font(.caption2.weight(.semibold))
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(palette.primaryContainer, in: Capsule())
                        .foregroundStyle(palette.primary)
                }
                Spacer()
                if let latency = FleetHealthFormatters.formatLatency(host.latencyMs) {
                    Text(latency)
                        .font(.caption2.monospaced())
                        .foregroundStyle(palette.secondaryText)
                }
            }

            HStack(spacing: 8) {
                if let os = host.hostOs, !os.isEmpty {
                    Text(os)
                        .font(.caption2.monospaced())
                        .foregroundStyle(palette.secondaryText)
                }
                if let ver = host.serverVersion, !ver.isEmpty {
                    Text("v\(ver)")
                        .font(.caption2.monospaced())
                        .foregroundStyle(palette.secondaryText)
                }
                if host.updateAvailable, let latest = host.latestVersion {
                    Text("→ v\(latest)")
                        .font(.caption2.monospaced().weight(.semibold))
                        .foregroundStyle(palette.primary)
                }
                Spacer()
                if host.activeTurns > 0 {
                    Text("\(host.activeTurns) live")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(palette.okText)
                }
            }

            if host.online {
                telemetryRows
            } else if let err = host.error, !err.isEmpty {
                Text(err)
                    .font(.caption)
                    .foregroundStyle(palette.errText)
            }

            if (host.online && host.updateAvailable && host.canSelfUpdate) || (!host.online && host.canWake) {
                HStack(spacing: 8) {
                    if host.online && host.updateAvailable && host.canSelfUpdate {
                        Button("Update Now", action: onUpdate)
                            .buttonStyle(.borderedProminent)
                            .controlSize(.mini)
                    }
                    if !host.online && host.canWake {
                        Button("Wake (WoL)", action: onWake)
                            .buttonStyle(.bordered)
                            .controlSize(.mini)
                    }
                }
                .disabled(isBusy)
            }
        }
        .padding(12)
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(palette.hairline, lineWidth: 1)
        )
    }

    @ViewBuilder
    private var telemetryRows: some View {
        VStack(alignment: .leading, spacing: 4) {
            if let cpu = host.cpuUsagePct {
                HStack {
                    Text("CPU").font(.caption2).foregroundStyle(palette.secondaryText)
                    Spacer()
                    Text(String(format: "%.0f%%", cpu))
                        .font(.caption2.monospaced())
                        .foregroundStyle(palette.primaryText)
                }
            }
            if let mem = FleetHealthFormatters.formatMemoryGiB(usedMb: host.memUsedMb, totalMb: host.memTotalMb) {
                HStack {
                    Text("RAM").font(.caption2).foregroundStyle(palette.secondaryText)
                    Spacer()
                    Text(mem)
                        .font(.caption2.monospaced())
                        .foregroundStyle(palette.primaryText)
                }
            }
            if let gpu = host.gpuName, !gpu.isEmpty {
                HStack {
                    Text(gpu)
                        .font(.caption2)
                        .foregroundStyle(palette.secondaryText)
                        .lineLimit(1)
                    Spacer()
                    if let vram = FleetHealthFormatters.formatMemoryGiB(
                        usedMb: host.gpuMemUsedMb,
                        totalMb: host.gpuMemTotalMb
                    ) {
                        Text(vram)
                            .font(.caption2.monospaced())
                            .foregroundStyle(palette.primaryText)
                    }
                }
            }
        }
    }
}
