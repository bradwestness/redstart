import SwiftUI
import UIKit

/// Structured `.task(id:)` identity for `HostDiagramCardView` renders, avoiding raw token
/// retention and string delimiter collisions while re-triggering after `clearCache()` epochs.
struct HostDiagramRenderTaskKey: Equatable, Hashable, Sendable {
    let hostBaseUrl: String
    let tokenFingerprint: String
    let diagramCacheEpoch: UInt64
    let kind: HostDiagramKind
    let isDark: Bool
    let maxWidth: Int
    let isStreaming: Bool
    let source: String
}

/// Native Mermaid diagram and block LaTeX math card rendered server-side to high-DPI PNG
/// via `HostDiagramRenderer`, with instant Source/Diagram toggle and clean code fallback.
struct HostDiagramCardView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass

    let kind: HostDiagramKind
    let title: String?
    let source: String
    let isStreaming: Bool
    let hostBaseUrl: String?
    let authToken: String?
    var diagramCacheEpoch: UInt64 = 0
    let textSize: ChatTextSize
    let palette: RedstartPalette

    @State private var renderedImage: UIImage?
    @State private var isLoading = false
    @State private var showSource = false
    @State private var copied = false

    private var isDark: Bool { colorScheme == .dark }

    private var requestedMaxWidth: Int {
        horizontalSizeClass == .regular ? 640 : 340
    }

    private var renderTaskKey: HostDiagramRenderTaskKey {
        Self.makeRenderTaskKey(
            hostBaseUrl: hostBaseUrl,
            authToken: authToken,
            diagramCacheEpoch: diagramCacheEpoch,
            kind: kind,
            isDark: isDark,
            maxWidth: requestedMaxWidth,
            isStreaming: isStreaming,
            source: source
        )
    }

    static func makeRenderTaskKey(
        hostBaseUrl: String?,
        authToken: String?,
        diagramCacheEpoch: UInt64,
        kind: HostDiagramKind,
        isDark: Bool,
        maxWidth: Int,
        isStreaming: Bool,
        source: String
    ) -> HostDiagramRenderTaskKey {
        HostDiagramRenderTaskKey(
            hostBaseUrl: hostBaseUrl ?? "",
            tokenFingerprint: HostDiagramRenderer.tokenFingerprint(authToken),
            diagramCacheEpoch: diagramCacheEpoch,
            kind: kind,
            isDark: isDark,
            maxWidth: maxWidth,
            isStreaming: isStreaming,
            source: source
        )
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            headerBar
            contentArea
        }
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .stroke(palette.hairline, lineWidth: 1)
        )
        .task(id: renderTaskKey) {
            await loadDiagramIfNeeded()
        }
    }

    private var headerBar: some View {
        HStack(spacing: 8) {
            Image(systemName: kind == .mermaid ? "point.3.connected.trianglepath.dotted" : "function")
                .font(.caption2)
                .foregroundStyle(palette.primary)
            Text(title?.isEmpty == false ? title! : kind.displayLabel)
                .font(.caption2.monospaced().weight(.semibold))
                .foregroundStyle(palette.secondaryText)
                .lineLimit(1)

            Spacer()

            if renderedImage != nil {
                Button {
                    withAnimation(.easeInOut(duration: 0.16)) {
                        showSource.toggle()
                    }
                } label: {
                    Label(
                        showSource ? "Diagram" : "Source",
                        systemImage: showSource ? "photo" : "chevron.left.forwardslash.chevron.right"
                    )
                    .font(.caption2.weight(.medium))
                    .foregroundStyle(palette.secondaryText)
                }
                .buttonStyle(.plain)
            }

            Button {
                UIPasteboard.general.string = source
                copied = true
                Task {
                    try? await Task.sleep(nanoseconds: 1_500_000_000)
                    copied = false
                }
            } label: {
                Label(copied ? "Copied" : "Copy", systemImage: copied ? "checkmark" : "doc.on.doc")
                    .font(.caption2.weight(.medium))
                    .foregroundStyle(copied ? palette.okText : palette.secondaryText)
            }
            .buttonStyle(.plain)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(palette.tonalFill)
    }

    @ViewBuilder
    private var contentArea: some View {
        if let image = renderedImage, !showSource {
            Image(uiImage: image)
                .resizable()
                .interpolation(.high)
                .aspectRatio(contentMode: .fit)
                .frame(
                    maxWidth: max(image.size.width, 48),
                    maxHeight: kind == .math ? 220 : 520
                )
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .center)
                .background(palette.elevatedSurface)
        } else {
            VStack(alignment: .leading, spacing: 0) {
                if isLoading && !isStreaming {
                    HStack(spacing: 6) {
                        ProgressView().controlSize(.mini)
                        Text(kind == .mermaid ? "Rendering diagram…" : "Rendering equation…")
                            .font(.caption2)
                            .foregroundStyle(palette.secondaryText)
                    }
                    .padding(.horizontal, 10)
                    .padding(.top, 8)
                }

                ScrollView(.horizontal, showsIndicators: true) {
                    Text(source)
                        .font(RedstartTypography.codeFont(size: textSize))
                        .foregroundStyle(palette.primaryText)
                        .textSelection(.enabled)
                        .padding(10)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(palette.elevatedSurface)
        }
    }

    private func loadDiagramIfNeeded() async {
        guard !isStreaming,
              let hostBaseUrl,
              !hostBaseUrl.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        else {
            isLoading = false
            if hostBaseUrl?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true {
                renderedImage = nil
            }
            return
        }

        isLoading = true
        let result = await HostDiagramRenderer.shared.render(
            wsUrl: hostBaseUrl,
            token: authToken,
            kind: kind,
            source: source,
            isDark: isDark,
            maxWidth: requestedMaxWidth
        )
        guard !Task.isCancelled else { return }
        isLoading = false
        renderedImage = result?.image
    }
}
