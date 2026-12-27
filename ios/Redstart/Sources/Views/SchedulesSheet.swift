import RedstartCore
import SwiftUI

/// Fleet-aware Scheduled Tasks sheet backed by `coreFetchSchedules`, `coreSaveSchedule`,
/// `coreDeleteSchedule`, `coreRunScheduleNow`, and `/api/fleet/schedules` endpoints.
struct SchedulesSheet: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dismiss) private var dismiss

    @Bindable var store: RedstartAppStore

    @State private var scope: FleetScopeChoice = .local
    @State private var localTasks: [CoreScheduledTask] = []
    @State private var fleetResult: CoreFleetSchedulesResult?
    @State private var loadFence = SheetLoadFence()
    @State private var mutationFence = ScheduleMutationFence()
    @State private var loadFailed = false
    @State private var isDismissed = false
    @State private var loadedHostId: String?
    @State private var loadedEpoch: UInt64?
    @State private var actionNotice: (ok: Bool, text: String)?

    @State private var editorTarget: ScheduleEditorTarget?
    @State private var pendingDeleteTask: PendingDeleteSchedule?

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var supportsFleet: Bool {
        store.supportsFleetCapability
    }

    private var effectiveCwd: String {
        WorkspaceFormatters.effectiveCwd(store.activeCwd)
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                if supportsFleet {
                    Picker("Scope", selection: $scope) {
                        ForEach(FleetScopeChoice.allCases) { item in
                            Text(item.label).tag(item)
                        }
                    }
                    .pickerStyle(.segmented)
                    .disabled(mutationFence.isMutating)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .background(palette.chromeSurface)
                    Divider().overlay(palette.hairline)
                }

                contentBody
            }
            .background(palette.canvas)
            .navigationTitle("Scheduled Tasks")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItemGroup(placement: .topBarLeading) {
                    Button {
                        if let hostId = store.activeHost?.id {
                            editorTarget = ScheduleEditorTarget(hostId: hostId, existing: nil)
                        }
                    } label: {
                        Image(systemName: "plus")
                    }
                    .disabled(mutationFence.isMutating || store.activeHost == nil)
                    .accessibilityLabel("New Schedule")

                    Button {
                        Task { await loadSchedules() }
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                    .disabled(loadFence.isLoading || mutationFence.isMutating)
                    .accessibilityLabel("Refresh Schedules")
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
            mutationFence.reset()
            pendingDeleteTask = nil
        }
        .task(id: "\(store.connectionEpoch):\(store.activeHost?.id ?? ""):\(scope.rawValue)") {
            let hostId = store.activeHost?.id
            let epoch = store.connectionEpoch
            if loadedHostId != hostId {
                loadedHostId = hostId
                loadedEpoch = epoch
                mutationFence.reset()
                loadFence.invalidatePending()
                localTasks = []
                fleetResult = nil
                loadFailed = false
                actionNotice = nil
                pendingDeleteTask = nil
                editorTarget = nil
            } else if loadedEpoch != epoch {
                loadedEpoch = epoch
                mutationFence.reset()
                loadFence.invalidatePending()
                loadFailed = false
                pendingDeleteTask = nil
            } else {
                loadFence.invalidatePending()
                loadFailed = false
            }
            await loadSchedules()
        }
        .sheet(item: $editorTarget) { target in
            ScheduleEditorSheet(
                existing: target.existing,
                defaultCwd: effectiveCwd,
                defaultAgentId: store.activeAgentId,
                availableAgents: store.unifiedAgents
            ) { draft in
                await saveLocalSchedule(expectedHostId: target.hostId, draft: draft)
            }
        }
        .alert(
            "Delete Schedule?",
            isPresented: Binding(
                get: { pendingDeleteTask != nil },
                set: { if !$0 { pendingDeleteTask = nil } }
            ),
            presenting: pendingDeleteTask
        ) { pending in
            Button("Delete", role: .destructive) {
                pendingDeleteTask = nil
                Task { await deleteLocalSchedule(pending) }
            }
            Button("Cancel", role: .cancel) {
                pendingDeleteTask = nil
            }
        } message: { pending in
            Text("Permanently remove scheduled task '\(pending.task.name)'?")
        }
    }

    @ViewBuilder
    private var contentBody: some View {
        let isEmpty = (scope == .all && supportsFleet)
            ? (fleetResult?.schedules.isEmpty ?? true)
            : localTasks.isEmpty

        if isEmpty {
            SchedulesPlaceholderView(
                isLoading: loadFence.isLoading,
                loadFailed: loadFailed,
                canCreate: !mutationFence.isMutating && store.activeHost != nil,
                palette: palette,
                onRetry: { Task { await loadSchedules() } },
                onCreate: {
                    if let hostId = store.activeHost?.id {
                        editorTarget = ScheduleEditorTarget(hostId: hostId, existing: nil)
                    }
                }
            )
        } else {
            SchedulesListView(
                showFleet: scope == .all && supportsFleet,
                fleetResult: fleetResult,
                localTasks: localTasks,
                localHostId: store.activeHost?.serverHostId ?? store.activeHost?.id ?? "",
                localHostName: store.activeHost?.name,
                isMutating: mutationFence.isMutating,
                actionNotice: actionNotice,
                palette: palette,
                onDismissNotice: { actionNotice = nil },
                onToggleEnabled: { task, hostId, isSelf, newValue in
                    Task {
                        await toggleSchedule(task: task, hostId: hostId, isSelf: isSelf, enabled: newValue)
                    }
                },
                onRunNow: { task, hostId, isSelf in
                    Task { await runScheduleNow(task: task, hostId: hostId, isSelf: isSelf) }
                },
                onOpenLastRun: { task, hostId, hostName, isSelf, sid in
                    _ = store.jumpToFleetOrLocalSession(
                        hostId: isSelf ? nil : hostId,
                        hostName: hostName,
                        hostWsUrl: nil,
                        agentId: task.agentId,
                        sessionId: sid,
                        cwd: task.cwd,
                        title: task.name,
                        isSelf: isSelf
                    )
                },
                onEdit: { task in
                    if let hostId = store.activeHost?.id {
                        editorTarget = ScheduleEditorTarget(hostId: hostId, existing: task)
                    }
                },
                onDelete: { task in
                    if let hostId = store.activeHost?.id {
                        pendingDeleteTask = PendingDeleteSchedule(
                            task: task,
                            hostId: hostId,
                            epoch: store.connectionEpoch
                        )
                    }
                }
            )
        }
    }

    private func isContextValid(epoch: UInt64, hostId: String) -> Bool {
        !isDismissed && store.connectionEpoch == epoch && store.activeHost?.id == hostId
    }

    private func loadSchedules() async {
        guard !isDismissed, let host = store.activeHost else {
            loadFailed = true
            loadFence.isLoading = false
            return
        }
        let seq = loadFence.beginLoad()
        let epoch = store.connectionEpoch
        let hostId = host.id
        let expectedScope = scope
        let wsUrl = host.baseUrl
        let token = store.activeToken
        let loadFleet = expectedScope == .all && supportsFleet

        enum FetchPayload: Sendable {
            case fleet(CoreFleetSchedulesResult?)
            case local([CoreScheduledTask]?)
        }

        let payload: FetchPayload = await Task.detached {
            loadFleet
                ? .fleet(coreFetchFleetSchedules(wsUrl: wsUrl, token: token))
                : .local(coreFetchSchedules(wsUrl: wsUrl, token: token))
        }.value

        guard !Task.isCancelled, isContextValid(epoch: epoch, hostId: hostId), scope == expectedScope else {
            loadFence.abortIfCurrent(seq: seq)
            return
        }
        guard loadFence.finishIfCurrent(seq: seq) else { return }

        switch payload {
        case .fleet(let fetched):
            if let fetched {
                fleetResult = fetched
                loadFailed = false
                if let pending = pendingDeleteTask,
                   !fetched.schedules.contains(where: { $0.isSelf && $0.task.id == pending.task.id })
                {
                    pendingDeleteTask = nil
                }
            } else {
                loadFailed = true
            }
        case .local(let fetched):
            if let fetched {
                localTasks = fetched
                loadFailed = false
                if let pending = pendingDeleteTask,
                   !fetched.contains(where: { $0.id == pending.task.id })
                {
                    pendingDeleteTask = nil
                }
            } else {
                loadFailed = true
            }
        }
    }

    private func saveLocalSchedule(expectedHostId: String, draft: ScheduleSaveDraft) async -> String? {
        guard !isDismissed, let host = store.activeHost, host.id == expectedHostId else {
            return ScheduleMutationFence.contextChangedWhileSavingMessage
        }
        guard let tokenId = mutationFence.begin() else {
            return "Another schedule update is in progress."
        }
        defer { _ = mutationFence.finish(token: tokenId) }

        let epoch = store.connectionEpoch
        let hostId = host.id
        let wsUrl = host.baseUrl
        let token = store.activeToken

        let result: Result<CoreScheduledTask, Error> = await Task.detached {
            do {
                let saved = try coreSaveSchedule(
                    wsUrl: wsUrl,
                    token: token,
                    id: draft.id,
                    name: draft.name,
                    prompt: draft.prompt,
                    cronExpr: draft.cronExpr,
                    agentId: draft.agentId,
                    cwd: draft.cwd,
                    reuseSession: draft.reuseSession,
                    enabled: draft.enabled
                )
                return .success(saved)
            } catch {
                return .failure(error)
            }
        }.value

        guard isContextValid(epoch: epoch, hostId: hostId), mutationFence.isActive(token: tokenId) else {
            if case .failure(let error) = result {
                return RedstartErrorFormatter.describe(error)
            }
            return ScheduleMutationFence.contextChangedWhileSavingMessage
        }
        switch result {
        case .success:
            actionNotice = (
                true,
                draft.id == nil ? "Created schedule '\(draft.name)'." : "Updated '\(draft.name)'."
            )
            await loadSchedules()
            return nil
        case .failure(let error):
            return RedstartErrorFormatter.describe(error)
        }
    }

    private func runRoutedMutation(
        hostId: String,
        isSelf: Bool,
        successNotice: String?,
        operation: @escaping @Sendable (_ wsUrl: String, _ token: String?, _ remoteHostId: String?) throws -> Void
    ) async {
        guard !isDismissed, let host = store.activeHost else { return }
        let route = ScheduleActionRouter.resolve(
            hostId: hostId,
            isSelf: isSelf,
            selfHostIds: [host.id, host.serverHostId, store.serverHandshake?.hostId],
            selfHostNames: [host.name, store.serverHandshake?.hostName]
        )
        let targetRemoteHostId: String?
        switch route {
        case .local: targetRemoteHostId = nil
        case .remote(let validated): targetRemoteHostId = validated
        case .invalid(let message):
            actionNotice = (false, message)
            return
        }
        guard let tokenId = mutationFence.begin() else { return }
        defer { _ = mutationFence.finish(token: tokenId) }

        let epoch = store.connectionEpoch
        let activeHostId = host.id
        let wsUrl = host.baseUrl
        let token = store.activeToken

        let err: String? = await Task.detached {
            do {
                try operation(wsUrl, token, targetRemoteHostId)
                return nil
            } catch {
                return RedstartErrorFormatter.describe(error)
            }
        }.value

        guard isContextValid(epoch: epoch, hostId: activeHostId), mutationFence.isActive(token: tokenId) else {
            return
        }
        if let err {
            actionNotice = (false, err)
        } else if let successNotice {
            actionNotice = (true, successNotice)
        }
        await loadSchedules()
    }

    private func toggleSchedule(
        task: CoreScheduledTask,
        hostId: String,
        isSelf: Bool,
        enabled: Bool
    ) async {
        await runRoutedMutation(hostId: hostId, isSelf: isSelf, successNotice: nil) { wsUrl, token, remoteId in
            if let remoteId {
                try coreToggleFleetSchedule(
                    wsUrl: wsUrl,
                    token: token,
                    hostId: remoteId,
                    scheduleId: task.id,
                    enabled: enabled
                )
            } else {
                _ = try coreSaveSchedule(
                    wsUrl: wsUrl,
                    token: token,
                    id: task.id,
                    name: task.name,
                    prompt: task.prompt,
                    cronExpr: task.cronExpr,
                    agentId: task.agentId,
                    cwd: task.cwd,
                    reuseSession: task.reuseSession,
                    enabled: enabled
                )
            }
        }
    }

    private func runScheduleNow(
        task: CoreScheduledTask,
        hostId: String,
        isSelf: Bool
    ) async {
        await runRoutedMutation(
            hostId: hostId,
            isSelf: isSelf,
            successNotice: "Triggered '\(task.name)'."
        ) { wsUrl, token, remoteId in
            if let remoteId {
                try coreRunFleetSchedule(
                    wsUrl: wsUrl,
                    token: token,
                    hostId: remoteId,
                    scheduleId: task.id
                )
            } else {
                _ = try coreRunScheduleNow(wsUrl: wsUrl, token: token, id: task.id)
            }
        }
    }

    private func deleteLocalSchedule(_ pending: PendingDeleteSchedule) async {
        guard isContextValid(epoch: pending.epoch, hostId: pending.hostId),
              let host = store.activeHost,
              let tokenId = mutationFence.begin()
        else { return }
        defer { _ = mutationFence.finish(token: tokenId) }

        let wsUrl = host.baseUrl
        let token = store.activeToken
        let taskId = pending.task.id

        let deleted = await Task.detached {
            coreDeleteSchedule(wsUrl: wsUrl, token: token, id: taskId)
        }.value

        guard isContextValid(epoch: pending.epoch, hostId: pending.hostId),
              mutationFence.isActive(token: tokenId)
        else { return }
        actionNotice = deleted
            ? (true, "Deleted '\(pending.task.name)'.")
            : (false, "Could not delete '\(pending.task.name)'.")
        await loadSchedules()
    }
}
