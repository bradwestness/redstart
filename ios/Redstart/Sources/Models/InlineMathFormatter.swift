import Foundation
import SwiftUI

/// Renders inline LaTeX math (`$...$`) inside Markdown prose, blockquotes, task lists,
/// and callouts using native Foundation `AttributedString` runs without requiring a WebView.
enum InlineMathFormatter {
    /// Parses inline Markdown while transforming valid `$...$` math spans into styled
    /// mathematical `AttributedString` runs and keeping backtick code spans and links intact.
    static func attributedMarkdown(_ markdown: String, basePointSize: CGFloat) -> AttributedString? {
        guard markdown.contains("$") else {
            return MarkdownLinkSanitizer.sanitizedAttributedMarkdown(markdown)
        }

        let (prefix, substituted, extracted) = extractInlineMathSpans(from: markdown)
        if extracted.isEmpty {
            return MarkdownLinkSanitizer.sanitizedAttributedMarkdown(markdown)
        }

        let attributed = MarkdownLinkSanitizer.sanitizedAttributedMarkdown(substituted)
            ?? AttributedString(substituted)

        var result = AttributedString()
        var cursor = attributed.startIndex

        while cursor < attributed.endIndex,
              let prefixRange = attributed[cursor..<attributed.endIndex].range(of: prefix)
        {
            if cursor < prefixRange.lowerBound {
                result.append(attributed[cursor..<prefixRange.lowerBound])
            }
            if let (index, tokenEnd) = parsePlaceholderIndex(
                in: attributed,
                digitsStart: prefixRange.upperBound,
                maxCount: extracted.count
            ) {
                let fullRange = prefixRange.lowerBound..<tokenEnd
                let existingLink = attributed[fullRange].link
                let existingColor = attributed[fullRange].foregroundColor
                var mathRun = renderLatex(extracted[index], basePointSize: basePointSize, depth: 0)
                if let existingLink {
                    mathRun.link = existingLink
                }
                if let existingColor {
                    mathRun.foregroundColor = existingColor
                }
                result.append(mathRun)
                cursor = tokenEnd
            } else {
                result.append(attributed[prefixRange])
                cursor = prefixRange.upperBound
            }
        }
        if cursor < attributed.endIndex {
            result.append(attributed[cursor..<attributed.endIndex])
        }
        return result
    }

    /// Renders a raw LaTeX expression (without surrounding `$`) into a styled `AttributedString`.
    static func renderLatex(
        _ source: String,
        basePointSize: CGFloat,
        depth: Int = 0
    ) -> AttributedString {
        InlineLatexRenderer.render(source, basePointSize: basePointSize, depth: depth)
    }

    // MARK: - Inline Span Extraction

    private static func makeCollisionFreePrefix(for source: String) -> String {
        var prefix = "RSZMATH"
        while source.contains(prefix) {
            prefix += "X"
        }
        return prefix
    }

    private static func parsePlaceholderIndex(
        in attributed: AttributedString,
        digitsStart: AttributedString.Index,
        maxCount: Int
    ) -> (index: Int, tokenEnd: AttributedString.Index)? {
        var scan = digitsStart
        var value = 0
        var hasDigits = false

        while scan < attributed.endIndex {
            let ch = attributed.characters[scan]
            guard ch.isASCII, let digit = ch.wholeNumberValue else { break }
            let (mul, ov1) = value.multipliedReportingOverflow(by: 10)
            let (sum, ov2) = mul.addingReportingOverflow(digit)
            if ov1 || ov2 || sum >= maxCount {
                return nil
            }
            value = sum
            hasDigits = true
            scan = attributed.characters.index(after: scan)
        }

        guard hasDigits,
              scan < attributed.endIndex,
              attributed.characters[scan] == "Z"
        else {
            return nil
        }
        let tokenEnd = attributed.characters.index(after: scan)
        return (value, tokenEnd)
    }

    private static func extractInlineMathSpans(from source: String) -> (String, String, [String]) {
        let chars = Array(source)
        let prefix = makeCollisionFreePrefix(for: source)
        var cache = InlineScanCache(chars: chars)
        var out = String()
        out.reserveCapacity(source.count)
        var extracted: [String] = []

        extractRange(
            chars: chars,
            start: 0,
            end: chars.count,
            prefix: prefix,
            allowLinks: true,
            cache: &cache,
            out: &out,
            extracted: &extracted
        )
        return (prefix, out, extracted)
    }

