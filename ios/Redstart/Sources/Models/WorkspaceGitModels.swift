import Foundation
import RedstartCore
import SwiftUI

enum WorkspaceInspectorTab: String, CaseIterable, Identifiable, Sendable {
    case changes
    case files
    case history
    case diagnostics

    var id: String { rawValue }

    var label: String {
        switch self {
        case .changes: "Changes"
        case .files: "Files"
        case .history: "History"
        case .diagnostics: "LSP"
        }
    }

    var systemImage: String {
        switch self {
        case .changes: "arrow.triangle.branch"
        case .files: "folder"
        case .history: "clock.arrow.circlepath"
        case .diagnostics: "stethoscope"
        }
    }
}

enum GitChangeSectionKind: String, Sendable {
    case staged
    case unstaged
    case untracked
    case generated
}

struct GitChangeRowItem: Identifiable, Equatable, Sendable {
    let section: GitChangeSectionKind
    let file: CoreGitFileChange
    let badgeCode: String

    var id: String { "\(section.rawValue):\(file.path)" }

    private var isStagedOnly: Bool {
        let idx = (file.indexStatus ?? "").trimmingCharacters(in: .whitespaces)
        let wt = (file.worktreeStatus ?? "").trimmingCharacters(in: .whitespaces)
        let raw = file.status.trimmingCharacters(in: .whitespaces)
        return (!idx.isEmpty || file.staged) && wt.isEmpty && raw != "??" && raw != "?"
    }

    var isUntrackedFile: Bool {
        let raw = file.status.trimmingCharacters(in: .whitespaces)
        return section == .untracked || raw == "??" || raw == "?"
    }

    var canStage: Bool { section == .generated ? !isStagedOnly : section != .staged }
    var canUnstage: Bool { section == .generated ? isStagedOnly : section == .staged }
    var canDiscard: Bool { section == .generated ? !isStagedOnly : section != .staged }
}

/// Partitions `CoreGitStatus.files` into Staged, Unstaged, Untracked, and linguist-generated
/// buckets matching Redstart Web UI and Android.
struct GitChangeBuckets: Equatable, Sendable {
    let staged: [GitChangeRowItem]
    let unstaged: [GitChangeRowItem]
    let untracked: [GitChangeRowItem]
    let generated: [GitChangeRowItem]

    var totalUniqueFiles: Int {
        Set((staged + unstaged + untracked + generated).map(\.file.path)).count
    }

    var isEmpty: Bool {
        staged.isEmpty && unstaged.isEmpty && untracked.isEmpty && generated.isEmpty
    }

    var allGeneratedStaged: Bool {
        !generated.isEmpty && generated.allSatisfy(\.canUnstage)
    }

    var generatedSectionTitle: String {
        let hasGen = generated.contains { $0.file.generated }
        let hasVendor = generated.contains { $0.file.vendored }
        if hasGen && hasVendor { return "Generated & Vendored" }
        return hasVendor ? "Vendored" : "Generated"
    }

    static func partition(_ files: [CoreGitFileChange]) -> GitChangeBuckets {
        var staged: [GitChangeRowItem] = []
        var unstaged: [GitChangeRowItem] = []
        var untracked: [GitChangeRowItem] = []
        var generated: [GitChangeRowItem] = []

        for file in files {
            let idx = (file.indexStatus ?? "").trimmingCharacters(in: .whitespaces)
            let wt = (file.worktreeStatus ?? "").trimmingCharacters(in: .whitespaces)
            let raw = file.status.trimmingCharacters(in: .whitespaces)
            let isUntracked = raw == "??" || raw == "?" || (wt == "?" && idx.isEmpty && !file.staged)

            if file.generated || file.vendored {
                let code = isUntracked ? "?" : (!wt.isEmpty ? wt : (!idx.isEmpty ? idx : (raw.isEmpty ? "M" : raw)))
                generated.append(GitChangeRowItem(section: .generated, file: file, badgeCode: code))
                continue
            }

            if isUntracked {
                untracked.append(GitChangeRowItem(section: .untracked, file: file, badgeCode: "?"))
                continue
            }

            let hasIndex = !idx.isEmpty || file.staged
            let hasWorktree = !wt.isEmpty || !hasIndex

            if hasIndex {
                let code = idx.isEmpty ? (raw.isEmpty ? "M" : raw) : idx
                staged.append(GitChangeRowItem(section: .staged, file: file, badgeCode: code))
            }
            if hasWorktree {
                let code = wt.isEmpty ? (raw.isEmpty ? "M" : raw) : wt
                unstaged.append(GitChangeRowItem(section: .unstaged, file: file, badgeCode: code))
            }
        }

        return GitChangeBuckets(
            staged: staged,
            unstaged: unstaged,
            untracked: untracked,
            generated: generated
        )
    }
}

