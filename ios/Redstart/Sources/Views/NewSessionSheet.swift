import RedstartCore
import SwiftUI

struct NewSessionSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    @State private var targets: CoreLaunchTargetsSnapshot?
    @State private var fleetHealth: [CoreFleetHostHealth] = []
    @State private var isLoading = true
    @State private var selectedHostId: String?
    @State private var selectedAgentId: String?
    @State private var cwdInput: String = "."
    @State private var isLaunching = false
    @State private var launchError: String?

    @State private var worktreeProbe: WorktreeListResponse?
    @State private var isProbingWorktrees = false
    @State private var isolateWorktree = false
    @State private var worktreeBranchInput = ""
    @State private var worktreeBaseRefInput = ""
    @State private var pendingCleanupWorktree: GitWorktreeInfo?
    @State private var cleanupDeleteBranch = true
    @State private var isCleaningWorktree = false

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var selectedHost: CoreLaunchHost? {
        guard let hosts = targets?.hosts else { return nil }
        if let selectedHostId, let match = hosts.first(where: { $0.hostId == selectedHostId }) {
            return match
        }
        return hosts.first(where: { $0.isSelf }) ?? hosts.first
    }

    private var linkedWorktrees: [GitWorktreeInfo] {
        (worktreeProbe?.worktrees ?? []).filter { !$0.isMain }
    }

    private var isSelfHostSelected: Bool {
        selectedHost?.isSelf ?? true
    }

    private var smartRecommendation: SmartLaunchRecommendation? {
        guard let targets, targets.hosts.count > 1 else { return nil }
        let cleanCwd = cwdInput.trimmingCharacters(in: .whitespacesAndNewlines)
        let matchingRepo = targets.repos.first { repo in
            repo.locations.contains { $0.path == cleanCwd }
        }
        return SmartLaunchRecommender.recommend(
            hosts: targets.hosts,
            health: fleetHealth,
            preferredAgentId: selectedAgentId ?? store.activeAgentId,
            repoLocations: matchingRepo?.locations ?? []
        )
    }

    var body: some View {
        NavigationStack {
            Form {
                if let launchError, !launchError.isEmpty {
                    Section {
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .foregroundStyle(palette.errText)
                            Text(launchError)
                                .font(.caption)
                                .foregroundStyle(palette.errText)
                        }
                    }
                }

                if let rec = smartRecommendation,
                   rec.hostId != selectedHost?.hostId || (rec.agentId != nil && rec.agentId != selectedAgentId)
                {
                    Section("Smart Launch") {
                        HStack(spacing: 10) {
                            Image(systemName: "sparkles")
                                .foregroundStyle(palette.primary)
                            VStack(alignment: .leading, spacing: 2) {
                                Text("\(rec.hostName)\(rec.agentName.map { " · \($0)" } ?? "")")
                                    .font(.subheadline.weight(.semibold))
                                Text(rec.reason)
                                    .font(.caption)
                                    .foregroundStyle(palette.secondaryText)
                            }
                            Spacer()
                            Button("Use") {
                                selectedHostId = rec.hostId
                                if let agentId = rec.agentId {
                                    selectedAgentId = agentId
                                }
                                if let cwd = rec.suggestedCwd, !cwd.isEmpty {
                                    cwdInput = cwd
                                }
                                syncDefaultsForHost()
                            }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                        }
                    }
                }

                if let targets, targets.hosts.count > 1 {
                    Section("Host") {
                        Picker("Host", selection: Binding(
                            get: { selectedHost?.hostId ?? "" },
                            set: { nextId in
                                launchError = nil
                                selectedHostId = nextId
                                syncDefaultsForHost()
                            }
                        )) {
                            ForEach(targets.hosts, id: \.hostId) { host in
                                Text(host.online ? host.hostName : "\(host.hostName) (Offline)")
                                    .tag(host.hostId)
                            }
                        }
                    }
                }

                if let agents = selectedHost?.agents, !agents.isEmpty {
                    Section("Agent") {
                        Picker("Agent", selection: Binding(
                            get: { selectedAgentId ?? agents.first?.id ?? "" },
                            set: {
                                launchError = nil
                                selectedAgentId = $0
                            }
                        )) {
                            ForEach(agents, id: \.id) { agent in
                                Text(agent.name).tag(agent.id)
                            }
                        }
                    }
                }

                Section("Working Directory") {
                    TextField("Path (e.g. /home/user/repo)", text: $cwdInput)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                }

                if isSelfHostSelected && worktreeProbe?.isRepo == true {
                    Section {
                        Toggle("Create Isolated Git Worktree", isOn: $isolateWorktree)
                        if isolateWorktree {
                            TextField("Branch (optional, auto-generated)", text: $worktreeBranchInput)
                                .textInputAutocapitalization(.never)
                                .autocorrectionDisabled()
                                .font(.footnote.monospaced())
                            TextField("Base ref (e.g. main)", text: $worktreeBaseRefInput)
                                .textInputAutocapitalization(.never)
                                .autocorrectionDisabled()
                                .font(.footnote.monospaced())
                        }
                    } header: {
                        HStack {
                            Text("Git Worktree Isolation")
                            if isProbingWorktrees {
                                Spacer()
                                ProgressView().controlSize(.mini)
                            }
                        }
                    } footer: {
                        Text("Creates a dedicated branch and sibling worktree checkout so parallel agent sessions never collide on the same working tree.")
                    }

                    if !linkedWorktrees.isEmpty {
                        Section("Existing Worktrees") {
                            ForEach(linkedWorktrees) { wt in
                                HStack(spacing: 10) {
                                    Button {
                                        isolateWorktree = false
                                        cwdInput = wt.path
                                    } label: {
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(WorktreeDisplayHelper.displayTitle(for: wt))
                                                .font(.subheadline.weight(.medium))
                                                .foregroundStyle(.primary)
                                            Text(WorktreeDisplayHelper.statusSummary(for: wt))
                                                .font(.caption)
                                                .foregroundStyle(wt.isDirty ? palette.warnText : palette.secondaryText)
                                        }
                                    }
                                    Spacer()
                                    Button(role: .destructive) {
                                        cleanupDeleteBranch = !wt.isDirty
                                        pendingCleanupWorktree = wt
                                    } label: {
                                        Image(systemName: "trash")
                                    }
                                    .buttonStyle(.borderless)
                                    .disabled(isCleaningWorktree)
                                    .accessibilityLabel("Clean up worktree")
                                }
                            }
                        }
                    }
                }

                if let repos = targets?.repos, !repos.isEmpty {
                    Section("Repositories") {
                        ForEach(repos, id: \.key) { repo in
                            let matchingLocation = repo.locations.first {
                                $0.hostId == selectedHost?.hostId
                            } ?? repo.locations.first
                            if let loc = matchingLocation {
                                Button {
                                    selectedHostId = loc.hostId
                                    cwdInput = loc.path
                                    syncDefaultsForHost()
                                } label: {
                                    HStack {
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(repo.name)
                                                .font(.subheadline.weight(.medium))
                                                .foregroundStyle(.primary)
                                            Text(loc.path)
                                                .font(.caption)
                                                .foregroundStyle(.secondary)
                                                .lineLimit(1)
                                        }
                                        Spacer()
                                        if let branch = loc.branch, !branch.isEmpty {
                                            Text(branch)
                                                .font(.caption2.monospaced())
                                                .foregroundStyle(.secondary)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(palette.canvas)
            .tint(palette.primary)
            .overlay {
                if isLoading && targets == nil {
                    ProgressView("Loading hosts & repositories…")
                }
            }
            .navigationTitle("New Session")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(isLaunching ? "Starting…" : "Start") {
                        Task { await startSession() }
                    }
                    .disabled(isLaunching || isCleaningWorktree)
                }
            }
            .confirmationDialog(
                "Clean Up Worktree",
                isPresented: Binding(
                    get: { pendingCleanupWorktree != nil },
                    set: { if !$0 { pendingCleanupWorktree = nil } }
                ),
                presenting: pendingCleanupWorktree
            ) { wt in
                if wt.isDirty {
                    Button("Force Remove Dirty Worktree", role: .destructive) {
                        Task { await performWorktreeCleanup(wt, deleteBranch: false, force: true) }
                    }
                } else {
                    Button("Remove Worktree & Branch", role: .destructive) {
                        Task { await performWorktreeCleanup(wt, deleteBranch: true, force: false) }
                    }
                    Button("Remove Worktree Only", role: .destructive) {
                        Task { await performWorktreeCleanup(wt, deleteBranch: false, force: false) }
                    }
                }
                Button("Cancel", role: .cancel) {
                    pendingCleanupWorktree = nil
                }
            } message: { wt in
                let name = WorktreeDisplayHelper.displayTitle(for: wt)
                Text(
                    wt.isDirty
                        ? "Worktree \"\(name)\" has uncommitted changes. Force removing will discard them."
                        : "Remove worktree \"\(name)\" at \(wt.path)?"
                )
            }
            .task {
                await loadLaunchTargets()
            }
            .task(id: "\(selectedHost?.hostId ?? "")|\(cwdInput)") {
                await probeWorktreesForCurrentCwd()
            }
        }
    }

    private func startSession() async {
        launchError = nil
        isLaunching = true
        defer { isLaunching = false }

        let host = selectedHost
        var targetCwd = cwdInput
        var createdWorktree: GitWorktreeInfo?

        if isolateWorktree && (host?.isSelf ?? true), let activeHost = store.activeHost {
            let res = await WorktreeClient.shared.createWorktree(
                wsUrl: activeHost.baseUrl,
                token: store.activeToken,
                cwd: cwdInput,
                branch: worktreeBranchInput,
                baseRef: worktreeBaseRefInput
            )
            switch res {
            case .success(let wt):
                createdWorktree = wt
                targetCwd = wt.path
            case .failure(let err):
                launchError = err.localizedDescription
                return
            }
        }

        let errorMessage = await store.launchNewSession(
            hostId: host?.hostId,
            isSelfHost: host?.isSelf ?? true,
            agentId: selectedAgentId,
            cwd: targetCwd
        )
        if let errorMessage {
            // Roll back freshly created orphaned worktree if launching the session failed.
            if let createdWorktree, let activeHost = store.activeHost {
                _ = await WorktreeClient.shared.cleanupWorktree(
                    wsUrl: activeHost.baseUrl,
                    token: store.activeToken,
                    path: createdWorktree.path,
                    mainRepoPath: createdWorktree.mainRepoPath,
                    deleteBranch: true,
                    force: true
                )
            }
            launchError = errorMessage
        }
    }

    private func performWorktreeCleanup(_ wt: GitWorktreeInfo, deleteBranch: Bool, force: Bool) async {
        guard let activeHost = store.activeHost else { return }
        pendingCleanupWorktree = nil
        isCleaningWorktree = true
        launchError = nil
        let res = await WorktreeClient.shared.cleanupWorktree(
            wsUrl: activeHost.baseUrl,
            token: store.activeToken,
            path: wt.path,
            mainRepoPath: wt.mainRepoPath,
            deleteBranch: deleteBranch,
            force: force
        )
        isCleaningWorktree = false
        switch res {
        case .success:
            if cwdInput == wt.path {
                cwdInput = wt.mainRepoPath
            }
            await probeWorktreesForCurrentCwd()
        case .failure(let err):
            launchError = err.localizedDescription
        }
    }

    private func probeWorktreesForCurrentCwd() async {
        guard isSelfHostSelected, let activeHost = store.activeHost else {
            worktreeProbe = nil
            isolateWorktree = false
            return
        }
        let cleanCwd = cwdInput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanCwd.isEmpty else {
            worktreeProbe = nil
            return
        }
        isProbingWorktrees = true
        let res = await WorktreeClient.shared.listRepoWorktrees(
            wsUrl: activeHost.baseUrl,
            token: store.activeToken,
            cwd: cleanCwd
        )
        isProbingWorktrees = false
        if case .success(let list) = res {
            worktreeProbe = list
            if let defBase = list.defaultBaseRef, !defBase.isEmpty {
                worktreeBaseRefInput = defBase
            }
            if !list.isRepo {
                isolateWorktree = false
            }
        } else {
            worktreeProbe = nil
        }
    }

    private func loadLaunchTargets() async {
        cwdInput = store.activeCwd
        guard let host = store.activeHost else {
            isLoading = false
            return
        }
        let wsUrl = host.baseUrl
        let token = store.activeToken
        async let fetchedTargets = Task.detached {
            coreFetchLaunchTargets(wsUrl: wsUrl, token: token)
        }.value
        async let fetchedHealth = Task.detached {
            coreFetchFleetHealth(wsUrl: wsUrl, token: token, checkUpdates: false) ?? []
        }.value
        let fetched = await fetchedTargets
        fleetHealth = await fetchedHealth
        targets = fetched
        if let fetched {
            selectedHostId = fetched.hosts.first(where: { $0.isSelf })?.hostId ?? fetched.hosts.first?.hostId
            syncDefaultsForHost()
        }
        isLoading = false
    }

    private func syncDefaultsForHost() {
        guard let host = selectedHost else { return }
        if let defCwd = host.defaultCwd, !defCwd.isEmpty, cwdInput == "." {
            cwdInput = defCwd
        }
        let ids = host.agents.map(\.id)
        let defaultId = host.agents.first(where: { $0.isDefault })?.id
        selectedAgentId = coreReconcileSelectedAgentId(
            selectedAgentId: selectedAgentId,
            hostAgentIds: ids,
            hostDefaultAgentId: defaultId,
            isRemoteHost: !host.isSelf,
            activeAgentId: store.activeAgentId,
            fallbackAgentIds: ids
        )
    }
}
