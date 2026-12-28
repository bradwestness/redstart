import SwiftUI

struct HostSetupSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    @State private var editingHostId: String?
    @State private var nameInput: String = ""
    @State private var urlInput: String = ""
    @State private var tokenInput: String = ""
    @State private var cwdInput: String = "."
    @State private var pairingInput: String = ""
    @State private var pairingError: String?
    @State private var editorError: String?
    @State private var showScanner = false
    @State private var closeAfterScannerDismiss = false

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    var body: some View {
        NavigationStack {
            Form {
                if !store.savedHosts.isEmpty {
                    savedHostsSection
                }
                pairingSection
                hostEditorSection
                displaySection
                alertsSection
                voiceSection
            }
            .navigationTitle("Hosts & Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .sheet(isPresented: $showScanner, onDismiss: {
            if closeAfterScannerDismiss {
                closeAfterScannerDismiss = false
                dismiss()
            }
        }) {
            QRCodeScannerSheet { scanned in
                if !store.applyPairingUriString(scanned, dismissSheets: false) {
                    pairingError = "QR code is not a valid redstart://connect pairing URI."
                } else {
                    closeAfterScannerDismiss = true
                }
            }
        }
    }

    private var savedHostsSection: some View {
        Section("Saved Hosts") {
            ForEach(store.savedHosts) { host in
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(host.name)
                                .font(.headline)
                            if host.id == store.activeHostId {
                                Text("Active")
                                    .font(.caption2.weight(.semibold))
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(palette.primaryContainer, in: Capsule())
                                    .foregroundStyle(palette.primary)
                            }
                        }
                        Text(host.baseUrl)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                    Spacer()
                    Button("Edit") {
                        loadForEditing(host)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }
                .contentShape(Rectangle())
                .onTapGesture {
                    store.connect(
                        to: host,
                        agentId: host.lastAgentId,
                        preferredSessionId: host.lastSessionId
                    )
                    dismiss()
                }
            }
            .onDelete { offsets in
                for idx in offsets {
                    store.deleteHost(id: store.savedHosts[idx].id)
                }
            }
        }
    }

    private var pairingSection: some View {
        Section("Quick Pair") {
            Button {
                pairingError = nil
                showScanner = true
            } label: {
                Label("Scan Host QR Code", systemImage: "qrcode.viewfinder")
            }

            HStack {
                TextField("Paste redstart://connect?... URI", text: $pairingInput)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                Button("Pair") {
                    if store.applyPairingUriString(pairingInput, dismissSheets: false) {
                        pairingInput = ""
                        pairingError = nil
                        dismiss()
                    } else {
                        pairingError = "Invalid pairing URI."
                    }
                }
                .disabled(pairingInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }

            if let pairingError {
                Text(pairingError)
                    .font(.caption)
                    .foregroundStyle(palette.errText)
            }
        }
    }

    private var hostEditorSection: some View {
        Section(editingHostId == nil ? "Add Host Manually" : "Edit Host") {
            TextField("Host Name (optional)", text: $nameInput)
            TextField("Tailnet URL (e.g. wss://box.tailnet.ts.net/acp)", text: $urlInput)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .keyboardType(.URL)
            SecureField(
                editingHostId == nil
                    ? "Bearer Token (optional with Tailscale Auth)"
                    : "New Token (leave blank to keep existing)",
                text: $tokenInput
            )
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            TextField("Default Working Directory", text: $cwdInput)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()

            HStack {
                Button(editingHostId == nil ? "Save & Connect" : "Update & Connect") {
                    let trimmedUrl = urlInput.trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !trimmedUrl.isEmpty else { return }
                    if let err = store.saveHost(
                        id: editingHostId,
                        name: nameInput,
                        rawUrl: trimmedUrl,
                        token: tokenInput,
                        keepExistingTokenIfEmpty: editingHostId != nil,
                        defaultCwd: cwdInput,
                        connectImmediately: true
                    ) {
                        editorError = err
                    } else {
                        editorError = nil
                        clearEditor()
                        dismiss()
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(urlInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)

                if editingHostId != nil {
                    Button("Cancel Edit") {
                        editorError = nil
                        clearEditor()
                    }
                }
            }

            if let editorError {
                Text(editorError)
                    .font(.caption)
                    .foregroundStyle(palette.errText)
            }
        }
    }

    private var displaySection: some View {
        Section("Display") {
            Picker("Theme", selection: $store.themePreference) {
                ForEach(ThemePreference.allCases) { pref in
                    Text(pref.label).tag(pref)
                }
            }
            Picker("Chat Font", selection: $store.chatFontFamily) {
                ForEach(ChatFontFamily.allCases) { family in
                    Text(family.label).tag(family)
                }
            }
            Picker("Chat Text Size", selection: $store.chatTextSize) {
                ForEach(ChatTextSize.allCases) { size in
                    Text(size.label).tag(size)
                }
            }
        }
    }

    private var alertsSection: some View {
        Section("Alerts") {
            Toggle(
                "Local Notifications",
                isOn: Binding(
                    get: { store.notificationManager.isEnabled },
                    set: { newVal in
                        Task { await store.notificationManager.setEnabled(newVal) }
                    }
                )
            )
            if let notifErr = store.notificationManager.lastError, !notifErr.isEmpty {
                Text(notifErr)
                    .font(.caption2)
                    .foregroundStyle(palette.errText)
            }
        }
    }

    private var voiceSection: some View {
        Section("Voice") {
            Toggle("Spoken Agent Replies", isOn: $store.spokenRepliesEnabled)
        }
    }

    private func loadForEditing(_ host: SavedHostProfile) {
        editorError = nil
        editingHostId = host.id
        nameInput = host.name
        urlInput = host.baseUrl
        tokenInput = ""
        cwdInput = host.defaultCwd
    }

    private func clearEditor() {
        editingHostId = nil
        nameInput = ""
        urlInput = ""
        tokenInput = ""
        cwdInput = "."
    }
}