enum GitStatusBadgeRole: Equatable, Sendable {
    case added
    case modified
    case deleted
    case renamed
    case untracked
    case conflict
}

enum WorkspaceFormatters {
    static func badgeRole(for code: String) -> GitStatusBadgeRole {
        switch code.trimmingCharacters(in: .whitespaces).uppercased() {
        case "A": .added
        case "D": .deleted
        case "R", "C": .renamed
        case "?", "??": .untracked
        case "U", "UU", "AA", "DD": .conflict
        default: .modified
        }
    }

    static func badgeColor(for code: String, palette: RedstartPalette) -> Color {
        switch badgeRole(for: code) {
        case .added: palette.okText
        case .modified: palette.warnText
        case .deleted: palette.errText
        case .renamed: palette.infoText
        case .untracked: palette.purpleText
        case .conflict: palette.cautionText
        }
    }

    static func effectiveCwd(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? "." : trimmed
    }

    static func splitPath(_ path: String) -> (directory: String, fileName: String) {
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let slash = trimmed.lastIndex(of: "/") else {
            return ("", trimmed)
        }
        let dir = String(trimmed[..<slash])
        let name = String(trimmed[trimmed.index(after: slash)...])
        return (dir, name.isEmpty ? trimmed : name)
    }

    static func fileIconName(for path: String) -> String {
        let lower = path.lowercased()
        let ext = (lower as NSString).pathExtension
        switch ext {
        case "swift", "rs", "kt", "kts", "ts", "tsx", "js", "jsx", "py", "go", "c", "h", "cpp", "java", "cs", "trn":
            return "chevron.left.forwardslash.chevron.right"
        case "md", "mdx", "txt", "rst":
            return "doc.text"
        case "json", "toml", "yaml", "yml", "xml", "plist", "ini":
            return "curlybraces"
        case "png", "jpg", "jpeg", "gif", "webp", "svg", "heic", "ico":
            return "photo"
        case "sh", "bash", "zsh", "fish":
            return "terminal"
        case "lock":
            return "lock.doc"
        default:
            return "doc"
        }
    }

    static func formatByteCount(_ bytes: Int64) -> String {
        guard bytes >= 0 else { return "0 B" }
        if bytes < 1024 { return "\(bytes) B" }
        let kib = Double(bytes) / 1024.0
        if kib < 1024.0 { return String(format: "%.1f KB", kib) }
        let mib = kib / 1024.0
        if mib < 1024.0 { return String(format: "%.1f MB", mib) }
        return String(format: "%.1f GB", mib / 1024.0)
    }

    static func formatAheadBehind(ahead: Int32, behind: Int32) -> String? {
        var parts: [String] = []
        if ahead > 0 { parts.append("↑\(ahead)") }
        if behind > 0 { parts.append("↓\(behind)") }
        return parts.isEmpty ? nil : parts.joined(separator: " ")
    }

    static func formatCommitAge(timestampSeconds: Int64, now: Date = Date()) -> String {
        guard timestampSeconds > 0 else { return "" }
        let delta = max(0, Int(now.timeIntervalSince1970) - Int(timestampSeconds))
        if delta < 60 { return "just now" }
        if delta < 3600 { return "\(delta / 60)m ago" }
        if delta < 86_400 { return "\(delta / 3600)h ago" }
        let days = delta / 86_400
        if days < 30 { return "\(days)d ago" }
        let months = days / 30
        if months < 12 { return "\(months)mo ago" }
        return "\(days / 365)y ago"
    }

    static func colorFromHexString(_ hex: String, fallback: Color) -> Color {
        let cleaned = hex.trimmingCharacters(in: .whitespacesAndNewlines)
            .trimmingCharacters(in: CharacterSet(charactersIn: "#"))
        guard cleaned.count == 6, let value = UInt32(cleaned, radix: 16) else {
            return fallback
        }
        return Color(hex: value)
    }
}

/// User-facing status banner returned by `/workspace/git/*` mutations, filtering remote URLs
/// through `coreIsSafeRemoteActionUrl` so untrusted git hook output cannot open arbitrary schemes.
struct GitActionBanner: Equatable, Sendable {
    let ok: Bool
    let summary: String
    let output: String
    let safeRemoteUrls: [CoreRemoteActionUrl]

