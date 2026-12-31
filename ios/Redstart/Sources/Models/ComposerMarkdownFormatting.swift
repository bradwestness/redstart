import Foundation
import SwiftUI

enum ComposerMarkdownAction: String, CaseIterable, Identifiable, Sendable {
    case bold
    case italic
    case inlineCode
    case codeBlock
    case strikethrough
    case quote

    var id: String { rawValue }

    var label: String {
        switch self {
        case .bold: "Bold"
        case .italic: "Italic"
        case .inlineCode: "Inline Code"
        case .codeBlock: "Code Block"
        case .strikethrough: "Strikethrough"
        case .quote: "Quote"
        }
    }

    var systemImage: String {
        switch self {
        case .bold: "bold"
        case .italic: "italic"
        case .inlineCode: "chevron.left.forwardslash.chevron.right"
        case .codeBlock: "curlybraces"
        case .strikethrough: "strikethrough"
        case .quote: "text.quote"
        }
    }
}

struct ComposerMarkdownEditResult: Equatable, Sendable {
    let text: String
    let selection: Range<String.Index>
}

enum ComposerMarkdownFormatter {
    private static let inlineOrBlockPattern =
        #"(`[^`\n]+`|```|\*\*[^*\n]+\*\*|__[^_\n]+__|~~[^~\n]+~~|(?<![\w*])\*[^*\n]+\*(?![\w*])|(?<![\w_])_[^_\n]+_(?![\w_])|^\s{0,3}(?:>\s?|#{1,6}\s|[-*+]\s|\d+\.\s)|\[[^\]\n]+\]\([^)\n]+\))"#

    private static let blockPattern =
        #"(```|^\s{0,3}(?:>\s?|#{1,6}\s|[-*+]\s|\d+\.\s))"#

    static func hasMarkdownSyntax(_ text: String) -> Bool {
        guard !text.isEmpty else { return false }
        return matchesRegex(inlineOrBlockPattern, in: text)
    }

    static func hasBlockMarkdownSyntax(_ text: String) -> Bool {
        guard !text.isEmpty else { return false }
        return matchesRegex(blockPattern, in: text)
    }

    static func apply(
        _ action: ComposerMarkdownAction,
        to text: String,
        range: Range<String.Index>? = nil
    ) -> ComposerMarkdownEditResult {
        let effectiveRange = range ?? defaultTargetRange(for: action, in: text)
        switch action {
        case .bold:
            return toggleWrap(text: text, range: effectiveRange, delimiter: "**", placeholder: "bold")
        case .italic:
            return toggleWrap(text: text, range: effectiveRange, delimiter: "*", placeholder: "italic")
        case .inlineCode:
            return toggleWrap(text: text, range: effectiveRange, delimiter: "`", placeholder: "code")
        case .strikethrough:
            return toggleWrap(text: text, range: effectiveRange, delimiter: "~~", placeholder: "text")
        case .codeBlock:
            return applyCodeBlock(text: text, range: effectiveRange)
        case .quote:
            return toggleQuote(text: text, range: effectiveRange)
        }
    }

    static func renderInlineUserMarkdown(
        _ text: String,
        palette: RedstartPalette,
        textSize: ChatTextSize
    ) -> AttributedString? {
        guard var attributed = MarkdownLinkSanitizer.sanitizedAttributedMarkdown(text) else {
            return nil
        }
        let codeFont = Font.system(size: textSize.codePointSize, design: .monospaced)
        let codeRanges: [Range<AttributedString.Index>] = attributed.runs[\.inlinePresentationIntent]
            .compactMap { intent, range in
                guard let intent, intent.contains(.code) else { return nil }
                return range
            }
        for range in codeRanges {
            attributed[range].font = codeFont
            attributed[range].foregroundColor = palette.primary
            attributed[range].backgroundColor = palette.elevatedSurface
        }
        return attributed
    }

    private static func defaultTargetRange(
        for action: ComposerMarkdownAction,
        in text: String
    ) -> Range<String.Index> {
        guard !text.isEmpty else { return text.endIndex..<text.endIndex }
        if action == .quote || action == .codeBlock {
            let lineStart = text[..<text.endIndex].lastIndex(of: "\n")
                .map { text.index(after: $0) } ?? text.startIndex
            return lineStart..<text.endIndex
        }
        // When tapping an inline format button on iOS without an explicit text selection,
        // wrap/toggle the trailing non-whitespace token if the draft doesn't end with whitespace.
        if let lastChar = text.last, !lastChar.isWhitespace {
            let tokenStart = text[..<text.endIndex].lastIndex(where: { $0.isWhitespace })
                .map { text.index(after: $0) } ?? text.startIndex
            return tokenStart..<text.endIndex
        }
        return text.endIndex..<text.endIndex
    }

