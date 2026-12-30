import SwiftUI

/// Native iOS/iPadOS management screen for Wake-Up Push targets (`ntfy`, `Webhook`, `UnifiedPush`)
/// and LAN Google Home / Nest Cast smart speakers, matching Web UI and Android parity.
struct PushAndSpeakersView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    @State private var endpoints: [PushEndpointItem] = []
    @State private var discoveredSpeakers: [DiscoveredCastSpeaker] = []
    @State private var isLoading = true
    @State private var isScanning = false
    @State private var isSaving = false
    @State private var testingEndpointId: String?
    @State private var statusMessage: String?
    @State private var statusIsError = false

    @State private var showAddForm = false
    @State private var draftKind: PushTransportKind = .ntfy
    @State private var draftLabel = ""
    @State private var draftUrl = ""
    @State private var draftToken = ""

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var hostWsUrl: String {
        store.activeHost?.baseUrl ?? ""
    }

    private var hostToken: String? {
        store.activeToken
    }

    private var hostName: String {
        store.activeHost?.name ?? "Active Host"
    }

    var body: some View {
        Form {
            if let statusMessage, !statusMessage.isEmpty {
                Section {
                    Text(statusMessage)
                        .font(.footnote)
                        .foregroundStyle(statusIsError ? palette.errText : palette.primary)
                }
            }

            Section {
                Button {
                    Task { await scanLanSpeakers() }
                } label: {
                    HStack {
                        Label("Scan LAN Speakers", systemImage: "hifispeaker.2")
                        Spacer()
                        if isScanning {
                            ProgressView()
                                .controlSize(.small)
                        }
                    }
                }
                .disabled(isScanning || hostWsUrl.isEmpty)

                ForEach(discoveredSpeakers) { speaker in
                    discoveredSpeakerRow(speaker)
                }
            } header: {
                Text("Google Home / Cast Speakers")
            } footer: {
                Text("Discovers local _googlecast._tcp speakers directly from \(hostName) with zero cloud relays.")
            }

            Section {
                if isLoading && endpoints.isEmpty {
                    HStack(spacing: 10) {
                        ProgressView()
                            .controlSize(.small)
                        Text("Loading targets…")
                            .foregroundStyle(palette.secondaryText)
                    }
                } else if endpoints.isEmpty {
                    Text("No push or speaker targets configured on \(hostName) yet. Scan LAN speakers above or add an ntfy, webhook, or Cast target below.")
                        .font(.footnote)
                        .foregroundStyle(palette.secondaryText)
                } else {
                    ForEach(endpoints) { endpoint in
                        endpointRow(endpoint)
                    }
                }
            } header: {
                Text("Host Targets")
            }

            Section {
                if showAddForm {
                    Picker("Transport", selection: $draftKind) {
                        ForEach(PushTransportKind.allCases) { kind in
                            Text(kind.displayLabel).tag(kind)
                        }
                    }
                    TextField(draftKind.labelPlaceholder, text: $draftLabel)
                        .textInputAutocapitalization(.words)
                    TextField(draftKind.urlPlaceholder, text: $draftUrl)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .keyboardType(.URL)
                        .font(.footnote.monospaced())
                    if draftKind.supportsBearerToken {
                        SecureField("Optional Bearer token", text: $draftToken)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                    }
                    HStack {
                        Button("Cancel", role: .cancel) {
                            resetDraftForm()
                        }
                        Spacer()
                        Button(isSaving ? "Saving…" : "Save Target") {
                            Task { await saveDraftTarget() }
                        }
                        .buttonStyle(.borderedProminent)
                        .disabled(
                            isSaving
                                || draftLabel.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                                || draftUrl.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        )
                    }
                } else {
                    Button {
                        showAddForm = true
                    } label: {
                        Label("Add Target", systemImage: "plus.circle")
                    }
                    .disabled(hostWsUrl.isEmpty)
                }
            } header: {
                Text("Add Target")
            }
        }
        .navigationTitle("Push & Speakers")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button {
                    Task { await reloadEndpoints(preserveStatus: false) }
                } label: {
                    Image(systemName: "arrow.clockwise")
                }
                .disabled(isLoading || hostWsUrl.isEmpty)
            }
        }
        .task(id: hostWsUrl) {
            await reloadEndpoints(preserveStatus: false)
        }
    }

    @ViewBuilder
    private func discoveredSpeakerRow(_ speaker: DiscoveredCastSpeaker) -> some View {
        let alreadyAdded = endpoints.contains { $0.url == speaker.url }
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(speaker.name)
                    .font(.subheadline.weight(.medium))
                Text("\(speaker.model) · \(speaker.url)")
                    .font(.caption.monospaced())
                    .foregroundStyle(palette.secondaryText)
                    .lineLimit(1)
            }
            Spacer()
            Button(alreadyAdded ? "Added" : "Add") {
                Task { await addDiscoveredSpeaker(speaker) }
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .disabled(alreadyAdded || isSaving)
        }
    }

    @ViewBuilder
    private func endpointRow(_ endpoint: PushEndpointItem) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 8) {
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(endpoint.label)
                            .font(.subheadline.weight(.semibold))
                        Text(PushTransportKind.displayLabel(for: endpoint.kind))
                            .font(.caption2.weight(.medium))
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(palette.tonalFill, in: Capsule())
                    }
                    Text(endpoint.url)
                        .font(.caption.monospaced())
                        .foregroundStyle(palette.secondaryText)
                        .lineLimit(1)
                    if endpoint.lastStatus == "error", let err = endpoint.lastError, !err.isEmpty {
                        Text("Last error: \(err)")
                            .font(.caption2)
                            .foregroundStyle(palette.errText)
                            .lineLimit(2)
                    }
                }
                Spacer()
                Toggle(
                    "Enabled",
                    isOn: Binding(
                        get: { endpoint.enabled },
                        set: { next in
                            Task { await toggleEndpoint(endpoint, enabled: next) }
                        }
                    )
                )
                .labelsHidden()
            }

            HStack(spacing: 12) {
                Button {
                    Task { await testEndpoint(endpoint) }
                } label: {
                    if testingEndpointId == endpoint.id {
                        ProgressView()
                            .controlSize(.mini)
                    } else {
                        Text("Test")
                    }
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(testingEndpointId != nil)

                Spacer()

                Button(role: .destructive) {
                    Task { await deleteEndpoint(endpoint) }
                } label: {
                    Label("Delete", systemImage: "trash")
                        .labelStyle(.iconOnly)
                }
                .buttonStyle(.borderless)
            }
        }
        .padding(.vertical, 2)
    }

    private func reloadEndpoints(preserveStatus: Bool) async {
        guard !hostWsUrl.isEmpty else {
            isLoading = false
            return
        }
        isLoading = true
        if !preserveStatus {
            statusMessage = nil
            statusIsError = false
        }
        let res = await PushAndSpeakersClient.shared.listEndpoints(wsUrl: hostWsUrl, token: hostToken)
        isLoading = false
        switch res {
        case .success(let response):
            endpoints = response.endpoints
        case .failure(let err):
            statusMessage = err.localizedDescription
            statusIsError = true
        }
    }

    private func scanLanSpeakers() async {
        isScanning = true
        statusMessage = "Scanning local LAN for Google Home / Cast speakers…"
        statusIsError = false
        let res = await PushAndSpeakersClient.shared.discoverSpeakers(wsUrl: hostWsUrl, token: hostToken)
        isScanning = false
        switch res {
        case .success(let data):
            discoveredSpeakers = data.speakers
            let ttsNote = PushAndSpeakersParser.formatTtsSummary(data.tts)
            if data.speakers.isEmpty {
                statusMessage = "No LAN Cast speakers found. \(ttsNote)."
            } else {
                statusMessage = "Found \(data.speakers.count) LAN speaker(s). \(ttsNote)."
            }
            statusIsError = !data.tts.ready
        case .failure(let err):
            statusMessage = err.localizedDescription
            statusIsError = true
        }
    }

    private func addDiscoveredSpeaker(_ speaker: DiscoveredCastSpeaker) async {
        isSaving = true
        let payload = PushUpsertPayload(
            id: nil,
            label: speaker.name,
            kind: PushTransportKind.cast.rawValue,
            url: speaker.url,
            authToken: nil,
            events: PushAndSpeakersParser.defaultPushEvents,
            enabled: true,
            deviceId: nil
        )
        let res = await PushAndSpeakersClient.shared.upsertEndpoint(
            wsUrl: hostWsUrl,
            token: hostToken,
            payload: payload
        )
        isSaving = false
        switch res {
        case .success:
            statusMessage = "Added speaker \"\(speaker.name)\"."
            statusIsError = false
            await reloadEndpoints(preserveStatus: true)
        case .failure(let err):
            statusMessage = err.localizedDescription
            statusIsError = true
        }
    }

    private func saveDraftTarget() async {
        isSaving = true
        let cleanLabel = draftLabel.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanUrl = draftUrl.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanToken = draftKind.supportsBearerToken
            ? draftToken.trimmingCharacters(in: .whitespacesAndNewlines)
            : ""
        let payload = PushUpsertPayload(
            id: nil,
            label: cleanLabel,
            kind: draftKind.rawValue,
            url: cleanUrl,
            authToken: cleanToken.isEmpty ? nil : cleanToken,
            events: PushAndSpeakersParser.defaultPushEvents,
            enabled: true,
            deviceId: nil
        )
        let res = await PushAndSpeakersClient.shared.upsertEndpoint(
            wsUrl: hostWsUrl,
            token: hostToken,
            payload: payload
        )
        isSaving = false
        switch res {
        case .success:
            resetDraftForm()
            statusMessage = "Saved target \"\(cleanLabel)\"."
            statusIsError = false
            await reloadEndpoints(preserveStatus: true)
        case .failure(let err):
            statusMessage = err.localizedDescription
            statusIsError = true
        }
    }

    private func toggleEndpoint(_ endpoint: PushEndpointItem, enabled: Bool) async {
        let payload = PushUpsertPayload(
            id: endpoint.id,
            label: endpoint.label,
            kind: endpoint.kind,
            url: endpoint.url,
            authToken: nil,
            events: endpoint.events.isEmpty ? PushAndSpeakersParser.defaultPushEvents : endpoint.events,
            enabled: enabled,
            deviceId: endpoint.deviceId
        )
        let res = await PushAndSpeakersClient.shared.upsertEndpoint(
            wsUrl: hostWsUrl,
            token: hostToken,
            payload: payload
        )
        switch res {
        case .success:
            statusMessage = "\(endpoint.label) \(enabled ? "enabled" : "paused")."
            statusIsError = false
            await reloadEndpoints(preserveStatus: true)
        case .failure(let err):
            statusMessage = err.localizedDescription
            statusIsError = true
        }
    }

    private func testEndpoint(_ endpoint: PushEndpointItem) async {
        testingEndpointId = endpoint.id
        statusMessage = "Testing \(endpoint.label)…"
        statusIsError = false
        let res = await PushAndSpeakersClient.shared.testEndpoint(
            wsUrl: hostWsUrl,
            token: hostToken,
            id: endpoint.id
        )
        testingEndpointId = nil
        switch res {
        case .success(let outcome):
            statusMessage = "\(endpoint.label): \(outcome.message)"
            statusIsError = !outcome.ok
            await reloadEndpoints(preserveStatus: true)
        case .failure(let err):
            statusMessage = err.localizedDescription
            statusIsError = true
        }
    }

    private func deleteEndpoint(_ endpoint: PushEndpointItem) async {
        let res = await PushAndSpeakersClient.shared.deleteEndpoint(
            wsUrl: hostWsUrl,
            token: hostToken,
            id: endpoint.id
        )
        switch res {
        case .success:
            statusMessage = "Removed \(endpoint.label)."
            statusIsError = false
            await reloadEndpoints(preserveStatus: true)
        case .failure(let err):
            statusMessage = err.localizedDescription
            statusIsError = true
        }
    }

    private func resetDraftForm() {
        showAddForm = false
        draftKind = .ntfy
        draftLabel = ""
        draftUrl = ""
        draftToken = ""
    }
}
