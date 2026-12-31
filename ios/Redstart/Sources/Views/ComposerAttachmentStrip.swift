import SwiftUI
import UIKit

/// Horizontal preview strip of queued images & text/code attachments above the composer input.
struct ComposerAttachmentStrip: View {
    let attachments: [PendingComposerAttachment]
    let palette: RedstartPalette
    let onRemove: (UUID) -> Void

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(attachments) { item in
                    attachmentChip(item)
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
        }
    }

    private func attachmentChip(_ item: PendingComposerAttachment) -> some View {
        HStack(spacing: 6) {
            switch item.kind {
            case .image(_, let previewData):
                if let uiImage = UIImage(data: previewData) {
                    Image(uiImage: uiImage)
                        .resizable()
                        .scaledToFill()
                        .frame(width: 28, height: 28)
                        .clipShape(RoundedRectangle(cornerRadius: 6))
                } else {
                    Image(systemName: "photo")
                        .foregroundStyle(palette.infoText)
                }
            case .audio:
                Image(systemName: "waveform")
                    .foregroundStyle(palette.primary)
            case .resource:
                Image(systemName: "doc.text")
                    .foregroundStyle(palette.infoText)
            }

            VStack(alignment: .leading, spacing: 1) {
                Text(item.displayName)
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(palette.primaryText)
                    .lineLimit(1)
                Text(WorkspaceFormatters.formatByteCount(Int64(item.byteCount)))
                    .font(.system(size: 10).monospacedDigit())
                    .foregroundStyle(palette.secondaryText)
            }
            .frame(maxWidth: 120, alignment: .leading)

            Button {
                onRemove(item.id)
            } label: {
                Image(systemName: "xmark.circle.fill")
                    .font(.caption)
                    .foregroundStyle(palette.secondaryText)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Remove \(item.displayName)")
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 5)
        .background(palette.tonalFill, in: RoundedRectangle(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(palette.hairline, lineWidth: 1))
    }
}

/// Live dictation and direct audio clip recording status strip above the composer input.
struct ComposerVoiceStatusBanner: View {
    @Bindable var store: RedstartAppStore
    let palette: RedstartPalette
    let canSend: Bool
    let onAttachClip: () -> Void

    var body: some View {
        if store.audioClipRecorder.isRecording {
            HStack(spacing: 8) {
                Circle().fill(palette.errText).frame(width: 8, height: 8)
                Text("Recording clip \(AudioClipEncoder.formatDuration(store.audioClipRecorder.elapsedSeconds))…")
                    .font(.caption.monospacedDigit().weight(.medium))
                    .foregroundStyle(palette.primaryText)
                Spacer()
                Button("Cancel") { store.audioClipRecorder.cancelRecording() }
                    .font(.caption2.weight(.semibold))
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
                Button("Attach", action: onAttachClip)
                    .font(.caption2.weight(.semibold))
                    .buttonStyle(.borderedProminent)
                    .controlSize(.mini)
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
        } else {
            dictationBanner
        }
    }

    @ViewBuilder
    private var dictationBanner: some View {
        switch store.voiceController.state {
        case .idle:
            EmptyView()
        case .requestingPermission:
            HStack(spacing: 8) {
                ProgressView().controlSize(.mini)
                Text("Requesting microphone & speech access…")
                    .font(.caption)
                    .foregroundStyle(palette.secondaryText)
                Spacer()
            }
            .padding(.horizontal, 14)
            .padding(.top, 8)
        case .listening(_, let locked):
            HStack(spacing: 8) {
                Circle().fill(palette.errText).frame(width: 8, height: 8)
                Text(locked ? "Listening (hands-free)…" : "Hold to talk · Slide left to lock")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.primaryText)
                ProgressView(value: store.voiceController.audioLevel, total: 1.0)
                    .tint(palette.primary)
                    .frame(width: 48)
                Spacer()
                Button("OLED") { store.enterHandsFreeMode() }
                    .font(.caption2.weight(.semibold))
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
                Button("Cancel") { store.voiceController.cancelDictation() }
                    .font(.caption2.weight(.semibold))
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
                Button("Done") {
                    store.voiceController.finishDictation()
                    if store.pttAutoSend && canSend { store.sendPrompt() }
                }
                .font(.caption2.weight(.semibold))
                .buttonStyle(.borderedProminent)
                .controlSize(.mini)
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
        case .error(let msg):
            HStack(spacing: 8) {
                Image(systemName: "mic.slash.fill").foregroundStyle(palette.errText)
                Text(msg).font(.caption2).foregroundStyle(palette.errText).lineLimit(2)
                Spacer()
                Button { store.voiceController.state = .idle } label: {
                    Image(systemName: "xmark").font(.caption2).foregroundStyle(palette.secondaryText)
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
        }
    }
}
