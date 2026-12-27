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
