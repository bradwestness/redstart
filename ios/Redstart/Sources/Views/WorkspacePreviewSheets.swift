import RedstartCore
import SwiftUI
import UIKit

/// Modal preview sheet for workspace files, working-tree diffs, and commit diffs.
struct WorkspacePreviewSheet: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dismiss) private var dismiss

    @Bindable var store: RedstartAppStore
    let target: WorkspacePreviewTarget
    let cwd: String

    @State private var preview: CoreFilePreview?
    @State private var parsedSections: [ParsedDiffSection] = []
    @State private var collapsedSectionIds: Set<String> = []
    @State private var loadFence = SheetLoadFence()
    @State private var loadFailed = false
    @State private var copied = false
    @State private var stagedComments: [InlineDiffComment] = []
    @State private var pendingCommentTarget: DiffCommentTarget?

    private var palette: RedstartPalette { .forScheme(colorScheme) }
    private var syntaxPalette: WorkspaceSyntaxPalette { .forScheme(colorScheme) }

    var body: some View {
        NavigationStack {
            Group {
                if loadFence.isLoading && preview == nil {
                    VStack(spacing: 12) {
                        ProgressView()
                        Text(loadingLabel)
                            .font(.subheadline)
                            .foregroundStyle(palette.secondaryText)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if loadFailed && preview == nil {
                    ContentUnavailableView {
                        Label("Unable to Load Preview", systemImage: "exclamationmark.triangle")
                    } description: {
                        Text("Check that the host is connected and the file or commit still exists.")
                    } actions: {
                        Button("Retry") {
                            Task { await loadPreview() }
                        }
                        .buttonStyle(.borderedProminent)
                    }
                } else if let preview {
                    previewBody(preview)
                }
            }
            .background(palette.canvas)
            .navigationTitle(navigationTitle)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    if let preview, !preview.isBinary, !preview.content.isEmpty {
                        Button {
                            UIPasteboard.general.string = preview.content
                            copied = true
                            Task {
                                try? await Task.sleep(for: .seconds(1.5))
                                copied = false
                            }
                        } label: {
                            Label(copied ? "Copied" : "Copy", systemImage: copied ? "checkmark" : "doc.on.doc")
                        }
                    }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .task(id: "\(store.connectionEpoch):\(target.id):\(cwd)") {
            await loadPreview()
        }
        .safeAreaInset(edge: .bottom) {
            if !stagedComments.isEmpty {
                StagedReviewCommentsBar(
                    count: stagedComments.count,
                    palette: palette,
                    onClear: { stagedComments = [] },
                    onStageToComposer: {
                        store.composerText = InlineDiffReviewFormatter.formatCommentsForComposer(
                            stagedComments,
                            existingDraft: store.composerText
                        )
                        stagedComments = []
                        dismiss()
                    }
                )
                .padding(.horizontal, 14)
                .padding(.bottom, 10)
            }
        }
        .sheet(item: $pendingCommentTarget) { commentTarget in
            DiffReviewCommentComposerSheet(target: commentTarget) { text in
                stagedComments.append(
                    InlineDiffComment(
                        filePath: commentTarget.filePath,
                        lineNumber: commentTarget.lineNumber,
                        side: commentTarget.side,
                        linePreview: commentTarget.linePreview,
                        comment: text
                    )
                )
            }
        }
    }

    private var navigationTitle: String {
        switch target {
        case .file(let path), .workingDiff(let path):
            return WorkspaceFormatters.splitPath(path).fileName
        case .commitDiff(_, let shortHash, _):
            return shortHash
        }
    }

    private var loadingLabel: String {
        switch target {
        case .file: "Loading file…"
        case .workingDiff: "Loading diff…"
        case .commitDiff: "Loading commit diff…"
        }
    }

    @ViewBuilder
    private func previewBody(_ preview: CoreFilePreview) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                headerMetadata(preview)
                if case .file(let path) = target {
                    FileLspDiagnosticsBanner(store: store, cwd: cwd, filePath: path, palette: palette)
                }

                if let commit = preview.commitDetail {
                    commitDetailCard(commit)
                }

                if preview.isBinary {
                    binaryPreviewCard(preview)
                } else if preview.isDiff && !parsedSections.isEmpty {
                    Text("Tap any diff line to add an inline review comment.")
                        .font(.caption2)
                        .foregroundStyle(palette.secondaryText)
                    ForEach(parsedSections) { section in
                        DiffSectionCard(
                            section: section,
                            highlight: preview.highlight,
                            isCollapsed: collapsedSectionIds.contains(section.id),
                            textSize: store.chatTextSize,
                            palette: palette,
                            syntaxPalette: syntaxPalette,
                            commentedLines: Set(
                                stagedComments
                                    .filter { $0.filePath == section.path }
                                    .compactMap(\.lineNumber)
                            ),
                            onToggle: {
                                if collapsedSectionIds.contains(section.id) {
                                    collapsedSectionIds.remove(section.id)
                                } else {
                                    collapsedSectionIds.insert(section.id)
                                }
                            },
                            onSelectLine: { row in
                                let lineNum = row.newLine.map(Int.init) ?? row.oldLine.map(Int.init)
                                let side = row.kind == .del ? "old" : "new"
                                pendingCommentTarget = DiffCommentTarget(
                                    filePath: section.path,
                                    lineNumber: lineNum,
                                    side: side,
                                    linePreview: row.code
                                )
                            }
                        )
                    }
                } else if preview.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Text(preview.isDiff ? "No diff hunks to display." : "File is empty.")
                        .font(.subheadline)
                        .foregroundStyle(palette.secondaryText)
                        .frame(maxWidth: .infinity, alignment: .center)
                        .padding(.vertical, 36)
                } else {
                    NumberedCodeCard(
                        content: preview.content,
                        highlight: preview.highlight,
                        textSize: store.chatTextSize,
                        palette: palette,
                        syntaxPalette: syntaxPalette
                    )
                }
            }
            .padding(14)
        }
    }

    private func headerMetadata(_ preview: CoreFilePreview) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if !preview.path.isEmpty {
                Text(preview.path)
                    .font(.caption.monospaced())
                    .foregroundStyle(palette.secondaryText)
                    .textSelection(.enabled)
            }
            HStack(spacing: 8) {
                if let lang = preview.highlight?.language, !lang.isEmpty {
                    metaPill(lang, color: palette.infoText)
                }
                if preview.sizeBytes > 0 {
                    metaPill(WorkspaceFormatters.formatByteCount(preview.sizeBytes), color: palette.secondaryText)
                }
                if preview.truncated {
                    metaPill("Truncated", color: palette.warnText)
                }
                Spacer()
            }
        }
    }

    private func metaPill(_ text: String, color: Color) -> some View {
        Text(text)
            .font(.caption2.weight(.semibold))
            .foregroundStyle(color)
            .padding(.horizontal, 8)
            .padding(.vertical, 3)
            .background(palette.tonalFill, in: Capsule())
    }

    private func commitDetailCard(_ commit: CoreCommitDetail) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(commit.subject)
                .font(.headline)
                .foregroundStyle(palette.primaryText)

            HStack(spacing: 8) {
                Text(commit.shortHash)
                    .font(.caption.monospaced().weight(.semibold))
                    .foregroundStyle(palette.infoText)
                Text(commit.author)
                    .font(.caption)
                    .foregroundStyle(palette.secondaryText)
                    .lineLimit(1)
                let age = WorkspaceFormatters.formatCommitAge(timestampSeconds: commit.timestamp)
                if !age.isEmpty {
                    Text("· \(age)")
                        .font(.caption)
                        .foregroundStyle(palette.secondaryText)
                }
            }

            let trimmedBody = commit.body.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmedBody.isEmpty {
                Text(trimmedBody)
                    .font(.caption)
                    .foregroundStyle(palette.secondaryText)
                    .textSelection(.enabled)
            }

            if !commit.files.isEmpty {
                let totalAdded = commit.files.reduce(Int32(0)) { $0 + $1.added }
                let totalRemoved = commit.files.reduce(Int32(0)) { $0 + $1.removed }
                HStack(spacing: 8) {
                    Text("\(commit.files.count) file\(commit.files.count == 1 ? "" : "s")")
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(palette.secondaryText)
                    if totalAdded > 0 {
                        Text("+\(totalAdded)")
                            .font(.caption2.monospacedDigit().weight(.semibold))
                            .foregroundStyle(palette.okText)
                    }
                    if totalRemoved > 0 {
                        Text("-\(totalRemoved)")
                            .font(.caption2.monospacedDigit().weight(.semibold))
                            .foregroundStyle(palette.errText)
                    }
                }
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(palette.hairline, lineWidth: 1))
    }

    @ViewBuilder
    private func binaryPreviewCard(_ preview: CoreFilePreview) -> some View {
        VStack(spacing: 12) {
            if preview.mimeType.hasPrefix("image/"),
               let data = preview.rawBytes,
               let uiImage = UIImage(data: data) {
                Image(uiImage: uiImage)
                    .resizable()
                    .scaledToFit()
                    .frame(maxHeight: 380)
                    .clipShape(RoundedRectangle(cornerRadius: 10))
            } else {
                Image(systemName: "doc.fill")
                    .font(.largeTitle)
                    .foregroundStyle(palette.secondaryText)
                Text("Binary File")
                    .font(.headline)
                    .foregroundStyle(palette.primaryText)
            }
            Text("\(preview.mimeType) · \(WorkspaceFormatters.formatByteCount(preview.sizeBytes))")
                .font(.caption)
                .foregroundStyle(palette.secondaryText)
        }
        .frame(maxWidth: .infinity)
        .padding(20)
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(palette.hairline, lineWidth: 1))
    }

    private func loadPreview() async {
        guard let host = store.activeHost else {
            loadFailed = true
            loadFence.isLoading = false
            return
        }
        let seq = loadFence.beginLoad()
        let epoch = store.connectionEpoch
        let wsUrl = host.baseUrl
        let token = store.activeToken
        let target = target
        let cwd = cwd

        let fetched: CoreFilePreview? = await Task.detached {
            switch target {
            case .file(let path):
                return coreFetchFileContent(wsUrl: wsUrl, token: token, cwd: cwd, path: path)
            case .workingDiff(let path):
                return coreFetchGitDiff(wsUrl: wsUrl, token: token, cwd: cwd, path: path)
            case .commitDiff(let hash, _, _):
                return coreFetchCommitDiff(wsUrl: wsUrl, token: token, cwd: cwd, hash: hash, path: nil)
            }
        }.value

        guard !Task.isCancelled, store.connectionEpoch == epoch else {
            loadFence.abortIfCurrent(seq: seq)
            return
        }
        guard loadFence.finishIfCurrent(seq: seq) else { return }

        if let fetched {
            preview = fetched
            loadFailed = false
            if fetched.isDiff {
                parsedSections = ParsedDiffSection.parseSections(
                    from: fetched.content,
                    fallbackPath: fetched.path
                )
            } else {
                parsedSections = []
            }
        } else {
            loadFailed = true
        }
    }
}

