import RedstartCore
import SwiftUI

/// Native iOS sheet for handing off the active session (preserving local edits & seeding context)
/// to another local or mesh agent via `POST /api/sessions/{id}/handoff`.
struct SessionHandoffSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    @State private var agents: [CoreLaunchAgent] = []
    @State private var selectedAgentId: String = ""
    @State private var note: String = ""
    @State private var maxTurns: Int = 12
    @State private var autoSend: Bool = true
    @State private var isLoadingAgents = true
    @State private var isSubmitting = false
    @State private var errorMessage: String?

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    var body: some View {
        NavigationStack {
            Form {
                if let errorMessage, !errorMessage.isEmpty {
                    Section {
                        Text(errorMessage)
                            .font(.caption)
                            .foregroundStyle(palette.errText)
                    }
                }

                Section {
                    HStack {
                        Text("Session")
                        Spacer()
                        Text(store.activeSessionTitle.isEmpty ? (store.activeSessionId ?? "None") : store.activeSessionTitle)
                            .font(.footnote)
                            .foregroundStyle(palette.secondaryText)
                            .lineLimit(1)
                    }
                    HStack {
                        Text("Workspace")
                        Spacer()
                        Text(store.activeCwd)
                            .font(.caption.monospaced())
                            .foregroundStyle(palette.secondaryText)
                            .lineLimit(1)
                            .truncationMode(.head)
                    }
                } header: {
                    Text("Source Session")
                }
                .listRowBackground(palette.elevatedSurface)

                Section {
                    if isLoadingAgents && agents.isEmpty {
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.small)
                            Text("Loading available agents…")
                                .foregroundStyle(palette.secondaryText)
                        }
                    } else if agents.isEmpty {
                        Text("No agents available on this host.")
                            .foregroundStyle(palette.secondaryText)
                    } else {
                        Picker("Target Agent", selection: $selectedAgentId) {
                            ForEach(agents, id: \.id) { agent in
                                Text(agent.name).tag(agent.id)
                            }
                        }
                    }
                    TextField("Optional handoff note (e.g. finish tests)", text: $note)
                    Stepper("Include last \(maxTurns) turns", value: $maxTurns, in: 4...30, step: 2)
                    Toggle("Auto-send handoff prompt", isOn: $autoSend)
                } header: {
                    Text("Target Agent")
                } footer: {
                    Text("Preserves uncommitted working-tree edits in place and seeds the target agent with recent transcript context and git diff summary.")
                }
                .listRowBackground(palette.elevatedSurface)
            }
            .scrollContentBackground(.hidden)
            .background(palette.canvas)
            .tint(palette.primary)
            .navigationTitle("Hand Off Session")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(isSubmitting ? "Handing Off…" : "Hand Off") {
                        Task { await performHandoff() }
                    }
                    .disabled(
                        isSubmitting
                            || selectedAgentId.isEmpty
                            || (store.activeSessionId?.isEmpty ?? true)
                            || store.isGenerating
                    )
                }
            }
            .task {
                await loadAgents()
            }
        }
    }

    private func loadAgents() async {
        defer { isLoadingAgents = false }
        guard let host = store.activeHost else { return }
        let wsUrl = host.baseUrl
        let token = store.activeToken
        let snapshot = await Task.detached {
            coreFetchLaunchTargets(wsUrl: wsUrl, token: token)
        }.value
        let selfAgents = snapshot?.hosts.first(where: { $0.isSelf })?.agents ?? []
        agents = selfAgents
        if let alternate = selfAgents.first(where: { $0.id != store.activeAgentId }) {
            selectedAgentId = alternate.id
        } else if let first = selfAgents.first {
            selectedAgentId = first.id
        }
    }

    private func performHandoff() async {
        guard let host = store.activeHost,
              let sourceSid = store.activeSessionId,
              !sourceSid.isEmpty
        else {
            errorMessage = "No active session to hand off."
            return
        }
        isSubmitting = true
        errorMessage = nil
        let cleanNote = note.trimmingCharacters(in: .whitespacesAndNewlines)
        let payload = SessionHandoffRequestPayload(
            targetAgentId: selectedAgentId,
            sourceAgentId: store.activeAgentId,
            cwd: store.activeCwd,
            note: cleanNote.isEmpty ? nil : cleanNote,
            maxTurns: maxTurns,
            autoSend: autoSend
        )
        let res = await SessionHandoffClient.shared.handoffSession(
            wsUrl: host.baseUrl,
            token: store.activeToken,
            sourceSessionId: sourceSid,
            payload: payload
        )
        isSubmitting = false
        switch res {
        case .success(let handoff):
            dismiss()
            await store.refreshUnifiedSessions()
            await store.openSession(
                sessionId: handoff.sessionId,
                agentId: handoff.agentId,
                cwd: handoff.cwd,
                title: handoff.title
            )
            if !handoff.seeded && !handoff.seedPrompt.isEmpty {
                store.composerText = handoff.seedPrompt
            }
        case .failure(let err):
            errorMessage = err.localizedDescription
        }
    }
}
