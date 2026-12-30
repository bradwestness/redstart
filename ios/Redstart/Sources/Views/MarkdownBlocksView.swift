import RedstartCore
import SwiftUI
import UIKit

/// Renders structured `CoreMarkdownBlock` arrays produced by `redstart-core`'s `parseMarkdownBlocks`.
struct MarkdownBlocksView: View {
    let rawMarkdown: String
    let isStreaming: Bool
    let fontFamily: ChatFontFamily
    let textSize: ChatTextSize
    let palette: RedstartPalette
    var hostBaseUrl: String? = nil
    var authToken: String? = nil
    var diagramCacheEpoch: UInt64 = 0

    var body: some View {
        let healed = isStreaming ? healStreamingMarkdown(raw: rawMarkdown) : rawMarkdown
        let blocks = parseMarkdownBlocks(raw: healed)

        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                blockView(block)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder
    private func blockView(_ block: CoreMarkdownBlock) -> some View {
        switch block {
        case .text(let text):
            MarkdownProseText(
                markdown: text,
                fontFamily: fontFamily,
                textSize: textSize,
                palette: palette
            )
        case .code(let language, let code, _):
            if language.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "mermaid" {
                HostDiagramCardView(
                    kind: .mermaid,
                    title: nil,
                    source: code,
                    isStreaming: isStreaming,
                    hostBaseUrl: hostBaseUrl,
                    authToken: authToken,
                    diagramCacheEpoch: diagramCacheEpoch,
                    textSize: textSize,
                    palette: palette
                )
            } else {
                CodeBlockCard(
                    language: language,
                    code: code,
                    textSize: textSize,
                    palette: palette
                )
            }
        case .math(let latex, _):
            HostDiagramCardView(
                kind: .math,
                title: nil,
                source: latex,
                isStreaming: isStreaming,
                hostBaseUrl: hostBaseUrl,
                authToken: authToken,
                diagramCacheEpoch: diagramCacheEpoch,
                textSize: textSize,
                palette: palette
            )
        case .table(let headers, _, let rows):
            MarkdownTableCard(headers: headers, rows: rows, palette: palette)
        case .image(let alt, let url):
            HStack(spacing: 6) {
                Image(systemName: "photo")
                    .foregroundStyle(palette.secondaryText)
                Text(alt.isEmpty ? url : alt)
                    .font(.caption)
                    .foregroundStyle(palette.secondaryText)
                    .lineLimit(1)
            }
            .padding(8)
            .background(palette.tonalFill, in: RoundedRectangle(cornerRadius: 8))
        case .blockquote(let text):
            HStack(alignment: .top, spacing: 10) {
                RoundedRectangle(cornerRadius: 2)
                    .fill(palette.secondaryText.opacity(0.45))
                    .frame(width: 3)
                MarkdownProseText(
                    markdown: text,
                    fontFamily: fontFamily,
                    textSize: textSize,
                    palette: palette
                )
                .foregroundStyle(palette.secondaryText)
            }
            .padding(.vertical, 2)
        case .callout(let kind, let text):
            CalloutCard(
                kind: kind,
                text: text,
                fontFamily: fontFamily,
                textSize: textSize,
                palette: palette
            )
        case .taskList(let items):
            VStack(alignment: .leading, spacing: 6) {
                ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: item.checked ? "checkmark.square.fill" : "square")
                            .foregroundStyle(item.checked ? palette.okText : palette.secondaryText)
                            .font(.subheadline)
                            .padding(.top, 2)
                        MarkdownProseText(
                            markdown: item.text,
                            fontFamily: fontFamily,
                            textSize: textSize,
                            palette: palette
                        )
                    }
                    .padding(.leading, CGFloat(item.indentLevel) * 14)
                }
            }
        case .horizontalRule:
            Divider().overlay(palette.hairline)
        }
    }
}