    private static func toggleWrap(
        text: String,
        range: Range<String.Index>,
        delimiter: String,
        placeholder: String
    ) -> ComposerMarkdownEditResult {
        let selected = String(text[range])
        let dLen = delimiter.count

        // Unwrap delimiters immediately outside the range.
        if let outerStart = text.index(range.lowerBound, offsetBy: -dLen, limitedBy: text.startIndex),
           let outerEnd = text.index(range.upperBound, offsetBy: dLen, limitedBy: text.endIndex),
           text[outerStart..<range.lowerBound] == delimiter,
           text[range.upperBound..<outerEnd] == delimiter
        {
            var next = text
            let startOffset = text.distance(from: text.startIndex, to: outerStart)
            next.replaceSubrange(outerStart..<outerEnd, with: selected)
            let newStart = next.index(next.startIndex, offsetBy: startOffset)
            let newEnd = next.index(newStart, offsetBy: selected.count)
            return ComposerMarkdownEditResult(text: next, selection: newStart..<newEnd)
        }

        // Unwrap delimiters inside the selected token itself.
        if selected.count >= dLen * 2,
           selected.hasPrefix(delimiter),
           selected.hasSuffix(delimiter)
        {
            let inner = String(selected.dropFirst(dLen).dropLast(dLen))
            var next = text
            let startOffset = text.distance(from: text.startIndex, to: range.lowerBound)
            next.replaceSubrange(range, with: inner)
            let newStart = next.index(next.startIndex, offsetBy: startOffset)
            let newEnd = next.index(newStart, offsetBy: inner.count)
            return ComposerMarkdownEditResult(text: next, selection: newStart..<newEnd)
        }

        let body = selected.isEmpty ? placeholder : selected
        let replacement = "\(delimiter)\(body)\(delimiter)"
        var next = text
        let startOffset = text.distance(from: text.startIndex, to: range.lowerBound)
        next.replaceSubrange(range, with: replacement)
        let newStart = next.index(next.startIndex, offsetBy: startOffset + dLen)
        let newEnd = next.index(newStart, offsetBy: body.count)
        return ComposerMarkdownEditResult(text: next, selection: newStart..<newEnd)
    }

    private static func applyCodeBlock(
        text: String,
        range: Range<String.Index>
    ) -> ComposerMarkdownEditResult {
        let selected = String(text[range])
        let needsLeadingNewline = range.lowerBound > text.startIndex
            && text[text.index(before: range.lowerBound)] != "\n"
        let needsTrailingNewline = range.upperBound < text.endIndex
            && text[range.upperBound] != "\n"
        let prefix = needsLeadingNewline ? "\n```\n" : "```\n"
        let suffix = needsTrailingNewline ? "\n```\n" : "\n```"
        var next = text
        let startOffset = text.distance(from: text.startIndex, to: range.lowerBound)
        next.replaceSubrange(range, with: "\(prefix)\(selected)\(suffix)")
        let newStart = next.index(next.startIndex, offsetBy: startOffset + prefix.count)
        let newEnd = next.index(newStart, offsetBy: selected.count)
        return ComposerMarkdownEditResult(text: next, selection: newStart..<newEnd)
    }

    private static func toggleQuote(
        text: String,
        range: Range<String.Index>
    ) -> ComposerMarkdownEditResult {
        let lineStart = text[..<range.lowerBound].lastIndex(of: "\n")
            .map { text.index(after: $0) } ?? text.startIndex
        let lineEnd = text[range.upperBound...].firstIndex(of: "\n") ?? text.endIndex
        let block = String(text[lineStart..<lineEnd])
        let lines = block.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        let allQuoted = lines.allSatisfy { $0.hasPrefix("> ") || $0 == ">" }
        let updated = lines.map { line -> String in
            if allQuoted {
                if line.hasPrefix("> ") { return String(line.dropFirst(2)) }
                if line.hasPrefix(">") { return String(line.dropFirst(1)) }
                return line
            }
            return "> \(line)"
        }.joined(separator: "\n")
        var next = text
        let startOffset = text.distance(from: text.startIndex, to: lineStart)
        next.replaceSubrange(lineStart..<lineEnd, with: updated)
        let newStart = next.index(next.startIndex, offsetBy: startOffset)
        let newEnd = next.index(newStart, offsetBy: updated.count)
        return ComposerMarkdownEditResult(text: next, selection: newStart..<newEnd)
    }

    private static func matchesRegex(_ pattern: String, in text: String) -> Bool {
        guard let regex = try? NSRegularExpression(pattern: pattern, options: [.anchorsMatchLines]) else {
            return false
        }
        let nsRange = NSRange(text.startIndex..<text.endIndex, in: text)
        return regex.firstMatch(in: text, options: [], range: nsRange) != nil
    }
}