    private static func extractRange(
        chars: [Character],
        start: Int,
        end: Int,
        prefix: String,
        allowLinks: Bool,
        cache: inout InlineScanCache,
        out: inout String,
        extracted: inout [String]
    ) {
        var i = start
        var noMathUntil = -1

        while i < end {
            let ch = chars[i]

            if ch == "`" {
                let spanEnd = min(end, cache.skipCodeSpan(at: i))
                out.append(contentsOf: chars[i..<spanEnd])
                i = spanEnd
                continue
            }

            if ch == "\\", i + 1 < end, chars[i + 1] == "$" {
                out.append("\\$")
                i += 2
                continue
            }

            if allowLinks && ch == "[",
               let link = InlineMarkdownLinkScanner.matchMarkdownLink(chars, start: i, limit: end, cache: &cache)
            {
                if i > start && chars[i - 1] == "!" {
                    out.append(contentsOf: chars[i..<link.endExclusive])
                } else {
                    out.append("[")
                    extractRange(
                        chars: chars,
                        start: i + 1,
                        end: link.closeBracket,
                        prefix: prefix,
                        allowLinks: false,
                        cache: &cache,
                        out: &out,
                        extracted: &extracted
                    )
                    out.append(contentsOf: chars[link.closeBracket..<link.endExclusive])
                }
                i = link.endExclusive
                continue
            }

            if ch == "<",
               let autoEnd = InlineMarkdownLinkScanner.matchAngleAutoLink(chars, start: i, limit: end)
            {
                out.append(contentsOf: chars[i..<autoEnd])
                i = autoEnd
                continue
            }

            if (ch == "h" || ch == "H"),
               let urlEnd = InlineMarkdownLinkScanner.matchBareHttpUrl(chars, start: i, limit: end, cache: &cache)
            {
                out.append(contentsOf: chars[i..<urlEnd])
                i = urlEnd
                continue
            }

            if ch == "$" && i >= noMathUntil {
                let (closeIdx, reachedEnd) = findClosingInlineMathDollar(
                    chars,
                    openIndex: i,
                    limit: end,
                    allowLinks: allowLinks,
                    cache: &cache
                )
                if reachedEnd > noMathUntil {
                    noMathUntil = reachedEnd
                }
                if let closeIdx {
                    let rawExpr = String(chars[(i + 1)..<closeIdx])
                        .trimmingCharacters(in: .whitespaces)
                    if !rawExpr.isEmpty && !isCurrencyOnly(rawExpr) {
                        let placeholder = "\(prefix)\(extracted.count)Z"
                        extracted.append(rawExpr)
                        out.append(placeholder)
                        i = closeIdx + 1
                        continue
                    }
                }
            }

            out.append(ch)
            i += 1
        }
    }

    private static func findClosingInlineMathDollar(
        _ chars: [Character],
        openIndex: Int,
        limit: Int,
        allowLinks: Bool,
        cache: inout InlineScanCache
    ) -> (closeIndex: Int?, reachedEnd: Int) {
        guard openIndex + 2 < limit else { return (nil, -1) }
        let next = chars[openIndex + 1]
        guard next != "$", !next.isWhitespace else { return (nil, -1) }

        var j = openIndex + 1
        while j < limit {
            let ch = chars[j]
            if ch.isNewline {
                return (nil, j)
            }
            if ch == "`" {
                let codeEnd = min(limit, cache.skipCodeSpan(at: j))
                if let nlIdx = InlineMarkdownLinkScanner.firstNewlineIndex(chars, from: j, to: codeEnd) {
                    return (nil, nlIdx)
                }
                j = codeEnd
                continue
            }
            if allowLinks && ch == "[",
               let link = InlineMarkdownLinkScanner.matchMarkdownLink(chars, start: j, limit: limit, cache: &cache)
            {
                if let nlIdx = InlineMarkdownLinkScanner.firstNewlineIndex(chars, from: j, to: link.endExclusive) {
                    return (nil, nlIdx)
                }
                j = link.endExclusive
                continue
            }
            if ch == "<",
               let autoEnd = InlineMarkdownLinkScanner.matchAngleAutoLink(chars, start: j, limit: limit)
            {
                j = autoEnd
                continue
            }
            if (ch == "h" || ch == "H"),
               let urlEnd = InlineMarkdownLinkScanner.matchBareHttpUrl(chars, start: j, limit: limit, cache: &cache)
            {
                j = urlEnd
                continue
            }
            if ch == "$" && chars[j - 1] != "\\" {
                guard j > openIndex + 1, !chars[j - 1].isWhitespace else { return (nil, -1) }
                if j + 1 < limit, chars[j + 1].isNumber {
                    return (nil, -1)
                }
                return (j, -1)
            }
            j += 1
        }
        return (nil, limit)
    }

    private static func isCurrencyOnly(_ expr: String) -> Bool {
        let scalars = Array(expr)
        guard let first = scalars.first, first.isASCII, first.isNumber else { return false }
        var end = scalars.count
        if let last = scalars.last, "kKmMbB".contains(last) {
            end -= 1
        }
        guard end > 0 else { return false }
        for idx in 0..<end {
            let c = scalars[idx]
            if !(c.isASCII && (c.isNumber || c == "," || c == ".")) {
                return false
            }
        }
        return true
    }
}
