import RedstartCore
import SwiftUI

struct ComposerDockView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    private var canSend: Bool {
        store.isConnected && !store.composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        VStack(spacing: 0) {
            Divider().overlay(palette.hairline)

            if !store.queuedPrompts.isEmpty {
                queuedTray
            }

            if !store.configOptions.isEmpty || !store.slashCommands.isEmpty {
                controlsRail
            }

            HStack(alignment: .bottom, spacing: 8) {
                TextField(
                    store.isGenerating ? "Queue or steer follow-up…" : "Message agent…",
                    text: $store.composerText,
                    axis: .vertical
                )
                .lineLimit(1...6)
                .textFieldStyle(.plain)
                .padding(.horizontal, 12)
                .padding(.vertical, 9)
                .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 18, style: .continuous)
                        .stroke(palette.hairline, lineWidth: 1)
                )

                if store.isGenerating {
                    if canSend {
                        Menu {
                            Button {
                                store.sendPrompt(queueMode: "steer")
                            } label: {
                                Label("Steer Now", systemImage: "bolt.fill")
                            }
                            Button {
                                store.sendPrompt(queueMode: "queue")
                            } label: {
                                Label("Queue After Turn", systemImage: "text.append")
                            }
                        } label: {
                            Image(systemName: "arrow.up.circle.fill")
                                .font(.system(size: 30))
                                .foregroundStyle(palette.primary)
                        }
                        .accessibilityLabel("Queue or steer message")
                    }

                    Button {
                        store.cancelActiveTurn()
                    } label: {
                        Image(systemName: "stop.circle.fill")
                            .font(.system(size: 30))
                            .foregroundStyle(palette.errText)
                    }
                    .accessibilityLabel("Stop generating")
                } else {
                    Button {
                        store.sendPrompt()
                    } label: {
                        Image(systemName: "arrow.up.circle.fill")
                            .font(.system(size: 30))
                            .foregroundStyle(canSend ? palette.primary : palette.secondaryText.opacity(0.45))
                    }
                    .disabled(!canSend)
                    .accessibilityLabel("Send message")
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
        }
        .background(palette.chromeSurface)
    }

    private var queuedTray: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(store.queuedPrompts, id: \.id) { item in
                    HStack(spacing: 6) {
                        Image(systemName: "clock")
                            .font(.caption2)
                            .foregroundStyle(palette.warnText)
                        Text(item.displayLabel)
                            .font(.caption)
                            .lineLimit(1)
                        Button {
                            store.deleteQueuedPrompt(id: item.id)
                        } label: {
                            Image(systemName: "xmark.circle.fill")
                                .font(.caption)
                                .foregroundStyle(palette.secondaryText)
                        }
                        .buttonStyle(.plain)
                    }
                    .padding(.horizontal, 9)
                    .padding(.vertical, 5)
                    .background(palette.tonalFill, in: Capsule())
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
        }
    }

    private var controlsRail: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                if !store.slashCommands.isEmpty {
                    Menu {
                        ForEach(store.slashCommands, id: \.name) { cmd in
                            let displayName = TimelineMutationReducer.normalizedSlashCommandName(cmd.name) ?? cmd.name
                            let label = cmd.description.isEmpty ? displayName : "\(displayName) — \(cmd.description)"
                            Button(label) {
                                store.composerText = "\(displayName) "
                            }
                        }
                    } label: {
                        Label("Commands", systemImage: "command")
                            .font(.caption2.weight(.medium))
                            .padding(.horizontal, 9)
                            .padding(.vertical, 5)
                            .background(palette.tonalFill, in: Capsule())
                            .foregroundStyle(palette.secondaryText)
                    }
                }

                ForEach(store.configOptions, id: \.id) { opt in
                    let activeLabel = opt.options.first(where: { $0.value == opt.currentValue })?.name
                        ?? opt.currentValue
                    Menu {
                        ForEach(opt.options, id: \.value) { choice in
                            Button {
                                store.setConfigOption(configId: opt.id, value: choice.value)
                            } label: {
                                if choice.value == opt.currentValue {
                                    Label(choice.name, systemImage: "checkmark")
                                } else {
                                    Text(choice.name)
                                }
                            }
                        }
                    } label: {
                        HStack(spacing: 4) {
                            Text(activeLabel)
                                .lineLimit(1)
                            Image(systemName: "chevron.up.chevron.down")
                                .font(.system(size: 9))
                        }
                        .font(.caption2.weight(.medium))
                        .padding(.horizontal, 9)
                        .padding(.vertical, 5)
                        .background(palette.tonalFill, in: Capsule())
                        .foregroundStyle(palette.primaryText)
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
        }
    }
}
