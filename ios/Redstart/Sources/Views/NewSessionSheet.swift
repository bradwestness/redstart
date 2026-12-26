import RedstartCore
import SwiftUI

struct NewSessionSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    @State private var targets: CoreLaunchTargetsSnapshot?
    @State private var isLoading = true
    @State private var selectedHostId: String?
    @State private var selectedAgentId: String?
    @State private var cwdInput: String = "."
    @State private var isLaunching = false
    @State private var launchError: String?

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var selectedHost: CoreLaunchHost? {
        guard let hosts = targets?.hosts else { return nil }
        if let selectedHostId, let match = hosts.first(where: { $0.hostId == selectedHostId }) {
            return match
        }
        return hosts.first(where: { $0.isSelf }) ?? hosts.first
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
                    Button("Start") {
                        launchError = nil
                        isLaunching = true
                        let host = selectedHost
                        Task {
                            let errorMessage = await store.launchNewSession(
                                hostId: host?.hostId,
                                isSelfHost: host?.isSelf ?? true,
                                agentId: selectedAgentId,
                                cwd: cwdInput
                            )
                            launchError = errorMessage
                            isLaunching = false
                        }
                    }
                    .disabled(isLaunching)
                }
            }
            .task {
                await loadLaunchTargets()
            }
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
        let fetched = await Task.detached {
            coreFetchLaunchTargets(wsUrl: wsUrl, token: token)
        }.value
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
