import RedstartCore
import SwiftUI

/// Loading, failure, and empty placeholder views for `SchedulesSheet`.
struct SchedulesPlaceholderView: View {
    let isLoading: Bool
    let loadFailed: Bool
    let canCreate: Bool
    let palette: RedstartPalette
    let onRetry: () -> Void
    let onCreate: () -> Void

    var body: some View {
        if isLoading {
            VStack(spacing: 12) {
                ProgressView()
                Text("Loading schedules…")
                    .font(.subheadline)
                    .foregroundStyle(palette.secondaryText)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if loadFailed {
            ContentUnavailableView {
                Label("Unable to Load Schedules", systemImage: "exclamationmark.triangle")
            } description: {
                Text("Check that the host is connected and reachable.")
            } actions: {
                Button("Retry", action: onRetry)
                    .buttonStyle(.borderedProminent)
            }
        } else {
            ContentUnavailableView {
                Label("No Scheduled Tasks", systemImage: "calendar.badge.clock")
            } description: {
                Text("Create a cron schedule to run recurring agent prompts automatically.")
            } actions: {
                Button("New Schedule", action: onCreate)
                    .buttonStyle(.borderedProminent)
                    .disabled(!canCreate)
            }
        }
    }
}

/// Dismissible status banner shown inside `SchedulesSheet` after schedule mutations or validation errors.
struct ScheduleActionNoticeBanner: View {
    let ok: Bool
    let text: String
    let palette: RedstartPalette
    let onDismiss: () -> Void

    var body: some View {
        Section {
            HStack(spacing: 8) {
                Image(systemName: ok ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                    .foregroundStyle(ok ? palette.okText : palette.errText)
                Text(text)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(ok ? palette.okText : palette.errText)
                Spacer()
                Button(action: onDismiss) {
                    Image(systemName: "xmark")
                        .font(.caption2)
                        .foregroundStyle(palette.secondaryText)
                }
                .buttonStyle(.plain)
            }
        }
        .listRowBackground((ok ? palette.okText : palette.errText).opacity(0.10))
    }
}

/// Grouped schedule list for either fleet-wide or local host tasks.
struct SchedulesListView: View {
    let showFleet: Bool
    let fleetResult: CoreFleetSchedulesResult?
    let localTasks: [CoreScheduledTask]
    let localHostId: String
    let localHostName: String?
    let isMutating: Bool
    let actionNotice: (ok: Bool, text: String)?
    let palette: RedstartPalette
    let onDismissNotice: () -> Void
    let onToggleEnabled: (_ task: CoreScheduledTask, _ hostId: String, _ isSelf: Bool, _ enabled: Bool) -> Void
    let onRunNow: (_ task: CoreScheduledTask, _ hostId: String, _ isSelf: Bool) -> Void
    let onOpenLastRun: (_ task: CoreScheduledTask, _ hostId: String, _ hostName: String?, _ isSelf: Bool, _ sid: String) -> Void
    let onEdit: (CoreScheduledTask) -> Void
    let onDelete: (CoreScheduledTask) -> Void

    var body: some View {
        List {
            if let notice = actionNotice {
                ScheduleActionNoticeBanner(
                    ok: notice.ok,
                    text: notice.text,
                    palette: palette,
                    onDismiss: onDismissNotice
                )
            }

            if showFleet, let fleet = fleetResult {
                Section {
                    ForEach(fleet.schedules, id: \.uniqueKey) { item in
                        row(task: item.task, hostId: item.hostId, hostName: item.hostName, isSelf: item.isSelf)
                    }
                } header: {
                    Text("\(fleet.schedules.count) across \(fleet.reachableHosts)/\(fleet.hostCount) hosts")
                        .font(.caption2.weight(.semibold))
                }
            } else {
                Section {
                    ForEach(localTasks, id: \.id) { task in
                        row(task: task, hostId: localHostId, hostName: localHostName, isSelf: true)
                    }
                } header: {
                    Text("\(localTasks.count) schedule\(localTasks.count == 1 ? "" : "s")")
                        .font(.caption2.weight(.semibold))
                }
            }
        }
        .listStyle(.insetGrouped)
        .scrollContentBackground(.hidden)
    }

    private func row(
        task: CoreScheduledTask,
        hostId: String,
        hostName: String?,
        isSelf: Bool
    ) -> some View {
        ScheduleRowCard(
            task: task,
            hostId: hostId,
            hostName: hostName,
            isSelf: isSelf,
            isMutating: isMutating,
            palette: palette,
            onToggleEnabled: { onToggleEnabled(task, hostId, isSelf, $0) },
            onRunNow: { onRunNow(task, hostId, isSelf) },
            onOpenLastRun: { onOpenLastRun(task, hostId, hostName, isSelf, $0) },
            onEdit: { onEdit(task) },
            onDelete: { onDelete(task) }
        )
    }
}

private extension CoreFleetScheduleItem {
    var uniqueKey: String { "\(hostId):\(task.id)" }
}

/// Single scheduled task card rendered inside `SchedulesSheet` for local or fleet hosts.
struct ScheduleRowCard: View {
    let task: CoreScheduledTask
    let hostId: String
    let hostName: String?
    let isSelf: Bool
    let isMutating: Bool
    let palette: RedstartPalette
    let onToggleEnabled: (Bool) -> Void
    let onRunNow: () -> Void
    let onOpenLastRun: (String) -> Void
    let onEdit: () -> Void
    let onDelete: () -> Void

    var body: some View {
        let friendlyCron = ScheduleFormatters.humanCronLabel(task.cronExpr)
        let cleanPrompt = ScheduleFormatters.cleanPreviewText(task.prompt)

        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 8) {
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(task.name.isEmpty ? "Untitled Schedule" : task.name)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(palette.primaryText)
                        if !isSelf, let hostName, !hostName.isEmpty {
                            Text("@\(hostName)")
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(palette.purpleText)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(palette.purpleText.opacity(0.14), in: Capsule())
                        }
                    }
                    HStack(spacing: 6) {
                        Text(friendlyCron)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.infoText)
                        if let nextStr = ScheduleFormatters.formatEpochTimestamp(task.nextRunAt),
                           task.enabled {
                            Text("· Next \(nextStr)")
                                .font(.caption2)
                                .foregroundStyle(palette.secondaryText)
                        }
                    }
                }
                Spacer()
                Toggle(
                    "",
                    isOn: Binding(
                        get: { task.enabled },
                        set: { onToggleEnabled($0) }
                    )
                )
                .labelsHidden()
                .disabled(isMutating)
            }