/// Sanitizes inline Markdown `AttributedString` links so untrusted agent output can only open
/// safe web URLs (`http`/`https`) or workspace `file://` links (handled in-app via the server),
/// stripping deep-link schemes like `redstart://`, `javascript:`, or `data:`.
enum MarkdownLinkSanitizer {
    static func isSafeFileLinkUrl(_ url: URL) -> Bool {
        guard url.isFileURL else { return false }
        if let host = url.host, !host.isEmpty, host.lowercased() != "localhost" {
            return false
        }
        // Inspect the raw URI before Foundation normalizes `..` segments inside `url.path`.
        let absStr = url.absoluteString
        guard absStr.lowercased().hasPrefix("file://") else { return false }
        let afterScheme = String(absStr.dropFirst("file://".count))
        let noFragment = afterScheme.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false)
            .first.map(String.init) ?? ""
        let noQuery = noFragment.split(separator: "?", maxSplits: 1, omittingEmptySubsequences: false)
            .first.map(String.init) ?? ""
        let decodedRaw = noQuery.removingPercentEncoding ?? noQuery
        if decodedRaw.split(separator: "/").contains("..")
            || decodedRaw.split(separator: "\\").contains("..")
            || decodedRaw.unicodeScalars.contains(where: { $0.value <= 0x1F || $0 == "<" || $0 == ">" }) {
            return false
        }
        let path = url.path
        guard !path.isEmpty else { return false }
        if path.unicodeScalars.contains(where: { $0.value <= 0x1F || $0 == "<" || $0 == ">" }) {
            return false
        }
        return !path.split(separator: "/").contains("..")
    }

    static func resolveWorkspaceFilePath(url: URL, cwd: String) -> String? {
        guard isSafeFileLinkUrl(url) else { return nil }
        let rawPath = url.path
        let normTarget = normalizeHomeAlias(rawPath)
        let normCwd = normalizeHomeAlias(cwd)
        if !normCwd.isEmpty, normTarget.hasPrefix("\(normCwd)/") {
            return String(normTarget.dropFirst(normCwd.count + 1))
        }
        return rawPath
    }

    private static func normalizeHomeAlias(_ path: String) -> String {
        var trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.hasPrefix("/var/home/") {
            trimmed = "/home/" + trimmed.dropFirst("/var/home/".count)
        }
        while trimmed.count > 1 && trimmed.hasSuffix("/") {
            trimmed.removeLast()
        }
        return trimmed
    }

    static func sanitizedAttributedMarkdown(_ markdown: String) -> AttributedString? {
        let opts = AttributedString.MarkdownParsingOptions(
            interpretedSyntax: .inlineOnlyPreservingWhitespace
        )
        guard var attributed = try? AttributedString(markdown: markdown, options: opts) else {
            return nil
        }
        let unsafeRanges: [Range<AttributedString.Index>] = attributed.runs[\.link].compactMap { link, range in
            guard let url = link else { return nil }
            let allowed = isSafeWebLinkUrl(url: url.absoluteString) || isSafeFileLinkUrl(url)
            return allowed ? nil : range
        }
        for range in unsafeRanges {
            attributed[range].link = nil
        }
        return attributed
    }
}

private struct MarkdownProseText: View {
    let markdown: String
    let fontFamily: ChatFontFamily
    let textSize: ChatTextSize
    let palette: RedstartPalette

