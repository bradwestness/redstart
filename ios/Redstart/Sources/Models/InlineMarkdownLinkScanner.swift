import Foundation
import RedstartCore

/// Matched Markdown inline link boundaries (`[label](destination)`).
struct MatchedMarkdownLink {
    let closeBracket: Int
    let endExclusive: Int
}

/// Linear-time memoization state for backtick code spans, link destinations, and bare URLs.
struct InlineScanCache {
    let codeSpanEndByStart: [Int: Int]
    var bareUrlRunStart: Int = -1
    var bareUrlRunEnd: Int = -1
    var failedParenScanEnd: Int = -1
    var failedTitleQuoteEnd: Int = -1

    init(chars: [Character]) {
        var runs: [(start: Int, length: Int)] = []
        let count = chars.count
        var i = 0
        while i < count {
            if chars[i] == "`" {
                let start = i
                while i < count && chars[i] == "`" {
                    i += 1
                }
                runs.append((start: start, length: i - start))
            } else {
                i += 1
            }
        }
        var endMap: [Int: Int] = [:]
        endMap.reserveCapacity(runs.count)
        var nextStartByLength: [Int: Int] = [:]
        for run in runs.reversed() {
            if let closeStart = nextStartByLength[run.length] {
                endMap[run.start] = closeStart + run.length
            } else {
                endMap[run.start] = run.start + run.length
            }
            nextStartByLength[run.length] = run.start
        }
        self.codeSpanEndByStart = endMap
    }

    func skipCodeSpan(at start: Int) -> Int {
        codeSpanEndByStart[start] ?? (start + 1)
    }
}

/// O(N) Markdown inline link, angle-bracket autolink, and bare HTTP(S) URL boundary scanners
/// backed by `RedstartCore`'s shared link parsers.
enum InlineMarkdownLinkScanner {
    private static let bareUrlPrefixChars: Set<Character> = [
        " ", "\t", "\r", "\n", "(", "[", "{", ":", ",", ";", "\"", "'", "—", "–",
    ]
    private static let bareUrlStopChars: Set<Character> = [
        "<", ">", "\"", "'", "`", "\\",
    ]

    static func matchMarkdownLink(
        _ chars: [Character],
        start: Int,
        limit: Int,
        cache: inout InlineScanCache
    ) -> MatchedMarkdownLink? {
        guard let closeBracket = findClosingLinkBracket(chars, start: start, limit: limit, cache: cache),
              closeBracket + 1 < limit,
              chars[closeBracket + 1] == "("
        else {
            return nil
        }
        guard let destEnd = matchMarkdownLinkDestination(
            chars,
            openParen: closeBracket + 1,
            limit: limit,
            cache: &cache
        ) else {
            return nil
        }
        return MatchedMarkdownLink(closeBracket: closeBracket, endExclusive: destEnd)
    }

    static func matchAngleAutoLink(_ chars: [Character], start: Int, limit: Int) -> Int? {
        guard start + 8 < limit,
              chars[start] == "<",
              httpSchemeLength(chars, at: start + 1, limit: limit) > 0
        else {
            return nil
        }
        var j = start + 1
        while j < limit {
            let ch = chars[j]
            if ch == ">" {
                let slice = String(chars[start...j])
                guard let parsed = parseAngleAutoLinkUrl(line: slice, startUtf16: 0) else {
                    return nil
                }
                return advanceCharIndex(
                    chars,
                    from: start,
                    limit: j + 1,
                    utf16Count: Int(parsed.endExclusiveUtf16)
                )
            }
            if ch == "<" || ch.isWhitespace || isControlCharacter(ch) {
                return nil
            }
            j += 1
        }
        return nil
    }

    static func matchBareHttpUrl(
        _ chars: [Character],
        start: Int,
        limit: Int,
        cache: inout InlineScanCache
    ) -> Int? {
        if start > 0 && !bareUrlPrefixChars.contains(chars[start - 1]) {
            return nil
        }
        let schemeLen = httpSchemeLength(chars, at: start, limit: limit)
        guard schemeLen > 0 else { return nil }

        let runEnd: Int
        if start >= cache.bareUrlRunStart && start < cache.bareUrlRunEnd {
            runEnd = min(limit, cache.bareUrlRunEnd)
        } else {
            var scan = start
            while scan < limit {
                let ch = chars[scan]
                if ch.isWhitespace || isControlCharacter(ch) || bareUrlStopChars.contains(ch) {
                    break
                }
                scan += 1
            }
            cache.bareUrlRunStart = start
            cache.bareUrlRunEnd = scan
            runEnd = scan
        }

        let schemeEnd = start + schemeLen
        var authEnd = schemeEnd
        while authEnd < runEnd {
            let ch = chars[authEnd]
            if ch == "/" || ch == "?" || ch == "#" { break }
            authEnd += 1
        }
        if authEnd < runEnd {
            let auth = String(chars[schemeEnd..<authEnd])
            let hostPort = auth.split(separator: "@", omittingEmptySubsequences: false).last.map(String.init) ?? auth
            let host = hostPort.hasPrefix("[")
                ? hostPort
                : (hostPort.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false).first.map(String.init) ?? hostPort)
            if !host.contains(".")
                && host.lowercased() != "localhost"
                && !host.hasPrefix("[")
            {
                return nil
            }
        }

