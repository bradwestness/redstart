import SwiftUI

struct PreferencesSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var appVersion: String {
        let short = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.12"
        let build = Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? "1"
        return "\(short) (\(build))"
    }

    var body: some View {
        NavigationStack {
            Form {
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

                Section("Voice") {
                    Toggle("Spoken Agent Replies", isOn: $store.spokenRepliesEnabled)
                }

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
            }
            .navigationTitle("Preferences")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
    }
}