    var body: some View {
        Group {
            if let attributed = InlineMathFormatter.attributedMarkdown(
                markdown,
                basePointSize: textSize.bodyPointSize
            ) {
                Text(attributed)
            } else {
                Text(markdown)
            }
        }
        .font(RedstartTypography.proseFont(family: fontFamily, size: textSize))
        .foregroundStyle(palette.primaryText)
        .lineSpacing(4)
        .textSelection(.enabled)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct CodeBlockCard: View {
    let language: String
    let code: String
    let textSize: ChatTextSize
    let palette: RedstartPalette

    @State private var copied = false

    private var isDiff: Bool {
        isUnifiedDiff(language: language, code: code)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(language.isEmpty ? "code" : language)
                    .font(.caption2.monospaced().weight(.semibold))
                    .foregroundStyle(palette.secondaryText)
                Spacer()
                Button {
                    UIPasteboard.general.string = code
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

            ScrollView(.horizontal, showsIndicators: true) {
                if isDiff {
                    VStack(alignment: .leading, spacing: 1) {
                        ForEach(Array(code.components(separatedBy: "\n").enumerated()), id: \.offset) { _, line in
                            Text(line.isEmpty ? " " : line)
                                .font(RedstartTypography.codeFont(size: textSize))
                                .foregroundStyle(diffLineColor(line))
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(.horizontal, 10)
                                .background(diffLineBackground(line))
                        }
                    }
                    .padding(.vertical, 8)
                } else {
                    Text(code)
                        .font(RedstartTypography.codeFont(size: textSize))
                        .foregroundStyle(palette.primaryText)
                        .textSelection(.enabled)
                        .padding(10)
                }
            }
            .background(palette.elevatedSurface)
        }
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .stroke(palette.hairline, lineWidth: 1)
        )
    }

    private func diffLineColor(_ line: String) -> Color {
        if line.hasPrefix("+") && !line.hasPrefix("+++") { return palette.okText }
        if line.hasPrefix("-") && !line.hasPrefix("---") { return palette.errText }
        if line.hasPrefix("@@") { return palette.infoText }
        return palette.primaryText
    }

    private func diffLineBackground(_ line: String) -> Color {
        if line.hasPrefix("+") && !line.hasPrefix("+++") { return palette.okText.opacity(0.10) }
        if line.hasPrefix("-") && !line.hasPrefix("---") { return palette.errText.opacity(0.10) }
        return .clear
    }
}

private struct MarkdownTableCard: View {
    let headers: [String]
    let rows: [[String]]
    let palette: RedstartPalette

    var body: some View {
        ScrollView(.horizontal, showsIndicators: true) {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 0) {
                    ForEach(Array(headers.enumerated()), id: \.offset) { _, header in
                        Text(header)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(palette.primaryText)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 7)
                            .frame(minWidth: 96, alignment: .leading)
                    }
                }
                .background(palette.tonalFill)

                ForEach(Array(rows.enumerated()), id: \.offset) { rowIdx, row in
                    Divider().overlay(palette.hairline)
                    HStack(spacing: 0) {
                        ForEach(Array(row.enumerated()), id: \.offset) { _, cell in
                            Text(cell)
                                .font(.caption)
                                .foregroundStyle(palette.primaryText)
                                .padding(.horizontal, 10)
                                .padding(.vertical, 6)
                                .frame(minWidth: 96, alignment: .leading)
                        }
                    }
                    .background(rowIdx.isMultiple(of: 2) ? palette.elevatedSurface : palette.chromeSurface)
                }
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .stroke(palette.hairline, lineWidth: 1)
        )
    }
}

private struct CalloutCard: View {
    let kind: CoreCalloutKind
    let text: String
    let fontFamily: ChatFontFamily
    let textSize: ChatTextSize
    let palette: RedstartPalette

    var body: some View {
        let (title, icon, tint) = calloutMeta
        VStack(alignment: .leading, spacing: 6) {
            Label(title, systemImage: icon)
                .font(.caption.weight(.semibold))
                .foregroundStyle(tint)
            Group {
                if let attributed = InlineMathFormatter.attributedMarkdown(
                    text,
                    basePointSize: max(13.5, textSize.bodyPointSize - 1.0)
                ) {
                    Text(attributed)
                } else {
                    Text(text)
                }
            }
            .font(.subheadline)
            .foregroundStyle(palette.primaryText)
            .lineSpacing(3)
            .textSelection(.enabled)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(10)
        .background(tint.opacity(0.08), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .stroke(tint.opacity(0.32), lineWidth: 1)
        )
    }

    private var calloutMeta: (String, String, Color) {
        switch kind {
        case .note: ("Note", "info.circle.fill", palette.infoText)
        case .tip: ("Tip", "lightbulb.fill", palette.okText)
        case .important: ("Important", "exclamationmark.bubble.fill", palette.purpleText)
        case .warning: ("Warning", "exclamationmark.triangle.fill", palette.warnText)
        case .caution: ("Caution", "octagon.fill", palette.errText)
        }
    }
}