        let slice = String(chars[start..<runEnd])
        guard let parsed = parseBareHttpUrl(line: slice, startUtf16: 0) else {
            return nil
        }
        return advanceCharIndex(chars, from: start, limit: runEnd, utf16Count: Int(parsed.endExclusiveUtf16))
    }

    static func firstNewlineIndex(_ chars: [Character], from start: Int, to end: Int) -> Int? {
        var idx = start
        while idx < end {
            if chars[idx].isNewline {
                return idx
            }
            idx += 1
        }
        return nil
    }

    // MARK: - Private Helpers

    private static func findClosingLinkBracket(
        _ chars: [Character],
        start: Int,
        limit: Int,
        cache: InlineScanCache
    ) -> Int? {
        var scan = start + 1
        while scan < limit {
            let ch = chars[scan]
            if ch == "\\" && scan + 1 < limit {
                scan += 2
                continue
            }
            if ch == "`" {
                scan = min(limit, cache.skipCodeSpan(at: scan))
                continue
            }
            if ch == "[" {
                return nil
            }
            if ch == "]" {
                return scan > start + 1 ? scan : nil
            }
            scan += 1
        }
        return nil
    }

    private static func matchMarkdownLinkDestination(
        _ chars: [Character],
        openParen: Int,
        limit: Int,
        cache: inout InlineScanCache
    ) -> Int? {
        guard openParen + 1 < limit, chars[openParen] == "(" else { return nil }
        let sliceEnd: Int
        if chars[openParen + 1] == "<" {
            var j = openParen + 2
            var foundClose = -1
            while j < limit {
                let ch = chars[j]
                if ch == "<" || ch.isNewline { return nil }
                if ch == ">" {
                    foundClose = j
                    break
                }
                j += 1
            }
            guard foundClose > openParen + 2,
                  let closeParen = findLinkDestinationCloseParen(
                      chars,
                      afterUrl: foundClose + 1,
                      limit: limit,
                      cache: &cache
                  )
            else {
                return nil
            }
            sliceEnd = closeParen + 1
        } else {
            if openParen < cache.failedParenScanEnd {
                return nil
            }
            var j = openParen + 1
            var depth = 0
            var resolvedEnd: Int?
            while j < limit {
                let ch = chars[j]
                if ch.isWhitespace {
                    if depth == 0,
                       !ch.isNewline,
                       let closeParen = findLinkDestinationCloseParen(
                           chars,
                           afterUrl: j,
                           limit: limit,
                           cache: &cache
                       )
                    {
                        resolvedEnd = closeParen + 1
                    }
                    break
                }
                if ch == "(" {
                    depth += 1
                } else if ch == ")" {
                    if depth == 0 {
                        resolvedEnd = j + 1
                        break
                    }
                    depth -= 1
                }
                j += 1
            }
            guard let endIdx = resolvedEnd else {
                if j > cache.failedParenScanEnd {
                    cache.failedParenScanEnd = j
                }
                return nil
            }
            sliceEnd = endIdx
        }

        let slice = String(chars[openParen..<sliceEnd])
        guard let parsed = parseMarkdownLinkDestination(
            line: slice,
            openParenUtf16: 0,
            allowTitle: true
        ) else {
            return nil
        }
        return advanceCharIndex(chars, from: openParen, limit: sliceEnd, utf16Count: Int(parsed.endExclusiveUtf16))
    }

    private static func findLinkDestinationCloseParen(
        _ chars: [Character],
        afterUrl: Int,
        limit: Int,
        cache: inout InlineScanCache
    ) -> Int? {
        guard afterUrl < limit else { return nil }
        if chars[afterUrl] == ")" {
            return afterUrl
        }
        var j = afterUrl
        while j < limit && chars[j].isWhitespace && !chars[j].isNewline {
            j += 1
        }
        guard j > afterUrl, j < limit, chars[j] == "\"" else { return nil }
        if j < cache.failedTitleQuoteEnd {
            return nil
        }
        var q = j + 1
        while q < limit && chars[q] != "\"" && !chars[q].isNewline {
            q += 1
        }
        guard q < limit, chars[q] == "\"" else {
            if q > cache.failedTitleQuoteEnd {
                cache.failedTitleQuoteEnd = q
            }
            return nil
        }
        guard q + 1 < limit, chars[q + 1] == ")" else { return nil }
        return q + 1
    }

    private static func httpSchemeLength(_ chars: [Character], at start: Int, limit: Int) -> Int {
        if matchesAsciiCaseInsensitive(chars, at: start, limit: limit, literal: "https://") {
            return 8
        }
        if matchesAsciiCaseInsensitive(chars, at: start, limit: limit, literal: "http://") {
            return 7
        }
        return 0
    }

    private static func matchesAsciiCaseInsensitive(
        _ chars: [Character],
        at start: Int,
        limit: Int,
        literal: String
    ) -> Bool {
        let target = Array(literal)
        guard start + target.count <= limit else { return false }
        for offset in 0..<target.count {
            let ch = chars[start + offset]
            guard ch.isASCII, ch.lowercased() == String(target[offset]) else { return false }
        }
        return true
    }

    private static func isControlCharacter(_ ch: Character) -> Bool {
        guard ch.unicodeScalars.count == 1, let scalar = ch.unicodeScalars.first else {
            return false
        }
        let v = scalar.value
        return v <= 0x1F || (v >= 0x7F && v <= 0x9F)
    }

    private static func advanceCharIndex(
        _ chars: [Character],
        from start: Int,
        limit: Int,
        utf16Count: Int
    ) -> Int {
        var consumed = 0
        var idx = start
        while idx < limit && consumed < utf16Count {
            for scalar in chars[idx].unicodeScalars {
                consumed += scalar.utf16.count
            }
            idx += 1
        }
        return idx
    }
}
