import SwiftUI

struct ComposerMarkdownSection: View {
    let showToolbar: Bool
    let showPreview: Bool
    let rawMarkdown: String
    let fontFamily: ChatFontFamily
    let textSize: ChatTextSize
    let palette: RedstartPalette
    var hostBaseUrl: String? = nil
    var authToken: String? = nil
    var diagramCacheEpoch: UInt64 = 0
    let onAction: (ComposerMarkdownAction) -> Void
    let onTogglePreview: () -> Void

    var body: some View {
        if showToolbar {
            ComposerMarkdownToolbar(
                palette: palette,
                previewOpen: showPreview,
                onAction: onAction,
                onTogglePreview: onTogglePreview
            )
        }

        if showPreview,
           !rawMarkdown.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        {
            ComposerMarkdownPreviewCard(
                rawMarkdown: rawMarkdown,
                fontFamily: fontFamily,
                textSize: textSize,
                palette: palette,
                hostBaseUrl: hostBaseUrl,
                authToken: authToken,
                diagramCacheEpoch: diagramCacheEpoch
            )
        }
    }
}

struct ComposerMarkdownToolbar: View {
    let palette: RedstartPalette
    let previewOpen: Bool
    let onAction: (ComposerMarkdownAction) -> Void
    let onTogglePreview: () -> Void

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 4) {
                ForEach(ComposerMarkdownAction.allCases) { action in
                    toolbarButton(for: action)
                }

                Divider()
                    .frame(height: 16)
                    .overlay(palette.hairline)
                    .padding(.horizontal, 2)

                Button(action: onTogglePreview) {
                    HStack(spacing: 4) {
                        Image(systemName: previewOpen ? "eye.fill" : "eye")
                            .font(.system(size: 12, weight: .medium))
                        Text("Preview")
                            .font(.caption2.weight(.medium))
                    }
                    .foregroundStyle(previewOpen ? palette.primary : palette.secondaryText)
                    .padding(.horizontal, 8)
                    .frame(height: 28)
                    .background(
                        previewOpen ? palette.primaryContainer : palette.tonalFill,
                        in: RoundedRectangle(cornerRadius: 7, style: .continuous)
                    )
                }
                .buttonStyle(.plain)
                .accessibilityLabel(previewOpen ? "Hide Markdown preview" : "Preview Markdown")
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
        }
    }

    @ViewBuilder
    private func toolbarButton(for action: ComposerMarkdownAction) -> some View {
        let base = Button {
            onAction(action)
        } label: {
            Image(systemName: action.systemImage)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(palette.secondaryText)
                .frame(width: 30, height: 28)
                .background(palette.tonalFill, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(action.label)

        switch action {
        case .bold:
            base.keyboardShortcut("b", modifiers: .command)
        case .italic:
            base.keyboardShortcut("i", modifiers: .command)
        case .inlineCode:
            base.keyboardShortcut("e", modifiers: .command)
        case .strikethrough:
            base.keyboardShortcut("x", modifiers: [.command, .shift])
        case .codeBlock:
            base.keyboardShortcut("c", modifiers: [.command, .shift])
        case .quote:
            base
        }
    }
}

struct ComposerMarkdownPreviewCard: View {
    let rawMarkdown: String
    let fontFamily: ChatFontFamily
    let textSize: ChatTextSize
    let palette: RedstartPalette
    var hostBaseUrl: String? = nil
    var authToken: String? = nil
    var diagramCacheEpoch: UInt64 = 0

    var body: some View {
        ScrollView {
            MarkdownBlocksView(
                rawMarkdown: rawMarkdown,
                isStreaming: false,
                fontFamily: fontFamily,
                textSize: textSize,
                palette: palette,
                hostBaseUrl: hostBaseUrl,
                authToken: authToken,
                diagramCacheEpoch: diagramCacheEpoch
            )
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
        }
        .frame(maxHeight: 160)
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(palette.hairline, lineWidth: 1)
        )
        .padding(.horizontal, 12)
        .padding(.top, 8)
    }
}
