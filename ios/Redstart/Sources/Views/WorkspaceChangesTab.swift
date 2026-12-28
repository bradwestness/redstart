import RedstartCore
import SwiftUI

/// Working-tree Git status & quick actions tab backed by `redstart-core` `/workspace/git*` APIs.
struct WorkspaceChangesTab: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore
    let cwd: String
    let refreshToken: Int
    let onSelectDiff: (String) -> Void
    let onSelectFile: (String) -> Void

    @State private var status: CoreGitStatus?
    @State private var repoMeta: CoreGitRepoMeta?
    @State private var loadFence = SheetLoadFence()
    @State private var loadFailed = false
    @State private var mutationFence = GitMutationFence()
    @State private var lastContext: WorkspaceOperationContext?
    @State private var actionBanner: GitActionBanner?

    @State private var showCommitSheet = false
    @State private var showBranchSheet = false
    @State private var showStashSheet = false
    @State private var showGenerated = false
    @State private var pendingDiscardPath: String?
    @State private var pendingPushPlan: GitPushPlan?

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var liveContext: WorkspaceOperationContext {
        WorkspaceOperationContext(
            epoch: store.connectionEpoch,
            hostId: store.activeHost?.id,
            cwd: WorkspaceFormatters.effectiveCwd(store.activeCwd)
        )
    }

    private var isMutating: Bool { mutationFence.isMutating }

    private var buckets: GitChangeBuckets {
        GitChangeBuckets.partition(status?.files ?? [])
    }

    var body: some View {
        Group {
            if loadFence.isLoading && status == nil {
                VStack(spacing: 12) {
                    ProgressView()
                    Text("Checking Git status…")
                        .font(.subheadline)
                        .foregroundStyle(palette.secondaryText)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if loadFailed && status == nil {
                ContentUnavailableView {
                    Label("Unable to Load Git Status", systemImage: "exclamationmark.triangle")
                } description: {
                    Text("Check that the host is connected and reachable.")
                } actions: {
                    Button("Retry") {
                        Task { await loadGitState() }
                    }
                    .buttonStyle(.borderedProminent)
                }
            } else if let status, !status.isRepo {
                ContentUnavailableView(
                    "Not a Git Repository",
                    systemImage: "folder.badge.questionmark",
                    description: Text("Switch to the Files tab to browse files in this workspace.")
                )
            } else if let status {
                changesList(status: status)
            }
        }
        .task(id: "\(liveContext.taskKey):\(refreshToken)") {
            await loadGitState()
        }
        .sheet(isPresented: $showCommitSheet) {
            let genStaged = buckets.generated.filter(\.canUnstage).count
            let genUntracked = buckets.generated.filter(\.isUntrackedFile).count
            let genUnstaged = buckets.generated.count - genStaged - genUntracked
            GitCommitSheet(
                stagedCount: buckets.staged.count + genStaged,
                unstagedCount: buckets.unstaged.count + genUnstaged,
                untrackedCount: buckets.untracked.count + genUntracked
            ) { message, stageAll in
                await runGitMutation { wsUrl, token, cwd in
                    try coreGitCommit(
                        wsUrl: wsUrl,
                        token: token,
                        cwd: cwd,
                        message: message,
                        stageAll: stageAll
                    )
                }
            }
        }
        .sheet(isPresented: $showBranchSheet) {
            if let repoMeta {
                GitBranchSheet(meta: repoMeta) { action, name in
                    await runGitMutation { wsUrl, token, cwd in
                        try coreGitBranch(
                            wsUrl: wsUrl,
                            token: token,
                            cwd: cwd,
                            action: action,
                            name: name
                        )
                    }
                }
            }
        }
        .sheet(isPresented: $showStashSheet) {
            if let repoMeta {
                GitStashSheet(meta: repoMeta) { action, message, includeUntracked, stashRef, confirmed in
                    await runGitMutation { wsUrl, token, cwd in
                        try coreGitStash(
                            wsUrl: wsUrl,
                            token: token,
                            cwd: cwd,
                            action: action,
                            message: message,
                            includeUntracked: includeUntracked,
                            stashRef: stashRef,
                            confirmed: confirmed
                        )
                    }
                }
            }
        }
        .alert(
            "Discard Changes?",
            isPresented: Binding(
                get: { pendingDiscardPath != nil },
                set: { if !$0 { pendingDiscardPath = nil } }
            ),
            presenting: pendingDiscardPath
        ) { path in
            Button("Discard", role: .destructive) {
                pendingDiscardPath = nil
                Task {
                    _ = await runGitMutation { wsUrl, token, cwd in
                        try coreGitDiscard(wsUrl: wsUrl, token: token, cwd: cwd, paths: [path])
                    }
                }
            }
            Button("Cancel", role: .cancel) {
                pendingDiscardPath = nil
            }
        } message: { path in
            Text("Permanently discard unstaged edits (or delete if untracked) for \(path)?")
        }
        .alert(
            "Push to Remote?",
            isPresented: Binding(
                get: { pendingPushPlan != nil },
                set: { if !$0 { pendingPushPlan = nil } }
            ),
            presenting: pendingPushPlan
        ) { plan in
            Button("Push") {
                pendingPushPlan = nil
                Task {
                    _ = await runGitMutation { wsUrl, token, cwd in
                        try coreGitSync(
                            wsUrl: wsUrl,
                            token: token,
                            cwd: cwd,
                            action: "push",
                            remote: plan.remote,
                            setUpstream: plan.setUpstream,
                            confirmed: true
                        )
                    }
                }
            }
            Button("Cancel", role: .cancel) {
                pendingPushPlan = nil
            }
        } message: { plan in
            Text(plan.confirmationMessage)
        }
    }

    private func changesList(status: CoreGitStatus) -> some View {
        List {
            Section {
                WorkspaceRepoToolbar(
                    status: status,
                    repoMeta: repoMeta,
                    isMutating: isMutating,
                    isClean: buckets.isEmpty,
                    palette: palette,
                    onOpenBranches: { if !isMutating, repoMeta != nil { showBranchSheet = true } },
                    onOpenCommit: { if !isMutating { showCommitSheet = true } },
                    onFetch: {
                        Task {
                            _ = await runGitMutation { wsUrl, token, cwd in
                                try coreGitSync(
                                    wsUrl: wsUrl,
                                    token: token,
                                    cwd: cwd,
                                    action: "fetch",
                                    remote: nil,
                                    setUpstream: false,
                                    confirmed: false
                                )
                            }
                        }
                    },
                    onPull: {
                        Task {
                            _ = await runGitMutation { wsUrl, token, cwd in
                                try coreGitSync(
                                    wsUrl: wsUrl,
                                    token: token,
                                    cwd: cwd,
                                    action: "pull",
                                    remote: nil,
                                    setUpstream: false,
                                    confirmed: false
                                )
                            }
                        }
                    },
                    onRequestPush: {
                        guard !isMutating, let repoMeta else { return }
                        pendingPushPlan = GitPushPlan.resolve(meta: repoMeta, fallbackBranch: status.branch)
                    },
                    onOpenStash: { if !isMutating, repoMeta != nil { showStashSheet = true } }
                )
            }
            .listRowBackground(palette.elevatedSurface)

            if let banner = actionBanner {
                Section {
                    WorkspaceActionBannerView(banner: banner, palette: palette) {
                        actionBanner = nil
                    }
                }
                .listRowBackground(banner.ok ? palette.okText.opacity(0.10) : palette.errText.opacity(0.10))
            }

            if buckets.isEmpty {
                Section {
                    HStack(spacing: 10) {
                        Image(systemName: "checkmark.circle.fill")
                            .foregroundStyle(palette.okText)
                        Text("Working tree is clean.")
                            .font(.subheadline)
                            .foregroundStyle(palette.secondaryText)
                    }
                    .padding(.vertical, 8)
                }
                .listRowBackground(palette.elevatedSurface)
            } else {
                let hasGenerated = !buckets.generated.isEmpty
                if !buckets.staged.isEmpty {
                    let paths = buckets.staged.map(\.file.path)
                    changeSection(title: "Staged (\(buckets.staged.count))", items: buckets.staged, bulkTitle: "Unstage All") {
                        Task {
                            _ = await runGitMutation { wsUrl, token, cwd in
                                try coreGitUnstage(wsUrl: wsUrl, token: token, cwd: cwd, paths: hasGenerated ? paths : [], all: !hasGenerated)
                            }
                        }
                    }
                }

                if !buckets.unstaged.isEmpty {
                    let paths = buckets.unstaged.map(\.file.path)
                    changeSection(title: "Changes (\(buckets.unstaged.count))", items: buckets.unstaged, bulkTitle: "Stage All") {
                        Task {
                            _ = await runGitMutation { wsUrl, token, cwd in
                                try coreGitStage(wsUrl: wsUrl, token: token, cwd: cwd, paths: hasGenerated ? paths : [], all: !hasGenerated)
                            }
                        }
                    }
                }

                if !buckets.untracked.isEmpty {
                    let paths = buckets.untracked.map(\.file.path)
                    changeSection(title: "Untracked (\(buckets.untracked.count))", items: buckets.untracked, bulkTitle: "Stage All") {
                        Task {
                            _ = await runGitMutation { wsUrl, token, cwd in
                                try coreGitStage(wsUrl: wsUrl, token: token, cwd: cwd, paths: paths, all: false)
                            }
                        }
                    }
                }

                if hasGenerated {
                    let genPaths = buckets.generated.map(\.file.path)
                    let genAllStaged = buckets.allGeneratedStaged
                    changeSection(
                        title: "\(buckets.generatedSectionTitle) (\(buckets.generated.count))",
                        items: showGenerated ? buckets.generated : [],
                        bulkTitle: genAllStaged ? "Unstage All" : "Stage All",
                        collapsibleExpanded: showGenerated,
                        onToggleCollapse: { showGenerated.toggle() }
                    ) {
                        Task {
                            _ = await runGitMutation { wsUrl, token, cwd in
                                if genAllStaged {
                                    try coreGitUnstage(wsUrl: wsUrl, token: token, cwd: cwd, paths: genPaths, all: false)
                                } else {
                                    try coreGitStage(wsUrl: wsUrl, token: token, cwd: cwd, paths: genPaths, all: false)
                                }
                            }
                        }
                    }
                }
            }
        }
        .listStyle(.insetGrouped)
        .scrollContentBackground(.hidden)
    }

    private func changeSection(
        title: String,
        items: [GitChangeRowItem],
        bulkTitle: String,
        collapsibleExpanded: Bool? = nil,
        onToggleCollapse: (() -> Void)? = nil,
        onBulk: @escaping () -> Void
    ) -> some View {
        Section {
            ForEach(items) { row in
                WorkspaceGitChangeRow(
                    item: row,
                    isMutating: isMutating,
                    palette: palette,
                    onOpenPreview: {
                        if row.isUntrackedFile {
                            onSelectFile(row.file.path)
                        } else {
                            onSelectDiff(row.file.path)
                        }
                    },
                    onToggleStage: {
                        let path = row.file.path
                        Task {
                            if row.canUnstage {
                                _ = await runGitMutation { wsUrl, token, cwd in
                                    try coreGitUnstage(wsUrl: wsUrl, token: token, cwd: cwd, paths: [path], all: false)
                                }
                            } else {
                                _ = await runGitMutation { wsUrl, token, cwd in
                                    try coreGitStage(wsUrl: wsUrl, token: token, cwd: cwd, paths: [path], all: false)
                                }
                            }
                        }
                    },
                    onRequestDiscard: {
                        guard !isMutating else { return }
                        pendingDiscardPath = row.file.path
                    }
                )
            }
        } header: {
            HStack {
                if let expanded = collapsibleExpanded, let onToggleCollapse {
                    Button(action: onToggleCollapse) {
                        HStack(spacing: 4) {
                            Image(systemName: expanded ? "chevron.down" : "chevron.right")
                                .font(.caption2.weight(.semibold))
                            Text(title)
                                .font(.caption2.weight(.semibold))
                        }
                    }
                    .buttonStyle(.plain)
                } else {
                    Text(title)
                        .font(.caption2.weight(.semibold))
                }
                Spacer()
                Button(bulkTitle, action: onBulk)
                    .font(.caption2.weight(.semibold))
                    .textCase(nil)
                    .disabled(isMutating)
            }
        }
    }

    private func resetForContextChange() {
        mutationFence.resetForContextChange()
        status = nil
        repoMeta = nil
        loadFailed = false
        actionBanner = nil
        showCommitSheet = false
        showBranchSheet = false
        showStashSheet = false
        showGenerated = false
        pendingDiscardPath = nil
        pendingPushPlan = nil
    }

    private func loadGitState(for targetContext: WorkspaceOperationContext? = nil) async {
        let context = targetContext ?? liveContext
        if lastContext != nil && lastContext != context {
            resetForContextChange()
        }
        lastContext = context

        guard let host = store.activeHost, host.id == context.hostId else {
            loadFailed = true
            loadFence.isLoading = false
            return
        }
        let seq = loadFence.beginLoad()
        let wsUrl = host.baseUrl
        let token = store.activeToken
        let targetCwd = context.cwd

        async let statusTask: CoreGitStatus? = Task.detached {
            coreFetchGitStatus(wsUrl: wsUrl, token: token, cwd: targetCwd)
        }.value
        async let metaTask: CoreGitRepoMeta? = Task.detached {
            try? coreFetchGitRepoMeta(wsUrl: wsUrl, token: token, cwd: targetCwd)
        }.value

        let (fetchedStatus, fetchedMeta) = await (statusTask, metaTask)
        guard !Task.isCancelled, liveContext == context else {
            loadFence.abortIfCurrent(seq: seq)
            return
        }
        guard loadFence.finishIfCurrent(seq: seq) else { return }

        if let fetchedStatus {
            status = fetchedStatus
            repoMeta = fetchedMeta
            loadFailed = false
        } else {
            loadFailed = true
        }
    }

    private func runGitMutation(
        _ operation: @escaping @Sendable (_ wsUrl: String, _ token: String?, _ cwd: String) throws -> CoreGitActionResult
    ) async -> GitActionBanner {
        let startedContext = liveContext
        guard let host = store.activeHost, host.id == startedContext.hostId else {
            let banner = GitActionBanner.failure("No active host connected.")
            actionBanner = banner
            return banner
        }
        guard startedContext.cwd == cwd else {
            return GitActionBanner.failure("Workspace changed before the Git action started.")
        }
        guard let mutationToken = mutationFence.tryBegin() else {
            return GitActionBanner.failure("Another Git action is already in progress.")
        }
        defer {
            mutationFence.release(token: mutationToken)
        }

        let wsUrl = host.baseUrl
        let token = store.activeToken
        let targetCwd = startedContext.cwd

        let outcome: GitActionBanner = await Task.detached {
            do {
                let res = try operation(wsUrl, token, targetCwd)
                return GitActionBanner.from(result: res)
            } catch {
                return GitActionBanner.failure(RedstartErrorFormatter.describe(error))
            }
        }.value

        guard mutationFence.isCurrent(
            token: mutationToken,
            startedContext: startedContext,
            currentContext: liveContext
        ) else {
            return outcome
        }

        await loadGitState(for: startedContext)

        guard mutationFence.finish(
            token: mutationToken,
            startedContext: startedContext,
            currentContext: liveContext
        ) else {
            return outcome
        }

        actionBanner = outcome
        return outcome
    }
}
