import SwiftUI

/// Matrix Verify & Pending Fleet Ops tab views for `FleetPowerToolsSheet`.
struct FleetMatrixTabView: View {
    let targets: MatrixTargetsPayload?
    let matrixRuns: [MatrixRunSnapshotItem]
    let isLoading: Bool
    let isLaunching: Bool
    let palette: RedstartPalette

    @Binding var selectedHostIds: Set<String>
    @Binding var command: String
    @Binding var includeWip: Bool
    @Binding var expandedLegId: String?

    let onLaunch: () -> Void

    var body: some View {
        Form {
            Section("Target Hosts") {
                if let hosts = targets?.hosts, !hosts.isEmpty {
                    ForEach(hosts) { host in
                        Button {
                            if selectedHostIds.contains(host.hostId) {
                                selectedHostIds.remove(host.hostId)
                            } else {
                                selectedHostIds.insert(host.hostId)
                            }
                        } label: {
                            HStack(spacing: 10) {
                                Image(systemName: selectedHostIds.contains(host.hostId)
                                      ? "checkmark.circle.fill"
                                      : "circle")
                                    .foregroundStyle(selectedHostIds.contains(host.hostId)
                                                     ? palette.primary
                                                     : palette.secondaryText)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(host.isSelf ? "\(host.hostName) (This Host)" : host.hostName)
                                        .font(.subheadline.weight(.medium))
                                        .foregroundStyle(palette.primaryText)
                                    Text("\(host.os)/\(host.arch) · \(host.online ? "Online" : "Offline")\(host.hasRepo ? " · Repo cached" : "")")
                                        .font(.caption2)
                                        .foregroundStyle(palette.secondaryText)
                                }
                                Spacer()
                            }
                        }
                        .disabled(!host.online)
                    }
                } else if isLoading {
                    ProgressView("Probing fleet hosts…")
                } else {
                    Text("No matrix targets available.")
                        .font(.caption)
                        .foregroundStyle(palette.secondaryText)
                }
            }
            .listRowBackground(palette.elevatedSurface)

            Section("Command") {
                if let presets = targets?.presets, !presets.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(presets) { preset in
                                Button(preset.label) {
                                    command = preset.command
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                            }
                        }
                    }
                }
                TextField("e.g. cargo test", text: $command)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .font(.footnote.monospaced())
                Toggle("Include Uncommitted WIP", isOn: $includeWip)

                Button(action: onLaunch) {
                    HStack {
                        Spacer()
                        if isLaunching {
                            ProgressView().controlSize(.small)
                            Text("Starting Matrix…")
                        } else {
                            Label("Run Matrix Verify", systemImage: "square.grid.2x2.fill")
                        }
                        Spacer()
                    }
                }
                .disabled(
                    isLaunching
                        || selectedHostIds.isEmpty
                        || command.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                )
            }
            .listRowBackground(palette.elevatedSurface)

            if !matrixRuns.isEmpty {
                Section("Recent Runs") {
                    ForEach(matrixRuns) { run in
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Text("\(run.repoName) · \(run.branch)")
                                    .font(.subheadline.weight(.semibold))
                                Spacer()
                                statusPill(run.status)
                            }
                            ForEach(run.legs) { leg in
                                legRow(leg)
                            }
                        }
                        .padding(.vertical, 4)
                    }
                }
                .listRowBackground(palette.elevatedSurface)
            }
        }
        .scrollContentBackground(.hidden)
        .background(palette.canvas)
        .tint(palette.primary)
    }

    private func legRow(_ leg: MatrixLegResultItem) -> some View {
        let isExpanded = expandedLegId == leg.legId
        return VStack(alignment: .leading, spacing: 4) {
            Button {
                expandedLegId = isExpanded ? nil : leg.legId
            } label: {
                HStack(spacing: 8) {
                    Text(leg.hostName)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(palette.primaryText)
                    Text("\(leg.os)/\(leg.arch)")
                        .font(.caption2.monospaced())
                        .foregroundStyle(palette.secondaryText)
                    Spacer()
                    if leg.durationMs > 0 {
                        Text(String(format: "%.1fs", Double(leg.durationMs) / 1000.0))
                            .font(.caption2.monospacedDigit())
                            .foregroundStyle(palette.secondaryText)
                    }
                    statusPill(leg.status)
                }
            }
            .buttonStyle(.plain)

            if isExpanded {
                if let err = leg.error, !err.isEmpty {
                    Text(err)
                        .font(.caption2)
                        .foregroundStyle(palette.errText)
                }
                let output = [leg.stdoutTail, leg.stderrTail]
                    .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                    .filter { !$0.isEmpty }
                    .joined(separator: "\n---\n")
                if !output.isEmpty {
                    Text(output)
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(palette.secondaryText)
                        .textSelection(.enabled)
                        .padding(8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(palette.tonalFill, in: RoundedRectangle(cornerRadius: 8))
                }
            }
        }
        .padding(8)
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 8))
    }

    private func statusPill(_ status: String) -> some View {
        let color: Color = switch status {
        case "passed": palette.okText
        case "failed": palette.errText
        case "partial": palette.warnText
        default: palette.infoText
        }
        return Text(status.uppercased())
            .font(.system(size: 9, weight: .bold))
            .foregroundStyle(color)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(color.opacity(0.14), in: Capsule())
    }
}