private struct DiffSectionCard: View {
    let section: ParsedDiffSection
    let highlight: CoreSemanticHighlight?
    let isCollapsed: Bool
    let textSize: ChatTextSize
    let palette: RedstartPalette
    let syntaxPalette: WorkspaceSyntaxPalette
    let commentedLines: Set<Int>
    let onToggle: () -> Void
    let onSelectLine: (CoreStructuredDiffRow) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button(action: onToggle) {
                HStack(spacing: 8) {
                    Image(systemName: isCollapsed ? "chevron.right" : "chevron.down")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(palette.secondaryText)
                    Text(section.path)
                        .font(.caption.monospaced().weight(.semibold))
                        .foregroundStyle(palette.primaryText)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer()
                    if section.summary.added > 0 {
                        Text("+\(section.summary.added)")
                            .font(.caption2.monospacedDigit().weight(.semibold))
                            .foregroundStyle(palette.okText)
                    }
                    if section.summary.removed > 0 {
                        Text("-\(section.summary.removed)")
                            .font(.caption2.monospacedDigit().weight(.semibold))
                            .foregroundStyle(palette.errText)
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 9)
                .background(palette.chromeSurface)
            }
            .buttonStyle(.plain)

            if !isCollapsed {
                Divider().overlay(palette.hairline)
                ScrollView(.horizontal, showsIndicators: true) {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(section.rows.enumerated()), id: \.offset) { idx, row in
                            diffRowView(row, rowIndex: idx)
                        }
                    }
                    .padding(.vertical, 6)
                }
            }
        }
        .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 12))
        .clipShape(RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(palette.hairline, lineWidth: 1))
    }

    private func diffRowView(_ row: CoreStructuredDiffRow, rowIndex: Int) -> some View {
        let origIdx: Int? = rowIndex < section.origLineIndices.count
            ? Int(section.origLineIndices[rowIndex])
            : nil
        let spans: [CoreSemanticSpan]? = origIdx.flatMap { i in
            guard let lines = highlight?.lines, i >= 0, i < lines.count else { return nil }
            return lines[i]
        }
        let intraline: [CoreIntralineRange]? = origIdx.flatMap { i in
            guard let intra = highlight?.intraline, i >= 0, i < intra.count else { return nil }
            return intra[i]
        }
        let rowBg: Color = switch row.kind {
        case .add: syntaxPalette.addLineBg
        case .del: syntaxPalette.delLineBg
        case .hunk: syntaxPalette.hunkLineBg
        case .context, .meta: .clear
        }
        let intraBg: Color? = row.kind == .add
            ? syntaxPalette.addIntralineBg
            : (row.kind == .del ? syntaxPalette.delIntralineBg : nil)
        let signColor: Color = switch row.kind {
        case .add: syntaxPalette.diffAdd
        case .del: syntaxPalette.diffDel
        case .hunk: syntaxPalette.diffHunk
        case .meta: syntaxPalette.diffMeta
        case .context: palette.secondaryText.opacity(0.6)
        }
        let defaultCodeColor: Color = row.kind == .hunk
            ? syntaxPalette.diffHunk
            : (row.kind == .meta ? syntaxPalette.diffMeta : syntaxPalette.defaultText)
        let commentable = row.kind != .hunk && row.kind != .meta
        let lineNum = row.newLine.map(Int.init) ?? row.oldLine.map(Int.init)
        let hasComment = lineNum.map { commentedLines.contains($0) } ?? false

        return HStack(alignment: .top, spacing: 6) {
            if hasComment {
                Image(systemName: "text.bubble.fill")
                    .font(.system(size: 9))
                    .foregroundStyle(palette.primary)
                    .padding(.top, 3)
            }
            Text(row.oldLine.map(String.init) ?? "")
                .font(.system(size: textSize.codePointSize - 2).monospacedDigit())
                .foregroundStyle(palette.secondaryText.opacity(0.55))
                .frame(width: 30, alignment: .trailing)
            Text(row.newLine.map(String.init) ?? "")
                .font(.system(size: textSize.codePointSize - 2).monospacedDigit())
                .foregroundStyle(palette.secondaryText.opacity(0.55))
                .frame(width: 30, alignment: .trailing)
            Text(row.sign.isEmpty ? " " : row.sign)
                .font(RedstartTypography.codeFont(size: textSize).weight(.semibold))
                .foregroundStyle(signColor)
                .frame(width: 12, alignment: .center)
            Text(SemanticSyntaxRenderer.highlightLine(
                row.code,
                spans: commentable ? spans : nil,
                intraline: intraline,
                intralineBg: intraBg,
                shiftUtf16: Int(row.spanShift),
                palette: syntaxPalette,
                defaultColor: defaultCodeColor
            ))
            .font(RedstartTypography.codeFont(size: textSize))
            .textSelection(.enabled)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 1.5)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(rowBg)
        .contentShape(Rectangle())
        .onTapGesture { if commentable { onSelectLine(row) } }
    }
}
