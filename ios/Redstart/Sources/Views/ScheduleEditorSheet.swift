import RedstartCore
import SwiftUI

/// Validated form payload submitted by `ScheduleEditorSheet` to `SchedulesSheet`.
struct ScheduleSaveDraft: Sendable {
    let id: String?
    let name: String
    let prompt: String
    let cronExpr: String
    let agentId: String?
    let cwd: String
    let reuseSession: Bool
    let enabled: Bool
}

/// Create or edit sheet for a local host scheduled task via `coreSaveSchedule`.
struct ScheduleEditorSheet: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dismiss) private var dismiss

    let existing: CoreScheduledTask?
    let defaultCwd: String
    let defaultAgentId: String?
    let availableAgents: [CoreFleetSessionAgent]
    let onSave: (ScheduleSaveDraft) async -> String?

    @State private var name: String = ""
    @State private var prompt: String = ""
    @State private var preset: ScheduleCronPreset = .daily9am
    @State private var cronExpr: String = "0 9 * * *"
    @State private var selectedAgentId: String = ""
    @State private var cwd: String = "."
    @State private var reuseSession: Bool = false
    @State private var enabled: Bool = true
    @State private var isSaving = false
    @State private var errorMessage: String?

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var canSubmit: Bool {
        !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !cronExpr.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !isSaving
    }

    var body: some View {
        NavigationStack {
            Form {
                if let errorMessage {
                    Section {
                        Text(errorMessage)
                            .font(.caption)
                            .foregroundStyle(palette.errText)
                    }
                }

                Section("Task") {
                    TextField("Name (e.g. Morning Repo Digest)", text: $name)
                        .disabled(isSaving)
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Prompt")
                            .font(.caption)
                            .foregroundStyle(palette.secondaryText)
                        TextEditor(text: $prompt)
                            .frame(minHeight: 100)
                            .disabled(isSaving)
                    }
                }

                Section("Schedule") {
                    Picker("Cadence", selection: $preset) {
                        ForEach(ScheduleCronPreset.allCases) { item in
                            Text(item.label).tag(item)
                        }
                    }
                    .disabled(isSaving)
                    .onChange(of: preset) { _, newPreset in
                        if let expr = newPreset.cronExpression {
                            cronExpr = expr
                        }
                    }

                    TextField("Cron (5-field: min hour dom mon dow)", text: $cronExpr)
                        .font(.subheadline.monospaced())
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .disabled(isSaving)
                        .onChange(of: cronExpr) { _, newValue in
                            let matched = ScheduleCronPreset.match(cron: newValue)
                            if matched != preset {
                                preset = matched
                            }
                        }

                    let friendly = ScheduleFormatters.humanCronLabel(cronExpr)
                    if friendly != cronExpr {
                        Text(friendly)
                            .font(.caption)
                            .foregroundStyle(palette.infoText)
                    }
                }

                Section("Execution") {
                    if !availableAgents.isEmpty {
                        Picker("Agent", selection: $selectedAgentId) {
                            Text("Host Default").tag("")
                            ForEach(availableAgents, id: \.id) { agent in
                                Text(agent.label).tag(agent.id)
                            }
                        }
                        .disabled(isSaving)
                    }
                    TextField("Working directory", text: $cwd)
                        .font(.subheadline.monospaced())
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .disabled(isSaving)
                    Toggle("Reuse existing session", isOn: $reuseSession)
                        .disabled(isSaving)
                    Toggle("Enabled", isOn: $enabled)
                        .disabled(isSaving)
                }
            }
            .navigationTitle(existing == nil ? "New Schedule" : "Edit Schedule")
            .navigationBarTitleDisplayMode(.inline)
            .interactiveDismissDisabled(isSaving)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                        .disabled(isSaving)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button {
                        Task { await submit() }
                    } label: {
                        if isSaving {
                            ProgressView().controlSize(.small)
                        } else {
                            Text("Save")
                        }
                    }
                    .disabled(!canSubmit)
                }
            }
            .onAppear {
                if let existing {
                    name = existing.name
                    prompt = existing.prompt
                    cronExpr = existing.cronExpr
                    preset = ScheduleCronPreset.match(cron: existing.cronExpr)
                    selectedAgentId = existing.agentId ?? ""
                    cwd = existing.cwd.isEmpty ? defaultCwd : existing.cwd
                    reuseSession = existing.reuseSession
                    enabled = existing.enabled
                } else {
                    cwd = defaultCwd
                    selectedAgentId = defaultAgentId ?? ""
                }
            }
        }
    }

    private func submit() async {
        guard canSubmit else { return }
        isSaving = true
        errorMessage = nil
        let cleanAgent = selectedAgentId.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanCwd = WorkspaceFormatters.effectiveCwd(cwd)
        let draft = ScheduleSaveDraft(
            id: existing?.id,
            name: name.trimmingCharacters(in: .whitespacesAndNewlines),
            prompt: prompt.trimmingCharacters(in: .whitespacesAndNewlines),
            cronExpr: cronExpr.trimmingCharacters(in: .whitespacesAndNewlines),
            agentId: cleanAgent.isEmpty ? nil : cleanAgent,
            cwd: cleanCwd,
            reuseSession: reuseSession,
            enabled: enabled
        )
        let err = await onSave(draft)
        isSaving = false
        if let err {
            errorMessage = err
        } else {
            dismiss()
        }
    }
}