struct FleetPendingOpsTabView: View {
    let pendingOps: [PendingHumanOpItem]
    let busyOpId: String?
    let palette: RedstartPalette
    @Binding var replyTexts: [String: String]
    let onRespond: (PendingHumanOpItem, Bool, String?) -> Void

    var body: some View {
        if pendingOps.isEmpty {
            ContentUnavailableView(
                "No Pending Fleet Ops",
                systemImage: "checkmark.shield",
                description: Text("Agent approval prompts for homelab commands, matrix builds, and phone input appear here.")
            )
        } else {
            List {
                ForEach(pendingOps) { op in
                    opCard(op)
                        .listRowBackground(palette.elevatedSurface)
                }
            }
            .listStyle(.insetGrouped)
            .scrollContentBackground(.hidden)
            .background(palette.canvas)
            .tint(palette.primary)
        }
    }

    private func opCard(_ op: PendingHumanOpItem) -> some View {
        let isBusy = busyOpId == op.id
        return VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(op.title)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.primaryText)
                Spacer()
                Text(op.hostName)
                    .font(.caption2.monospaced())
                    .foregroundStyle(palette.secondaryText)
            }
            Text(op.prompt)
                .font(.caption)
                .foregroundStyle(palette.primaryText)
            if let cmd = op.commandPreview, !cmd.isEmpty {
                Text(cmd)
                    .font(.caption2.monospaced())
                    .foregroundStyle(palette.warnText)
                    .padding(6)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(palette.tonalFill, in: RoundedRectangle(cornerRadius: 6))
            }
            if op.inputKind == "text" {
                TextField(
                    "Enter response…",
                    text: Binding(
                        get: { replyTexts[op.id] ?? "" },
                        set: { replyTexts[op.id] = $0 }
                    )
                )
                .textFieldStyle(.roundedBorder)
                .font(.caption)
            }
            if !op.options.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(op.options, id: \.self) { opt in
                            Button(opt) {
                                onRespond(op, true, opt)
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                            .disabled(isBusy)
                        }
                    }
                }
            }
            HStack(spacing: 10) {
                Button(role: .destructive) {
                    onRespond(op, false, nil)
                } label: {
                    Text("Deny").frame(maxWidth: .infinity)
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(isBusy)

                Button {
                    onRespond(op, true, nil)
                } label: {
                    Text(op.inputKind == "text" ? "Send" : "Approve").frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .disabled(isBusy)
            }
        }
        .padding(.vertical, 4)
    }
}
