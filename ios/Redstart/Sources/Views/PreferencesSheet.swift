import AVFoundation
import SwiftUI

struct PreferencesSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    @State private var isSyncingSettings = false
    @State private var syncStatusMessage: String?
    @State private var syncStatusIsError = false
    @State private var availableVoices: [AVSpeechSynthesisVoice] = []

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var appVersion: String {
        let short = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.12"
        let build = Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? "1"
        return "\(short) (\(build))"
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Picker("Sending While Busy", selection: $store.busySendMode) {
                        ForEach(BusySendMode.allCases) { mode in
                            Text(mode.label).tag(mode)
                        }
                    }
                    Picker("Auto-Archive Idle Sessions", selection: $store.autoArchiveDays) {
                        ForEach(AutoArchiveDays.allCases) { option in
                            Text(option.label).tag(option)
                        }
                    }
                    if store.activeHost != nil {
                        Button {
                            Task { await triggerSyncAcrossHosts() }
                        } label: {
                            HStack {
                                Label("Sync Settings Across Hosts", systemImage: "arrow.triangle.2.circlepath")
                                Spacer()
                                if isSyncingSettings {
                                    ProgressView()
                                        .controlSize(.small)
                                }
                            }
                        }
                        .disabled(isSyncingSettings)
                    }
                    if let syncStatusMessage, !syncStatusMessage.isEmpty {
                        Text(syncStatusMessage)
                            .font(.caption)
                            .foregroundStyle(syncStatusIsError ? palette.errText : palette.primary)
                    }
                } header: {
                    Text("General")
                } footer: {
                    Text("Sending mode and auto-archive settings sync automatically across Web, Android, iOS, and peer hosts.")
                }
                .listRowBackground(palette.elevatedSurface)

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
                .listRowBackground(palette.elevatedSurface)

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
                    if store.activeHost != nil {
                        NavigationLink {
                            PushAndSpeakersView(store: store)
                        } label: {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Wake-Up Push & Smart Speakers")
                                Text("ntfy, webhooks, and LAN Google Cast speakers")
                                    .font(.caption)
                                    .foregroundStyle(palette.secondaryText)
                            }
                        }
                    }
                }
                .listRowBackground(palette.elevatedSurface)

                Section {
                    Toggle("Spoken Agent Replies", isOn: $store.spokenRepliesEnabled)
                    if store.spokenRepliesEnabled {
                        Picker("Voice", selection: $store.ttsVoiceIdentifier) {
                            Text("System Default").tag("")
                            ForEach(availableVoices, id: \.identifier) { voice in
                                Text("\(voice.name) (\(voice.language))").tag(voice.identifier)
                            }
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            HStack {
                                Text("Speech Rate")
                                Spacer()
                                Text(String(format: "%.2f×", store.ttsSpeechRate))
                                    .font(.footnote.monospaced())
                                    .foregroundStyle(palette.secondaryText)
                            }
                            Slider(
                                value: $store.ttsSpeechRate,
                                in: SyncedPrefsCodec.minSpeechRateMultiplier...SyncedPrefsCodec.maxSpeechRateMultiplier,
                                step: 0.05
                            )
                        }
                        if store.voiceController.isSpeaking {
                            Button("Stop Speaking", role: .destructive) {
                                store.voiceController.stopSpeaking()
                            }
                        }
                    }
                    Toggle("Voice / Mobile Concise Mode", isOn: $store.conciseMode)
                    Toggle("Auto-Send Push-to-Talk", isOn: $store.pttAutoSend)
                    Toggle("Direct Audio Clip Recording", isOn: $store.pttRawAudio)
                } header: {
                    Text("Voice")
                } footer: {
                    Text("Concise mode appends a brief, speakable response directive to new sessions. Direct Audio Clip Recording attaches recorded audio directly to multimodal agents instead of speech-to-text.")
                }
                .listRowBackground(palette.elevatedSurface)

                Section("About") {
                    HStack {
                        Text("Version")
                        Spacer()
                        Text(appVersion)
                            .font(.footnote.monospaced())
                            .foregroundStyle(palette.secondaryText)
                    }
                    if let siteUrl = URL(string: "https://redstart.westness.cc") {
                        Link("Website", destination: siteUrl)
                    }
                    if let repoUrl = URL(string: "https://github.com/bradwestness/redstart") {
                        Link("GitHub Repository", destination: repoUrl)
                    }
                }
                .listRowBackground(palette.elevatedSurface)
            }
            .scrollContentBackground(.hidden)
            .background(palette.canvas)
            .tint(palette.primary)
            .navigationTitle("Preferences")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                }
            }
            .task {
                availableVoices = SyncedPrefsCodec.availableVoicesForCurrentLanguage()
                await store.refreshSyncedPreferencesFromHost()
            }
        }
    }

    private func triggerSyncAcrossHosts() async {
        isSyncingSettings = true
        syncStatusMessage = nil
        let (ok, message) = await store.syncSettingsAcrossHosts()
        isSyncingSettings = false
        syncStatusMessage = message
        syncStatusIsError = !ok
    }
}
