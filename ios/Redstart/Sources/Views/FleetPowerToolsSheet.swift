import SwiftUI
import UIKit

enum FleetPowerToolsTab: String, CaseIterable, Identifiable {
    case teleport
    case matrix
    case ops

    var id: String { rawValue }

    var label: String {
        switch self {
        case .teleport: "Teleport"
        case .matrix: "Matrix"
        case .ops: "Ops"
        }
    }
}

/// Fleet Power Tools sheet: Worktree Teleport, Cross-OS Matrix Verify, and Pending Fleet Ops.
struct FleetPowerToolsSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    @State private var selectedTab: FleetPowerToolsTab = .teleport
    @State private var targets: MatrixTargetsPayload?
    @State private var matrixRuns: [MatrixRunSnapshotItem] = []
    @State private var pendingOps: [PendingHumanOpItem] = []
    @State private var isLoading = true
    @State private var statusBanner: String?
    @State private var isErrorBanner = false

    @State private var teleportHostId = ""
    @State private var teleportBranchHint = ""
    @State private var teleportIncludeWip = true
    @State private var teleportIncludeCheckpoints = true
    @State private var teleportHandoff = true
    @State private var isTeleporting = false
    @State private var lastTeleport: FleetTeleportResult?

    @State private var selectedMatrixHostIds: Set<String> = []
    @State private var matrixCommand = ""
    @State private var matrixIncludeWip = true
    @State private var isLaunchingMatrix = false
    @State private var expandedLegId: String?

    @State private var opReplyTexts: [String: String] = [:]
    @State private var busyOpId: String?

    private var palette: RedstartPalette { .forScheme(colorScheme) }
    private var effectiveCwd: String { WorkspaceFormatters.effectiveCwd(store.activeCwd) }

    private var siblingHosts: [MatrixTargetHostItem] {
        (targets?.hosts ?? []).filter { !$0.isSelf }
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                headerControls
                Divider().overlay(palette.hairline)

                switch selectedTab {
                case .teleport:
                    teleportTabView
                case .matrix:
                    FleetMatrixTabView(
                        targets: targets,
                        matrixRuns: matrixRuns,
                        isLoading: isLoading,
                        isLaunching: isLaunchingMatrix,
                        palette: palette,
                        selectedHostIds: $selectedMatrixHostIds,
                        command: $matrixCommand,
                        includeWip: $matrixIncludeWip,
                        expandedLegId: $expandedLegId
                    ) {
                        Task { await launchMatrix() }
                    }
                case .ops:
                    FleetPendingOpsTabView(
                        pendingOps: pendingOps,
                        busyOpId: busyOpId,
                        palette: palette,
                        replyTexts: $opReplyTexts
                    ) { op, approved, selectedOption in
                        Task { await respondToOp(op, approved: approved, selectedOption: selectedOption) }
                    }
                }
            }
            .background(palette.canvas)
            .navigationTitle("Fleet Power Tools")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        Task { await loadAll() }
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                    .disabled(isLoading)
                }
            }
            .task {
                await loadAll()
            }
            .task(id: matrixRuns.contains(where: \.isRunning)) {
                guard matrixRuns.contains(where: \.isRunning) else { return }
                while !Task.isCancelled && matrixRuns.contains(where: \.isRunning) {
                    try? await Task.sleep(for: .seconds(3))
                    await refreshMatrixRuns()
                }
            }
        }
    }

    private var headerControls: some View {
        VStack(spacing: 8) {
            Picker("Tool", selection: $selectedTab) {
                ForEach(FleetPowerToolsTab.allCases) { tab in
                    if tab == .ops && !pendingOps.isEmpty {
                        Text("\(tab.label) (\(pendingOps.count))").tag(tab)
                    } else {
                        Text(tab.label).tag(tab)
                    }
                }
            }
            .pickerStyle(.segmented)

            if let statusBanner, !statusBanner.isEmpty {
                HStack(spacing: 8) {
                    Image(systemName: isErrorBanner ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                        .foregroundStyle(isErrorBanner ? palette.errText : palette.okText)
                    Text(statusBanner)
                        .font(.caption)
                        .foregroundStyle(palette.primaryText)
                    Spacer()
                    Button { self.statusBanner = nil } label: {
                        Image(systemName: "xmark").font(.caption2)
                    }
                    .buttonStyle(.plain)
                }
                .padding(8)
                .background(
                    (isErrorBanner ? palette.errText : palette.okText).opacity(0.10),
                    in: RoundedRectangle(cornerRadius: 8)
                )
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .background(palette.chromeSurface)
    }

    private var teleportTabView: some View {
        Form {
                Section("Source Workspace") {
                    HStack {
                        Text("Directory")
                        Spacer(minLength: 12)
                        Text(effectiveCwd)
                            .font(.caption.monospaced())
                            .foregroundStyle(palette.secondaryText)
                            .lineLimit(1)
                            .truncationMode(.head)
                    }
                    if let branch = targets?.branch {
                        HStack {
                            Text("Branch")
                            Spacer()
                            Text(branch)
                                .font(.caption.monospaced())
                                .foregroundStyle(palette.primaryText)
                            if targets?.isDirty == true {
                                Text("dirty")
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(palette.warnText)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(palette.warnText.opacity(0.14), in: Capsule())
                            }
                        }
                    }
                }
                .listRowBackground(palette.elevatedSurface)

            Section {
                if siblingHosts.isEmpty {
                    Text("No sibling peer hosts configured. Pair another host over Tailscale to teleport worktrees directly.")
                        .font(.caption)
                        .foregroundStyle(palette.secondaryText)
                } else {
                    Picker("Target Host", selection: $teleportHostId) {
                        ForEach(siblingHosts) { host in
                            Text("\(host.hostName) (\(host.os)/\(host.arch))\(host.online ? "" : " · Offline")")
                                .tag(host.hostId)
                        }
                    }
                    TextField("Branch hint (optional)", text: $teleportBranchHint)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .font(.footnote.monospaced())
                    Toggle("Include Uncommitted WIP", isOn: $teleportIncludeWip)
                    Toggle("Include Checkpoints", isOn: $teleportIncludeCheckpoints)
                    Toggle("Hand Off Active Session", isOn: $teleportHandoff)

                    Button {
                        Task { await runTeleport() }
                    } label: {
                        HStack {
                            Spacer()
                            if isTeleporting {
                                ProgressView().controlSize(.small)
                                Text("Teleporting…")
                            } else {
                                Label("Teleport Worktree", systemImage: "paperplane.fill")
                            }
                            Spacer()
                        }
                    }
                    .disabled(isTeleporting || teleportHostId.isEmpty)
                }
            } header: {
                Text("Peer-to-Peer Teleport")
            } footer: {
                Text("Packs commits and uncommitted changes into a direct Git bundle over your tailnet without pushing to a remote forge.")
            }
            .listRowBackground(palette.elevatedSurface)

            if let res = lastTeleport {
                Section("Last Teleport") {
                    LabeledContent("Host", value: res.hostName)
                    LabeledContent("Branch", value: res.branch)
                    LabeledContent("Worktree") {
                        Text(res.worktreePath)
                            .font(.caption2.monospaced())
                            .lineLimit(2)
                    }
                    LabeledContent("Bundle Size", value: WorkspaceFormatters.formatByteCount(Int64(res.bundleBytes)))
                    if let summary = res.filesChangedSummary, !summary.isEmpty {
                        LabeledContent("Changes", value: summary)
                    }
                    if let prompt = res.handoffPrompt, !prompt.isEmpty {
                        Button("Copy Handoff Prompt") {
                            UIPasteboard.general.string = prompt
                            setBanner("Copied handoff prompt to clipboard.", isError: false)
                        }
                    }
                }
                .listRowBackground(palette.elevatedSurface)
            }
        }
        .scrollContentBackground(.hidden)
        .background(palette.canvas)
        .tint(palette.primary)
    }

    private func loadAll() async {
        guard let host = store.activeHost else {
            isLoading = false
            return
        }
        isLoading = true
        async let targetsRes = FleetPowerToolsClient.shared.fetchMatrixTargets(
            wsUrl: host.baseUrl,
            token: store.activeToken,
            cwd: effectiveCwd
        )
        async let runsRes = FleetPowerToolsClient.shared.listMatrixRuns(
            wsUrl: host.baseUrl,
            token: store.activeToken
        )
        async let opsRes = FleetPowerToolsClient.shared.listPendingOps(
            wsUrl: host.baseUrl,
            token: store.activeToken
        )

        if case .success(let payload) = await targetsRes {
            targets = payload
            if teleportHostId.isEmpty {
                teleportHostId = payload.hosts.first(where: { !$0.isSelf && $0.online })?.hostId
                    ?? payload.hosts.first(where: { !$0.isSelf })?.hostId ?? ""
            }
            if selectedMatrixHostIds.isEmpty {
                selectedMatrixHostIds = Set(payload.hosts.filter(\.online).map(\.hostId))
            }
            if matrixCommand.isEmpty, let firstPreset = payload.presets.first {
                matrixCommand = firstPreset.command
            }
        }
        if case .success(let runs) = await runsRes {
            matrixRuns = runs
        }
        if case .success(let ops) = await opsRes {
            pendingOps = ops
        }
        isLoading = false
    }

    private func refreshMatrixRuns() async {
        guard let host = store.activeHost else { return }
        if case .success(let runs) = await FleetPowerToolsClient.shared.listMatrixRuns(
            wsUrl: host.baseUrl,
            token: store.activeToken
        ) {
            matrixRuns = runs
        }
    }

    private func runTeleport() async {
        guard let host = store.activeHost else { return }
        isTeleporting = true
        defer { isTeleporting = false }
        let hint = teleportBranchHint.trimmingCharacters(in: .whitespacesAndNewlines)
        let req = FleetTeleportRequestPayload(
            targetHostId: teleportHostId,
            cwd: effectiveCwd,
            sessionId: teleportHandoff ? store.activeSessionId : nil,
            sourceAgentId: store.activeAgentId,
            targetAgentId: nil,
            destRepoPath: nil,
            includeWip: teleportIncludeWip,
            includeCheckpoints: teleportIncludeCheckpoints,
            handoffSession: teleportHandoff,
            branchHint: hint.isEmpty ? nil : hint
        )
        let res = await FleetPowerToolsClient.shared.teleportWorktree(
            wsUrl: host.baseUrl,
            token: store.activeToken,
            request: req
        )
        switch res {
        case .success(let result):
            lastTeleport = result
            setBanner("Teleported to \(result.hostName) (\(result.branch)).", isError: false)
        case .failure(let err):
            setBanner(err.localizedDescription, isError: true)
        }
    }

    private func launchMatrix() async {
        guard let host = store.activeHost else { return }
        let cmd = matrixCommand.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cmd.isEmpty, !selectedMatrixHostIds.isEmpty else { return }
        isLaunchingMatrix = true
        defer { isLaunchingMatrix = false }

        let legs = (targets?.hosts ?? [])
            .filter { selectedMatrixHostIds.contains($0.hostId) }
            .map { target in
                MatrixLegRequestPayload(
                    host: target.isSelf ? "self" : target.hostId,
                    os: nil,
                    arch: nil,
                    command: cmd,
                    prompt: nil,
                    agentId: nil,
                    artifactPaths: [],
                    label: target.hostName
                )
            }
        let req = MatrixRunRequestPayload(
            cwd: effectiveCwd,
            legs: legs,
            includeWip: matrixIncludeWip,
            keepWorktree: false,
            timeoutSecs: 300,
            sessionId: store.activeSessionId
        )
        let res = await FleetPowerToolsClient.shared.startMatrixRun(
            wsUrl: host.baseUrl,
            token: store.activeToken,
            request: req
        )
        switch res {
        case .success(let snapshot):
            matrixRuns.insert(snapshot, at: 0)
            setBanner("Started matrix verification across \(snapshot.legs.count) host(s).", isError: false)
        case .failure(let err):
            setBanner(err.localizedDescription, isError: true)
        }
    }

    private func respondToOp(_ op: PendingHumanOpItem, approved: Bool, selectedOption: String?) async {
        guard let host = store.activeHost else { return }
        busyOpId = op.id
        defer { busyOpId = nil }
        let replyText = opReplyTexts[op.id]?.trimmingCharacters(in: .whitespacesAndNewlines)
        let payload = HumanOpRespondPayload(
            approved: approved,
            text: (replyText?.isEmpty == false) ? replyText : nil,
            selectedOption: selectedOption
        )
        let res = await FleetPowerToolsClient.shared.respondToPendingOp(
            wsUrl: host.baseUrl,
            token: store.activeToken,
            id: op.id,
            payload: payload
        )
        switch res {
        case .success:
            pendingOps.removeAll { $0.id == op.id }
            opReplyTexts.removeValue(forKey: op.id)
            setBanner(approved ? "Approved \(op.title)." : "Denied \(op.title).", isError: false)
        case .failure(let err):
            setBanner(err.localizedDescription, isError: true)
        }
    }

    private func setBanner(_ message: String, isError: Bool) {
        statusBanner = message
        isErrorBanner = isError
    }
}
