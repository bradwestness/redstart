import RedstartCore
import SwiftUI

struct DisplayAttentionEntry: Identifiable {
    let id: String
    let hostId: String?
    let hostName: String
    let hostWsUrl: String?
    let isSelf: Bool
    let item: CoreAttentionItem
}

struct AttentionEntryCard: View {
    let entry: DisplayAttentionEntry
    let showHostBadge: Bool
    let isBusy: Bool
    let palette: RedstartPalette
    let onJump: () -> Void
    let onPermission: (String?, Bool) -> Void
    let onElicitation: (String) -> Void
    let onResolveInterruptedRun: (String) -> Void
    let onResolveParkedWait: (CoreParkedWaitActionRequest) -> Void
    let onMarkRead: () -> Void

    @State private var parkedReplyText = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                kindBadge
                if showHostBadge {
                    Text("@\(entry.hostName)")
                        .font(.caption2.monospaced())
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(palette.tonalFill, in: Capsule())
                        .foregroundStyle(palette.secondaryText)
                }
                Spacer()
                Text(entry.item.agentLabel)
                    .font(.caption2)
                    .foregroundStyle(palette.secondaryText)
            }

            Text(entry.item.sessionTitle.isEmpty ? "Session" : entry.item.sessionTitle)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(palette.primaryText)
                .lineLimit(1)

            if !entry.item.summary.isEmpty {
                Text(entry.item.summary)
                    .font(.caption)
                    .foregroundStyle(palette.secondaryText)
                    .lineLimit(3)
            }

            if let wait = entry.item.parkedWait,
               wait.waitKind == "human",
               wait.inputKind == "text"
            {
                HStack(spacing: 6) {
                    TextField("Type reply…", text: $parkedReplyText)
                        .textFieldStyle(.roundedBorder)
                        .font(.caption)
                        .disabled(isBusy)
                    Button("Send") {
                        let trimmed = parkedReplyText.trimmingCharacters(in: .whitespacesAndNewlines)
                        guard !trimmed.isEmpty else { return }
                        parkedReplyText = ""
                        onResolveParkedWait(
                            CoreParkedWaitActionRequest(
                                action: "respond",
                                approved: true,
                                text: trimmed,
                                selectedOption: nil
                            )
                        )
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.mini)
                    .disabled(isBusy || parkedReplyText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    actionButtons
                    Button("Open") { onJump() }
                        .buttonStyle(.bordered)
                        .controlSize(.mini)
                }
            }
            .disabled(isBusy)
        }
        .padding(12)
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(palette.hairline, lineWidth: 1)
        )
    }

    @ViewBuilder
    private var actionButtons: some View {
        if let perm = entry.item.permission, !perm.hasQuestions {
            if let allowOpt = perm.options.first(where: { $0.kind.lowercased().contains("allow") }) {
                Button(allowOpt.name) { onPermission(allowOpt.optionId, false) }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.mini)
            }
            Button("Deny") { onPermission(nil, true) }
                .buttonStyle(.bordered)
                .controlSize(.mini)
        } else if let elic = entry.item.elicitation {
            if elic.mode != "form" || elic.requiredFieldsCount == 0 {
                Button("Accept") { onElicitation("accept") }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.mini)
            }
            Button("Decline") { onElicitation("decline") }
                .buttonStyle(.bordered)
                .controlSize(.mini)
        } else if let run = entry.item.interruptedRun {
            Button("Resume") { onResolveInterruptedRun("resume") }
                .buttonStyle(.borderedProminent)
                .controlSize(.mini)
            if run.hasCheckpoint {
                Button("Rewind & Retry") { onResolveInterruptedRun("rewind-retry") }
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
            }
            Button("Cancel", role: .destructive) { onResolveInterruptedRun("cancel") }
                .buttonStyle(.bordered)
                .controlSize(.mini)
        } else if let wait = entry.item.parkedWait {
            parkedWaitButtons(wait)
        } else if entry.item.kind == "unread_turn" {
            Button("Mark Read") { onMarkRead() }
                .buttonStyle(.bordered)
                .controlSize(.mini)
        }
    }

    @ViewBuilder
    private func parkedWaitButtons(_ wait: CoreAttentionParkedWait) -> some View {
        if wait.waitKind == "human" {
            let mode = wait.inputKind ?? "confirm"
            if mode == "choice" && !wait.options.isEmpty {
                ForEach(Array(wait.options.prefix(4)), id: \.self) { opt in
                    Button(opt) {
                        onResolveParkedWait(
                            CoreParkedWaitActionRequest(
                                action: "respond",
                                approved: true,
                                text: nil,
                                selectedOption: opt
                            )
                        )
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.mini)
                }
            } else if mode != "text" {
                Button("Approve") {
                    onResolveParkedWait(
                        CoreParkedWaitActionRequest(
                            action: "respond",
                            approved: true,
                            text: nil,
                            selectedOption: nil
                        )
                    )
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.mini)
                Button("Decline") {
                    onResolveParkedWait(
                        CoreParkedWaitActionRequest(
                            action: "respond",
                            approved: false,
                            text: nil,
                            selectedOption: nil
                        )
                    )
                }
                .buttonStyle(.bordered)
                .controlSize(.mini)
            }
            Button("Cancel", role: .destructive) {
                onResolveParkedWait(
                    CoreParkedWaitActionRequest(
                        action: "cancel",
                        approved: nil,
                        text: nil,
                        selectedOption: nil
                    )
                )
            }
            .buttonStyle(.bordered)
            .controlSize(.mini)
        } else {
            Button("Wake Now") {
                onResolveParkedWait(
                    CoreParkedWaitActionRequest(
                        action: "wake",
                        approved: nil,
                        text: nil,
                        selectedOption: nil
                    )
                )
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.mini)
            Button("Cancel", role: .destructive) {
                onResolveParkedWait(
                    CoreParkedWaitActionRequest(
                        action: "cancel",
                        approved: nil,
                        text: nil,
                        selectedOption: nil
                    )
                )
            }
            .buttonStyle(.bordered)
            .controlSize(.mini)
        }
    }

    private var kindBadge: some View {
        let (label, tint): (String, Color) = switch entry.item.kind {
        case "permission": ("Approval", palette.cautionText)
        case "elicitation", "waiting_human": ("Input", palette.infoText)
        case "interrupted_run": ("Interrupted", palette.errText)
        case "parked_wait":
            entry.item.parkedWait?.waitKind == "human"
                ? ("Waiting for You", palette.cautionText)
                : ("Waiting", palette.purpleText)
        default: ("Unread", palette.okText)
        }
        return Text(label)
            .font(.caption2.weight(.semibold))
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .background(tint.opacity(0.14), in: Capsule())
            .foregroundStyle(tint)
    }
}
