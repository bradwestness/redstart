import SwiftUI

/// Native iOS/iPadOS manager for shared MCP Hub servers (`/api/mcp-hub/*`).
struct McpHubSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.openURL) private var openURL
    @Bindable var store: RedstartAppStore

    @State private var servers: [McpHubServerItem] = []
    @State private var hasMeshPeers = false
    @State private var isLoading = true
    @State private var isSaving = false
    @State private var statusMessage: String?
    @State private var statusIsError = false

    @State private var showAddForm = false
    @State private var draftName = ""
    @State private var draftTransport = "http"
    @State private var draftUrl = ""
    @State private var draftCommand = ""
    @State private var draftAuthMode = "oauth2"
    @State private var draftBearer = ""
    @State private var draftAttachDefault = true
    @State private var draftShareWithFleet = false

    private var palette: RedstartPalette { .forScheme(colorScheme) }
    private var hostWsUrl: String { store.activeHost?.baseUrl ?? "" }
    private var hostToken: String? { store.activeToken }

    var body: some View {
        NavigationStack {
            Form {
                if let statusMessage, !statusMessage.isEmpty {
                    Section {
                        Text(statusMessage)
                            .font(.footnote)
                            .foregroundStyle(statusIsError ? palette.errText : palette.primary)
                    }
                }

                Section {
                    if isLoading && servers.isEmpty {
                        HStack(spacing: 10) {
                            ProgressView().controlSize(.small)
                            Text("Loading MCP Hub servers…")
                                .foregroundStyle(palette.secondaryText)
                        }
                    } else if servers.isEmpty {
                        VStack(spacing: 10) {
                            Image(systemName: "puzzlepiece.extension")
                                .font(.title2)
                                .foregroundStyle(palette.primary)
                            Text("No Managed MCP Servers")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(palette.primaryText)
                            Text("Add an HTTP or stdio MCP server to share tools across all ACP agents on this host.")
                                .font(.caption)
                                .foregroundStyle(palette.secondaryText)
                                .multilineTextAlignment(.center)
                        }
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 12)
                    } else {
                        ForEach(servers) { server in
                            serverRow(server)
                        }
                    }
                } header: {
                    Text("Managed MCP Servers")
                }
                .listRowBackground(palette.elevatedSurface)

                Section {
                    if showAddForm {
                        TextField("Name (e.g. Linear or GitHub)", text: $draftName)
                        Picker("Transport", selection: $draftTransport) {
                            Text("Streamable HTTP").tag("http")
                            Text("Local stdio").tag("stdio")
                        }
                        if draftTransport == "http" {
                            TextField("https://mcp.example.com/mcp", text: $draftUrl)
                                .textInputAutocapitalization(.never)
                                .autocorrectionDisabled()
                                .keyboardType(.URL)
                                .font(.footnote.monospaced())
                            Picker("Auth", selection: $draftAuthMode) {
                                Text("OAuth 2.1").tag("oauth2")
                                Text("Bearer Token").tag("bearer")
                                Text("None").tag("none")
                            }
                            if draftAuthMode == "bearer" {
                                SecureField("Bearer Token", text: $draftBearer)
                                    .textInputAutocapitalization(.never)
                                    .autocorrectionDisabled()
                            }
                        } else {
                            TextField("Command (e.g. /usr/local/bin/my-mcp)", text: $draftCommand)
                                .textInputAutocapitalization(.never)
                                .autocorrectionDisabled()
                                .font(.footnote.monospaced())
                        }
                        Toggle("Attach to New Sessions by Default", isOn: $draftAttachDefault)
                        if hasMeshPeers {
                            Toggle("Share With Tailnet Fleet", isOn: $draftShareWithFleet)
                        }
                        HStack {
                            Button("Cancel", role: .cancel) { resetAddForm() }
                            Spacer()
                            Button(isSaving ? "Saving…" : "Save Server") {
                                Task { await saveNewServer() }
                            }
                            .buttonStyle(.borderedProminent)
                            .disabled(isSaving || !canSaveDraft)
                        }
                    } else {
                        Button {
                            showAddForm = true
                        } label: {
                            Label("Add MCP Server", systemImage: "plus.circle")
                        }
                        .disabled(hostWsUrl.isEmpty)
                    }
                } header: {
                    Text("Add Server")
                }
                .listRowBackground(palette.elevatedSurface)
            }
            .scrollContentBackground(.hidden)
            .background(palette.canvas)
            .tint(palette.primary)
            .navigationTitle("MCP Hub")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                }
                ToolbarItem(placement: .primaryAction) {
                    Button {
                        Task { await reloadServers(preserveStatus: false) }
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                    .disabled(isLoading || hostWsUrl.isEmpty)
                }
            }
            .task(id: hostWsUrl) {
                await reloadServers(preserveStatus: false)
            }
        }
    }

    private var canSaveDraft: Bool {
        let nameOk = !draftName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        if draftTransport == "stdio" {
            return nameOk && !draftCommand.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }
        return nameOk && !draftUrl.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    @ViewBuilder
    private func serverRow(_ server: McpHubServerItem) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 8) {
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(server.name)
                            .font(.subheadline.weight(.semibold))
                        Text(TelemetryFormatter.statusLabel(for: server))
                            .font(.caption2.weight(.medium))
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(palette.tonalFill, in: Capsule())
                            .foregroundStyle(
                                server.needsReconnect ? palette.warnText : (server.enabled ? palette.okText : palette.secondaryText)
                            )
                    }
                    Text(server.endpointUrl ?? server.stdioCommand ?? server.proxyPath)
                        .font(.caption.monospaced())
                        .foregroundStyle(palette.secondaryText)
                        .lineLimit(1)
                    if let err = server.lastError, !err.isEmpty {
                        Text(err)
                            .font(.caption2)
                            .foregroundStyle(palette.errText)
                            .lineLimit(2)
                    }
                }
                Spacer()
                Toggle(
                    "Enabled",
                    isOn: Binding(
                        get: { server.enabled },
                        set: { next in
                            Task { await updateFlags(server, enabled: next) }
                        }
                    )
                )
                .labelsHidden()
            }

            HStack(spacing: 10) {
                Button(server.attachDefault ? "Auto-Attach: On" : "Auto-Attach: Off") {
                    Task { await updateFlags(server, attachDefault: !server.attachDefault) }
                }
                .buttonStyle(.bordered)
                .controlSize(.mini)

                if server.authMode == "oauth2" && server.transport == "http" {
                    Button(server.needsReconnect ? "Authenticate" : "Re-Auth") {
                        Task { await startOAuth(server) }
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.mini)
                }

                Spacer()

                Button(role: .destructive) {
                    Task { await deleteServer(server) }
                } label: {
                    Image(systemName: "trash")
                }
                .buttonStyle(.borderless)
            }
        }
        .padding(.vertical, 2)
    }

    private func reloadServers(preserveStatus: Bool) async {
        guard !hostWsUrl.isEmpty else { isLoading = false; return }
        isLoading = true
        if !preserveStatus { statusMessage = nil; statusIsError = false }
        let res = await McpHubAndTelemetryClient.shared.listMcpServers(wsUrl: hostWsUrl, token: hostToken)
        isLoading = false
        switch res {
        case .success(let list):
            servers = list.servers
            hasMeshPeers = list.hasMeshPeers ?? false
        case .failure(let err):
            statusMessage = err.localizedDescription
            statusIsError = true
        }
    }

    private func saveNewServer() async {
        isSaving = true
        let cleanName = draftName.trimmingCharacters(in: .whitespacesAndNewlines)
        let payload = McpHubUpsertPayload(
            id: nil,
            name: cleanName,
            transport: draftTransport,
            endpointUrl: draftTransport == "http" ? draftUrl.trimmingCharacters(in: .whitespacesAndNewlines) : nil,
            stdioCommand: draftTransport == "stdio" ? draftCommand.trimmingCharacters(in: .whitespacesAndNewlines) : nil,
            authMode: draftTransport == "http" ? draftAuthMode : "none",
            bearerToken: draftAuthMode == "bearer" ? draftBearer.trimmingCharacters(in: .whitespacesAndNewlines) : nil,
            attachDefault: draftAttachDefault,
            shareWithFleet: draftShareWithFleet,
            enabled: true
        )
        let res = await McpHubAndTelemetryClient.shared.upsertMcpServer(
            wsUrl: hostWsUrl,
            token: hostToken,
            payload: payload
        )
        isSaving = false
        switch res {
        case .success:
            resetAddForm()
            statusMessage = "Saved MCP server \"\(cleanName)\"."
            statusIsError = false
            await reloadServers(preserveStatus: true)
        case .failure(let err):
            statusMessage = err.localizedDescription
            statusIsError = true
        }
    }

    private func updateFlags(
        _ server: McpHubServerItem,
        enabled: Bool? = nil,
        attachDefault: Bool? = nil
    ) async {
        let res = await McpHubAndTelemetryClient.shared.updateServerFlags(
            wsUrl: hostWsUrl,
            token: hostToken,
            id: server.id,
            enabled: enabled,
            attachDefault: attachDefault
        )
        switch res {
        case .success:
            await reloadServers(preserveStatus: true)
        case .failure(let err):
            statusMessage = err.localizedDescription
            statusIsError = true
        }
    }

    private func startOAuth(_ server: McpHubServerItem) async {
        let res = await McpHubAndTelemetryClient.shared.startOAuthFlow(
            wsUrl: hostWsUrl,
            token: hostToken,
            id: server.id
        )
        switch res {
        case .success(let authUrl):
            openURL(authUrl)
            statusMessage = "Opened OAuth sign-in for \(server.name)."
            statusIsError = false
        case .failure(let err):
            statusMessage = err.localizedDescription
            statusIsError = true
        }
    }

    private func deleteServer(_ server: McpHubServerItem) async {
        let res = await McpHubAndTelemetryClient.shared.deleteMcpServer(
            wsUrl: hostWsUrl,
            token: hostToken,
            id: server.id
        )
        switch res {
        case .success:
            statusMessage = "Removed \(server.name)."
            statusIsError = false
            await reloadServers(preserveStatus: true)
        case .failure(let err):
            statusMessage = err.localizedDescription
            statusIsError = true
        }
    }

    private func resetAddForm() {
        showAddForm = false
        draftName = ""
        draftTransport = "http"
        draftUrl = ""
        draftCommand = ""
        draftAuthMode = "oauth2"
        draftBearer = ""
        draftAttachDefault = true
        draftShareWithFleet = false
    }
}