    static func from(result: CoreGitActionResult) -> GitActionBanner {
        let filtered = result.remoteUrls.filter { coreIsSafeRemoteActionUrl(rawUrl: $0.url) }
        let summary = result.summary.trimmingCharacters(in: .whitespacesAndNewlines)
        return GitActionBanner(
            ok: result.ok,
            summary: summary.isEmpty ? "Git action completed." : summary,
            output: result.output.trimmingCharacters(in: .whitespacesAndNewlines),
            safeRemoteUrls: filtered
        )
    }

    static func failure(_ message: String) -> GitActionBanner {
        GitActionBanner(ok: false, summary: message, output: "", safeRemoteUrls: [])
    }
}

/// Preview target presented as a sheet from Files, Changes, or History tabs.
enum WorkspacePreviewTarget: Identifiable, Equatable, Sendable {
    case file(path: String)
    case workingDiff(path: String)
    case commitDiff(hash: String, shortHash: String, subject: String)

    var id: String {
        switch self {
        case .file(let path): "file:\(path)"
        case .workingDiff(let path): "diff:\(path)"
        case .commitDiff(let hash, _, _): "commit:\(hash)"
        }
    }
}

/// Syntax highlight palette matching Android `SyntaxPalette` and Redstart Web UI tokens.
struct WorkspaceSyntaxPalette: Sendable {
    let defaultText: Color
    let keyword: Color
    let typeName: Color
    let string: Color
    let comment: Color
    let number: Color
    let annotation: Color
    let property: Color
    let function: Color
    let op: Color
    let diffAdd: Color
    let diffDel: Color
    let diffHunk: Color
    let diffMeta: Color
    let addLineBg: Color
    let delLineBg: Color
    let hunkLineBg: Color
    let addIntralineBg: Color
    let delIntralineBg: Color

    static let dark = WorkspaceSyntaxPalette(
        defaultText: Color(hex: 0xE2E8F0),
        keyword: Color(hex: 0xFF7B72),
        typeName: Color(hex: 0xFFA657),
        string: Color(hex: 0xA5D6FF),
        comment: Color(hex: 0x7D8590),
        number: Color(hex: 0x79C0FF),
        annotation: Color(hex: 0xD2A8FF),
        property: Color(hex: 0x7EE787),
        function: Color(hex: 0xD2A8FF),
        op: Color(hex: 0xFF7B72),
        diffAdd: Color(hex: 0x86EFAC),
        diffDel: Color(hex: 0xFCA5A5),
        diffHunk: Color(hex: 0x93C5FD),
        diffMeta: Color(hex: 0x94A3B8),
        addLineBg: Color(hex: 0x2EA043, opacity: 0.16),
        delLineBg: Color(hex: 0xF85149, opacity: 0.16),
        hunkLineBg: Color(hex: 0x388BFD, opacity: 0.14),
        addIntralineBg: Color(hex: 0x2EA043, opacity: 0.42),
        delIntralineBg: Color(hex: 0xF85149, opacity: 0.42)
    )

    static let light = WorkspaceSyntaxPalette(
        defaultText: Color(hex: 0x24292F),
        keyword: Color(hex: 0xCF222E),
        typeName: Color(hex: 0x953800),
        string: Color(hex: 0x0A3069),
        comment: Color(hex: 0x6E7781),
        number: Color(hex: 0x0550AE),
        annotation: Color(hex: 0x8250DF),
        property: Color(hex: 0x116329),
        function: Color(hex: 0x8250DF),
        op: Color(hex: 0xCF222E),
        diffAdd: Color(hex: 0x1A7F37),
        diffDel: Color(hex: 0xCF222E),
        diffHunk: Color(hex: 0x0969DA),
        diffMeta: Color(hex: 0x57606A),
        addLineBg: Color(hex: 0x2DA44E, opacity: 0.13),
        delLineBg: Color(hex: 0xCF222E, opacity: 0.12),
        hunkLineBg: Color(hex: 0x0969DA, opacity: 0.10),
        addIntralineBg: Color(hex: 0x3FB950, opacity: 0.36),
        delIntralineBg: Color(hex: 0xFF8182, opacity: 0.38)
    )

    static func forScheme(_ scheme: ColorScheme) -> WorkspaceSyntaxPalette {
        scheme == .dark ? .dark : .light
    }

