import RedstartCore
import SwiftUI

/// Session-scoped Dynamic Agent Panels sheet backed by `coreFetchSessionPanels`,
/// `coreInvokePanelAction`, `coreTogglePanelChecklist`, and `coreDismissSessionPanel`.
struct DynamicPanelsSheet: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dismiss) private var dismiss

    @Bindable var store: RedstartAppStore

    @State private var panels: [CoreSessionPanel] = []
    @State private var loadFence = SheetLoadFence()
    @State private var mutationFence = PanelMutationFence()
    @State private var loadFailed = false
    @State private var isDismissed = false
    @State private var feedback: PanelActionFeedback?
    @State private var pendingActionConfirm: PendingPanelAction?
    @State private var pendingDismissPanel: PendingPanelDismiss?

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var effectiveCwd: String {
        WorkspaceFormatters.effectiveCwd(store.activeCwd)
    }

    private var currentContext: PanelSessionContext? {
        guard let hostId = store.activeHost?.id, let sessionId = store.activeSessionId else {
            return nil
        }
        return PanelSessionContext(
            epoch: store.connectionEpoch,
            hostId: hostId,
            sessionId: sessionId,
            cwd: effectiveCwd
        )
    }

    private var sessionTaskKey: String {
        "\(store.connectionEpoch):\(store.activeHost?.id ?? ""):\(store.activeSessionId ?? ""):\(effectiveCwd)"
    }

    private var liveRefreshInterval: UInt32 {
        PanelStyleHelpers.minimumRefreshIntervalSeconds(for: panels) ?? 0
    }

    private var liveRefreshTaskKey: String {
        "\(sessionTaskKey):\(liveRefreshInterval)"
    }

    var body: some View {
        NavigationStack {
            Group {
                if store.activeSessionId == nil {
                    ContentUnavailableView(
                        "No Active Session",
                        systemImage: "rectangle.3.group",
                        description: Text("Open a session to view live interactive panels created by your agent.")
                    )
                } else if loadFence.isLoading && panels.isEmpty {
                    VStack(spacing: 12) {
                        ProgressView()
                        Text("Loading panels…")
                            .font(.subheadline)
                            .foregroundStyle(palette.secondaryText)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if loadFailed && panels.isEmpty {
                    ContentUnavailableView {
                        Label("Unable to Load Panels", systemImage: "exclamationmark.triangle")
                    } description: {
                        Text("Check that the host is connected and reachable.")
                    } actions: {
                        Button("Retry") {
                            Task { await loadPanels() }
                        }
                        .buttonStyle(.borderedProminent)
                    }
                } else if panels.isEmpty {
                    ContentUnavailableView(
                        "No Active Panels",
                        systemImage: "rectangle.3.group",
                        description: Text(
                            "Agents can publish live metrics, checklists, tables, and quick actions here for the current session."
                        )
                    )
                } else {
                    panelsList
                }
            }
            .background(palette.canvas)
            .navigationTitle("Agent Panels")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button {
                        Task { await loadPanels() }
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                    .disabled(loadFence.isLoading || mutationFence.isMutating || store.activeSessionId == nil)
                    .accessibilityLabel("Refresh Panels")
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .onAppear {
            isDismissed = false
        }
        .onDisappear {
            isDismissed = true
            loadFence.invalidatePending()
            loadFence.isLoading = false
            mutationFence.reset()
            pendingActionConfirm = nil
            pendingDismissPanel = nil
        }
        .task(id: sessionTaskKey) {
            loadFence.invalidatePending()
            mutationFence.reset()
            panels = []
            feedback = nil
            loadFailed = false
            pendingActionConfirm = nil
            pendingDismissPanel = nil
            await loadPanels()
        }
        .task(id: liveRefreshTaskKey) {
            let interval = liveRefreshInterval
            guard interval > 0, currentContext != nil else { return }
            await runLiveRefreshLoop(intervalSeconds: interval)
        }
        .alert(
            pendingActionConfirm?.action.label ?? "Confirm Action",
            isPresented: Binding(
                get: { pendingActionConfirm != nil },
                set: { if !$0 { pendingActionConfirm = nil } }
            ),
            presenting: pendingActionConfirm
        ) { pending in
            Button("Confirm") {
                pendingActionConfirm = nil
                Task {
                    await executeAction(
                        panelId: pending.panelId,
                        action: pending.action,
                        value: pending.value,
                        expectedContext: pending.context
                    )
                }
            }
            Button("Cancel", role: .cancel) {
                pendingActionConfirm = nil
            }
        } message: { pending in
            Text(pending.action.confirmPrompt ?? "Run this panel action?")
        }
        .alert(
            "Dismiss Panel?",
            isPresented: Binding(
                get: { pendingDismissPanel != nil },
                set: { if !$0 { pendingDismissPanel = nil } }
            ),
            presenting: pendingDismissPanel
        ) { pending in
            Button("Dismiss", role: .destructive) {
                pendingDismissPanel = nil
                Task { await dismissPanel(pending.panel, expectedContext: pending.context) }
            }
            Button("Cancel", role: .cancel) {
                pendingDismissPanel = nil
            }
        } message: { pending in
            Text("Remove '\(pending.panel.title)' from this session?")
        }
    }

    private var panelsList: some View {
        ScrollView {
            LazyVStack(spacing: 12) {
                if let feedback {
                    DynamicPanelFeedbackBanner(
                        feedback: feedback,
                        palette: palette,
                        onDismissBanner: { self.feedback = nil },
                        onUsePrompt: { prompt in
                            store.composerText = prompt
                            dismiss()
                        }
                    )
                }
                ForEach(panels, id: \.panelId) { panel in
                    panelCard(panel)
                }
            }
            .padding(14)
        }
    }

    private func panelCard(_ panel: CoreSessionPanel) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: PanelStyleHelpers.sfSymbol(for: panel.icon))
                    .foregroundStyle(palette.primary)
                    .font(.headline)
                    .padding(.top, 2)
                VStack(alignment: .leading, spacing: 2) {
                    Text(panel.title)
                        .font(.headline)
                        .foregroundStyle(palette.primaryText)
                    if let subtitle = panel.subtitle, !subtitle.isEmpty {
                        Text(subtitle)
                            .font(.caption)
                            .foregroundStyle(palette.secondaryText)
                    }
                }
                Spacer()
                if let refresh = panel.liveRefreshSecs, refresh > 0 {
                    Text("Live · \(refresh)s")
                        .font(.caption2.monospacedDigit().weight(.semibold))
                        .foregroundStyle(palette.okText)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 3)
                        .background(palette.okText.opacity(0.12), in: Capsule())
                }
                Button {
                    if let ctx = currentContext {
                        pendingDismissPanel = PendingPanelDismiss(panel: panel, context: ctx)
                    }
                } label: {
                    Image(systemName: "xmark")
                        .font(.caption)
                        .foregroundStyle(palette.secondaryText)
                }
                .buttonStyle(.plain)
                .disabled(mutationFence.isMutating)
                .accessibilityLabel("Dismiss \(panel.title)")
            }

            if let liveError = panel.liveError, !liveError.isEmpty {
                HStack(spacing: 6) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .foregroundStyle(palette.warnText)
                    Text(liveError)
                        .font(.caption2)
                        .foregroundStyle(palette.warnText)
                }
            }

            let allBlocks = panel.liveBlocks + panel.blocks
            ForEach(Array(allBlocks.enumerated()), id: \.offset) { _, block in
                DynamicPanelBlockView(
                    panelId: panel.panelId,
                    block: block,
                    isBusy: mutationFence.isMutating,
                    textSize: store.chatTextSize,
                    palette: palette,
                    hostBaseUrl: store.activeHost?.baseUrl,
                    authToken: store.activeToken,
                    diagramCacheEpoch: store.diagramCacheEpoch,
                    onToggleChecklist: { checklistId, itemId, checked in
                        Task {
                            await toggleChecklist(
                                panelId: panel.panelId,
                                checklistId: checklistId,
                                itemId: itemId,
                                checked: checked
                            )
                        }
                    },
                    onInvokeAction: { action, value in
                        if let prompt = action.confirmPrompt,
                           !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                            if let ctx = currentContext {
                                pendingActionConfirm = PendingPanelAction(
                                    panelId: panel.panelId,
                                    action: action,
                                    value: value,
                                    context: ctx
                                )
                            }
                        } else {
                            Task {
                                await executeAction(
                                    panelId: panel.panelId,
                                    action: action,
                                    value: value,
                                    expectedContext: nil
                                )
                            }
                        }
                    }
                )
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 14))
        .overlay(RoundedRectangle(cornerRadius: 14).stroke(palette.hairline, lineWidth: 1))
    }

    private func revalidatePendingAlerts() {
        let ctx = currentContext
        if let pending = pendingActionConfirm, !pending.isValid(in: panels, currentContext: ctx) {
            pendingActionConfirm = nil
        }
        if let pending = pendingDismissPanel, !pending.isValid(in: panels, currentContext: ctx) {
            pendingDismissPanel = nil
        }
    }

    private func loadPanels() async {
        guard !isDismissed, let host = store.activeHost, let ctx = currentContext else {
            loadFence.isLoading = false
            return
        }
        let seq = loadFence.beginLoad()
        let wsUrl = host.baseUrl
        let token = store.activeToken

        let fetched = await Task.detached {
            coreFetchSessionPanels(wsUrl: wsUrl, token: token, sessionId: ctx.sessionId, cwd: ctx.cwd)
        }.value

        guard !Task.isCancelled, !isDismissed, currentContext == ctx else {
            loadFence.abortIfCurrent(seq: seq)
            return
        }
        guard loadFence.finishIfCurrent(seq: seq) else { return }

        if let fetched {
            panels = PanelStyleHelpers.sortedPanels(fetched)
            loadFailed = false
            revalidatePendingAlerts()
        } else {
            loadFailed = true
        }
    }

    private func runLiveRefreshLoop(intervalSeconds: UInt32) async {
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(Int(intervalSeconds)))
            guard !Task.isCancelled, !isDismissed else { return }
            if !mutationFence.isMutating && !loadFence.isLoading {
                await loadPanels()
            }
        }
    }

    private func toggleChecklist(
        panelId: String,
        checklistId: String,
        itemId: String,
        checked: Bool
    ) async {
        guard !isDismissed,
              let host = store.activeHost,
              let ctx = currentContext,
              let tokenId = mutationFence.begin()
        else { return }
        defer { _ = mutationFence.finish(token: tokenId) }

        let wsUrl = host.baseUrl
        let token = store.activeToken
        let agentId = store.activeAgentId

        let outcome = await Task.detached {
            coreTogglePanelChecklist(
                wsUrl: wsUrl,
                token: token,
                sessionId: ctx.sessionId,
                panelId: panelId,
                checklistId: checklistId,
                itemId: itemId,
                checked: checked,
                agentId: agentId,
                cwd: ctx.cwd
            )
        }.value

        guard !isDismissed, currentContext == ctx, mutationFence.isActive(token: tokenId) else {
            return
        }
        feedback = PanelActionFeedback.from(outcome: outcome)
        await loadPanels()
    }

    private func executeAction(
        panelId: String,
        action: CorePanelAction,
        value: String?,
        expectedContext: PanelSessionContext?
    ) async {
        guard !isDismissed,
              let host = store.activeHost,
              let ctx = currentContext,
              expectedContext == nil || expectedContext == ctx,
              let tokenId = mutationFence.begin()
        else { return }
        defer { _ = mutationFence.finish(token: tokenId) }

        let wsUrl = host.baseUrl
        let token = store.activeToken
        let agentId = store.activeAgentId

        let outcome = await Task.detached {
            coreInvokePanelAction(
                wsUrl: wsUrl,
                token: token,
                sessionId: ctx.sessionId,
                panelId: panelId,
                actionId: action.id,
                value: value,
                agentId: agentId,
                cwd: ctx.cwd
            )
        }.value

        guard !isDismissed, currentContext == ctx, mutationFence.isActive(token: tokenId) else {
            return
        }
        feedback = PanelActionFeedback.from(outcome: outcome)
        await loadPanels()
    }

    private func dismissPanel(_ panel: CoreSessionPanel, expectedContext: PanelSessionContext) async {
        guard !isDismissed,
              let host = store.activeHost,
              let ctx = currentContext,
              ctx == expectedContext,
              panel.sessionId.isEmpty || panel.sessionId == ctx.sessionId,
              let tokenId = mutationFence.begin()
        else { return }
        defer { _ = mutationFence.finish(token: tokenId) }

        let wsUrl = host.baseUrl
        let token = store.activeToken
        let pid = panel.panelId

        let ok = await Task.detached {
            coreDismissSessionPanel(wsUrl: wsUrl, token: token, sessionId: ctx.sessionId, panelId: pid)
        }.value

        guard !isDismissed, currentContext == ctx, mutationFence.isActive(token: tokenId) else {
            return
        }
        if ok {
            PanelStyleHelpers.applyLocalDismiss(
                panelId: pid,
                panels: &panels,
                loadFence: &loadFence,
                loadFailed: &loadFailed
            )
            revalidatePendingAlerts()
        } else {
            feedback = PanelActionFeedback(
                ok: false,
                message: "Could not dismiss panel.",
                suggestedPrompt: nil,
                suggestedCommand: nil
            )
        }
    }
}