            if !cleanPrompt.isEmpty {
                Text(cleanPrompt)
                    .font(.caption)
                    .foregroundStyle(palette.secondaryText)
                    .lineLimit(2)
            }

            if let err = task.lastError, !err.isEmpty {
                Text("Last error: \(err)")
                    .font(.caption2)
                    .foregroundStyle(palette.errText)
                    .lineLimit(2)
            } else if let preview = task.lastPreview, !preview.isEmpty {
                Text("Last reply: \(ScheduleFormatters.cleanPreviewText(preview, maxChars: 120))")
                    .font(.caption2)
                    .foregroundStyle(palette.secondaryText)
                    .lineLimit(2)
            }

            HStack(spacing: 8) {
                Button(action: onRunNow) {
                    Label("Run Now", systemImage: "play.fill")
                        .font(.caption2.weight(.semibold))
                }
                .buttonStyle(.bordered)
                .controlSize(.mini)
                .disabled(isMutating)

                if let sid = task.lastSessionId, !sid.isEmpty {
                    Button {
                        onOpenLastRun(sid)
                    } label: {
                        Label("Last Run", systemImage: "arrow.up.right.square")
                            .font(.caption2.weight(.semibold))
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
                }

                Spacer()

                if isSelf {
                    Button("Edit", action: onEdit)
                        .font(.caption2.weight(.semibold))
                        .buttonStyle(.bordered)
                        .controlSize(.mini)
                        .disabled(isMutating)

                    Button(role: .destructive, action: onDelete) {
                        Image(systemName: "trash")
                            .font(.caption2)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
                    .disabled(isMutating)
                    .accessibilityLabel("Delete \(task.name)")
                }
            }
        }
        .padding(.vertical, 4)
        .listRowBackground(palette.elevatedSurface)
    }
}