    func tokenColor(for kind: Int32) -> Color? {
        switch kind {
        case 1: keyword
        case 2: typeName
        case 3: string
        case 4: comment
        case 5: number
        case 6: annotation
        case 7: property
        case 8: function
        case 9: op
        case 10: diffAdd
        case 11: diffDel
        case 12: diffHunk
        case 13: diffMeta
        default: nil
        }
    }
}

/// Pure UTF-16-safe `AttributedString` renderer applying `CoreSemanticHighlight` spans and
/// optional intraline diff highlights without ever throwing on out-of-bounds server offsets.
enum SemanticSyntaxRenderer {
    static func highlightLine(
        _ line: String,
        spans: [CoreSemanticSpan]?,
        intraline: [CoreIntralineRange]? = nil,
        intralineBg: Color? = nil,
        shiftUtf16: Int = 0,
        palette: WorkspaceSyntaxPalette,
        defaultColor: Color? = nil
    ) -> AttributedString {
        let baseColor = defaultColor ?? palette.defaultText
        var attributed = AttributedString(line)
        attributed.foregroundColor = baseColor
        guard !line.isEmpty else { return attributed }

        let utf16 = line.utf16
        let count = utf16.count

        if let spans, !spans.isEmpty {
            for span in spans {
                guard let color = palette.tokenColor(for: span.kind) else { continue }
                guard let attrRange = clampedRange(
                    in: attributed,
                    source: line,
                    utf16Count: count,
                    start: Int(span.start) - shiftUtf16,
                    length: Int(span.length)
                ) else { continue }
                attributed[attrRange].foregroundColor = color
            }
        }

        if let intraline, let intralineBg, !intraline.isEmpty {
            for range in intraline {
                guard let attrRange = clampedRange(
                    in: attributed,
                    source: line,
                    utf16Count: count,
                    start: Int(range.start) - shiftUtf16,
                    length: Int(range.length)
                ) else { continue }
                attributed[attrRange].backgroundColor = intralineBg
            }
        }

        return attributed
    }

    private static func clampedRange(
        in attributed: AttributedString,
        source: String,
        utf16Count: Int,
        start: Int,
        length: Int
    ) -> Range<AttributedString.Index>? {
        guard length > 0 else { return nil }
        let rawEnd = start + length
        guard rawEnd > 0, start < utf16Count else { return nil }
        let clampedStart = max(0, start)
        let clampedEnd = min(utf16Count, rawEnd)
        guard clampedEnd > clampedStart else { return nil }

        let utf16 = source.utf16
        let uStart = utf16.index(utf16.startIndex, offsetBy: clampedStart)
        let uEnd = utf16.index(utf16.startIndex, offsetBy: clampedEnd)
        guard let sStart = String.Index(uStart, within: source),
              let sEnd = String.Index(uEnd, within: source),
              sEnd > sStart,
              let aStart = AttributedString.Index(sStart, within: attributed),
              let aEnd = AttributedString.Index(sEnd, within: attributed),
              aEnd > aStart
        else {
            return nil
        }
        return aStart..<aEnd
    }
}

/// Pre-parsed structured diff section ready for fast SwiftUI rendering.
struct ParsedDiffSection: Identifiable, Sendable {
    let id: String
    let path: String
    let oldPath: String?
    let status: String?
    let patch: String
    let summary: CoreDiffSummary
    let rows: [CoreStructuredDiffRow]
    let origLineIndices: [Int32]

    static func parseSections(from rawDiff: String, fallbackPath: String) -> [ParsedDiffSection] {
        let rawSections = coreSplitUnifiedDiffByFile(rawDiff: rawDiff)
        if rawSections.isEmpty {
            let trimmed = rawDiff.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { return [] }
            let rows = coreParseStructuredDiffRows(patch: rawDiff)
            return [
                ParsedDiffSection(
                    id: "0:\(fallbackPath)",
                    path: fallbackPath,
                    oldPath: nil,
                    status: nil,
                    patch: rawDiff,
                    summary: summarizeDiff(code: rawDiff),
                    rows: rows,
                    origLineIndices: Array(0..<Int32(rows.count))
                ),
            ]
        }

        return rawSections.enumerated().map { idx, sec in
            let rows = coreParseStructuredDiffRows(patch: sec.patch)
            let displayPath = sec.path.isEmpty ? fallbackPath : sec.path
            return ParsedDiffSection(
                id: "\(idx):\(displayPath)",
                path: displayPath,
                oldPath: sec.oldPath,
                status: sec.inferredStatus,
                patch: sec.patch,
                summary: summarizeDiff(code: sec.patch),
                rows: rows,
                origLineIndices: sec.origLineIndices
            )
        }
    }
}
