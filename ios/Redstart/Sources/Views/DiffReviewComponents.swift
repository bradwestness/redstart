import RedstartCore
import SwiftUI

struct DiffCommentTarget: Identifiable, Equatable {
    let id = UUID()
    let filePath: String
    let lineNumber: Int?
    let side: String
    let linePreview: String
}

/// Modal prompt for adding a line-anchored inline diff review comment.
struct DiffReviewCommentComposerSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    let target: DiffCommentTarget
    let onSave: (String) -> Void

    @State private var commentText = ""

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    var body: some View {
        NavigationStack {
            Form {
                Section("Diff Line") {
                    Text(
                        target.lineNumber.map { "\(target.filePath):\($0)" } ?? target.filePath
                    )
                    .font(.caption.monospaced().weight(.semibold))
                    .foregroundStyle(palette.primaryText)
                    if !target.linePreview.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        Text(target.linePreview)
                            .font(.caption.monospaced())
                            .foregroundStyle(palette.secondaryText)
                            .lineLimit(3)
                    }
                }

                Section("Review Comment") {
                    TextEditor(text: $commentText)
                        .frame(minHeight: 96)
                }
            }
            .navigationTitle("Add Review Comment")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Add") {
                        let clean = commentText.trimmingCharacters(in: .whitespacesAndNewlines)
                        guard !clean.isEmpty else { return }
                        onSave(clean)
                        dismiss()
                    }
                    .disabled(commentText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
        }
        .presentationDetents([.medium])
    }
}

/// Floating review tray inside `WorkspacePreviewSheet` showing staged inline diff comments.
struct StagedReviewCommentsBar: View {
    let count: Int
    let palette: RedstartPalette
    let onClear: () -> Void
    let onStageToComposer: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "text.bubble.fill")
                .foregroundStyle(palette.primary)
            Text("\(count) review \(count == 1 ? "comment" : "comments")")
                .font(.caption.weight(.semibold))
                .foregroundStyle(palette.primaryText)
            Spacer()
            Button("Clear", role: .destructive, action: onClear)
                .font(.caption.weight(.medium))
            Button("Send to Composer", action: onStageToComposer)
                .font(.caption.weight(.semibold))
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 14))
        .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(palette.hairline, lineWidth: 1))
        .shadow(color: .black.opacity(0.16), radius: 10, y: 4)
    }
}

/// Clickable `+N -M` working-tree changes pill shown cleanly above the composer dock.
struct TurnChangesPillButton: View {
    let summary: TurnChangesSummary
    let palette: RedstartPalette
    let onTap: () -> Void

    var body: some View {
        Button(action: onTap) {
            HStack(spacing: 6) {
                Image(systemName: "doc.text.magnifyingglass")
                    .font(.caption2)
                    .foregroundStyle(palette.primary)
                Text("\(summary.fileCount) \(summary.fileCount == 1 ? "file" : "files")")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(palette.primaryText)
                if summary.added > 0 {
                    Text("+\(summary.added)")
                        .font(.caption2.monospacedDigit().weight(.semibold))
                        .foregroundStyle(palette.okText)
                }
                if summary.removed > 0 {
                    Text("-\(summary.removed)")
                        .font(.caption2.monospacedDigit().weight(.semibold))
                        .foregroundStyle(palette.errText)
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(palette.elevatedSurface, in: Capsule())
            .overlay(Capsule().strokeBorder(palette.hairline, lineWidth: 1))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(
            "Review \(summary.fileCount) changed files, +\(summary.added) -\(summary.removed)"
        )
    }
}

struct NumberedCodeCard: View {
    let content: String
    let highlight: CoreSemanticHighlight?
    let textSize: ChatTextSize
    let palette: RedstartPalette
    let syntaxPalette: WorkspaceSyntaxPalette

    var body: some View {
        let lines = content.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        let gutterWidth = max(28, CGFloat(String(lines.count).count) * 8 + 10)

        ScrollView(.horizontal, showsIndicators: true) {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(Array(lines.enumerated()), id: \.offset) { idx, line in
                    let spans = (highlight != nil && idx < (highlight?.lines.count ?? 0))
                        ? highlight?.lines[idx]
                        : nil
                    HStack(alignment: .top, spacing: 8) {
                        Text("\(idx + 1)")
                            .font(.system(size: textSize.codePointSize - 1).monospacedDigit())
                            .foregroundStyle(palette.secondaryText.opacity(0.65))
                            .frame(width: gutterWidth, alignment: .trailing)
                        Text(
                            SemanticSyntaxRenderer.highlightLine(
                                line,
                                spans: spans,
                                palette: syntaxPalette
                            )
                        )
                        .font(RedstartTypography.codeFont(size: textSize))
                        .textSelection(.enabled)
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 1.5)
                }
            }
            .padding(.vertical, 8)
        }
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(palette.hairline, lineWidth: 1))
    }
}
