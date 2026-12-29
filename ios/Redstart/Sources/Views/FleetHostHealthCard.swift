import RedstartCore
import SwiftUI

struct FleetHostHealthCard: View {
    let entry: UnifiedHostEntry
    let isBusy: Bool
    let palette: RedstartPalette
    let onSwitch: (() -> Void)?
    let onEdit: (() -> Void)?
    let onDelete: (() -> Void)?
    let onUpdate: (() -> Void)?
    let onWake: (() -> Void)?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            headerRow
            metaRow

            if let host = entry.health {
                if host.online {
                    telemetryRows(host)
                } else if let err = host.error, !err.isEmpty {
                    Text(err)
                        .font(.caption)
                        .foregroundStyle(palette.errText)
                }
            } else if !entry.displayUrl.isEmpty {
                Text(entry.displayUrl)
                    .font(.caption.monospaced())
                    .foregroundStyle(palette.secondaryText)
                    .lineLimit(1)
            }

            actionButtons
        }
        .padding(12)
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(entry.isActive ? palette.primary.opacity(0.45) : palette.hairline, lineWidth: 1)
        )
    }

    private var headerRow: some View {
        HStack(spacing: 8) {
            Circle()
                .fill(statusDotColor)
                .frame(width: 8, height: 8)
            Text(entry.name)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(palette.primaryText)
                .lineLimit(1)
            if entry.isActive {
                Text("Active")
                    .font(.caption2.weight(.semibold))
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(palette.primaryContainer, in: Capsule())
                    .foregroundStyle(palette.primary)
            }
            Spacer()
            if let onEdit {
                Button(action: onEdit) {
                    Image(systemName: "pencil")
                        .font(.caption.weight(.medium))
                }
                .buttonStyle(.bordered)
                .controlSize(.mini)
                .accessibilityLabel("Edit \(entry.name)")
                .disabled(isBusy)
            }
            if let onDelete {
                Button(role: .destructive, action: onDelete) {
                    Image(systemName: "trash")
                        .font(.caption.weight(.medium))
                }
                .buttonStyle(.bordered)
                .controlSize(.mini)
                .accessibilityLabel("Remove \(entry.name)")
                .disabled(isBusy)
            }
        }
    }

    private var statusDotColor: Color {
        if let health = entry.health {
            return health.online ? palette.okText : palette.errText
        }
        return entry.isActive ? palette.okText : palette.secondaryText
    }

    @ViewBuilder
    private var metaRow: some View {
        if let host = entry.health {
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
                    let label = host.activeTurns == 1 ? "1 turn" : "\(host.activeTurns) turns"
                    Text(label)
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(palette.okText)
                }
                if let latency = FleetHealthFormatters.formatLatency(host.latencyMs) {
                    Text(latency)
                        .font(.caption2.monospaced())
                        .foregroundStyle(palette.secondaryText)
                }
            }
        }
    }

    @ViewBuilder
    private var actionButtons: some View {
        let canUpdate = (entry.health?.online == true && entry.health?.updateAvailable == true && entry.health?.canSelfUpdate == true && onUpdate != nil)
        let canWake = (entry.health?.online == false && entry.health?.canWake == true && onWake != nil)
        if onSwitch != nil || canUpdate || canWake {
            HStack(spacing: 8) {
                if let onSwitch {
                    Button {
                        onSwitch()
                    } label: {
                        Label("Switch", systemImage: "arrow.up.right.square")
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
                }
                if canUpdate, let onUpdate {
                    Button("Update Now", action: onUpdate)
                        .buttonStyle(.borderedProminent)
                        .controlSize(.mini)
                }
                if canWake, let onWake {
                    Button("Wake (WoL)", action: onWake)
                        .buttonStyle(.bordered)
                        .controlSize(.mini)
                }
            }
            .disabled(isBusy)
        }
    }

    @ViewBuilder
    private func telemetryRows(_ host: CoreFleetHostHealth) -> some View {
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
