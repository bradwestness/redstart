package cc.westness.redstart

internal data class ParsedLinkDestination(
    val url: String,
    val endExclusive: Int,
)

internal class InlineLinkScanCache {
    val parenMatch: HashMap<Int, Int> = HashMap()
    val mathNextStop: HashMap<Int, Int> = HashMap()
    var bareUrlRunStart: Int = -1
    var bareUrlRunEnd: Int = -1
    var bareUrlRunLastNonTrim: Int = -1
}

internal fun isSafeWebLinkUrl(url: String): Boolean {
    val validScheme = url.startsWith("https://", ignoreCase = true) ||
        url.startsWith("http://", ignoreCase = true) ||
        url.startsWith("mailto:", ignoreCase = true)
    return validScheme && url.none { it.isWhitespace() || it.isISOControl() }
}

internal fun isSafeFileLinkUrl(url: String): Boolean =
    url.startsWith("file:///", ignoreCase = true) && url.none { it.isISOControl() }

private const val BARE_URL_PREFIX_CHARS = " \t\r\n([{:,;\"'—–"
private const val BARE_URL_STOP_CHARS = "<>\"'`\\"
private const val BARE_URL_TRAILING_PUNCT = ".,;:!?"
private const val BARE_URL_TRIM_CANDIDATE_CHARS = ".,;:!?)]}"

private fun isBareUrlChar(ch: Char): Boolean =
    !ch.isWhitespace() && !ch.isISOControl() && ch !in BARE_URL_STOP_CHARS

private fun httpSchemeLength(line: String, start: Int): Int = when {
    line.startsWith("https://", start, ignoreCase = true) -> 8
    line.startsWith("http://", start, ignoreCase = true) -> 7
    else -> 0
}

private fun isValidHttpAuthority(authority: String): Boolean {
    val hostPort = authority.substringAfterLast('@')
    if (hostPort.isEmpty()) return false
    if (hostPort.startsWith('[')) return hostPort.indexOf(']') > 1
    val host = hostPort.substringBeforeLast(':')
    val badDots = host.isEmpty() || host.startsWith('.') || host.endsWith('.') || host.contains("..")
    return !badDots && (host.equals("localhost", ignoreCase = true) || host.contains('.'))
}

internal fun safeAutoLinkHttpUrl(raw: String): String? {
    val u = raw.trim()
    val hasHttp = u.startsWith("https://", ignoreCase = true) || u.startsWith("http://", ignoreCase = true)
    if (!hasHttp || u.any { it.isWhitespace() || it.isISOControl() || it in BARE_URL_STOP_CHARS }) {
        return null
    }
    val afterScheme = u.substring(u.indexOf("://") + 3)
    val authority = afterScheme.substringBefore('/').substringBefore('?').substringBefore('#')
    return if (isValidHttpAuthority(authority)) u else null
}

internal fun parseAngleAutoLinkUrl(line: String, start: Int): ParsedLinkDestination? {
    if (line.getOrNull(start) != '<' || httpSchemeLength(line, start + 1) == 0) return null
    var scan = start + 1
    while (scan < line.length && isBareUrlChar(line[scan])) {
        scan++
    }
    if (scan >= line.length || line[scan] != '>') return null
    val safe = safeAutoLinkHttpUrl(line.substring(start + 1, scan)) ?: return null
    return ParsedLinkDestination(url = safe, endExclusive = scan + 1)
}

private fun countBracketBalances(line: String, start: Int, end: Int): IntArray {
    val bal = IntArray(3)
    for (k in start until end) {
        when (line[k]) {
            '(' -> bal[0]--
            ')' -> bal[0]++
            '[' -> bal[1]--
            ']' -> bal[1]++
            '{' -> bal[2]--
            '}' -> bal[2]++
        }
    }
    return bal
}

private fun closingBracketIndex(ch: Char): Int = when (ch) {
    ')' -> 0
    ']' -> 1
    '}' -> 2
    else -> -1
}

private fun trimBareUrlEnd(line: String, start: Int, scanEnd: Int): Int {
    var end = scanEnd
    var bal: IntArray? = null
    while (end > start) {
        val ch = line[end - 1]
        if (ch in BARE_URL_TRAILING_PUNCT) {
            end--
            continue
        }
        val idx = closingBracketIndex(ch)
        if (idx >= 0) {
            val counts = bal ?: countBracketBalances(line, start, end).also { bal = it }
            if (counts[idx] > 0) {
                counts[idx]--
                end--
                continue
            }
        }
        break
    }
    return end
}

private fun resolveBareUrlRun(
    line: String,
    start: Int,
    cache: InlineLinkScanCache?,
): Pair<Int, Int> {
    if (cache != null && start >= cache.bareUrlRunStart && start < cache.bareUrlRunEnd) {
        return cache.bareUrlRunEnd to cache.bareUrlRunLastNonTrim
    }
    var scan = start
    var lastNonTrim = start - 1
    while (scan < line.length && isBareUrlChar(line[scan])) {
        if (line[scan] !in BARE_URL_TRIM_CANDIDATE_CHARS) lastNonTrim = scan
        scan++
    }
    if (cache != null) {
        cache.bareUrlRunStart = start
        cache.bareUrlRunEnd = scan
        cache.bareUrlRunLastNonTrim = lastNonTrim
    }
    return scan to lastNonTrim
}

internal fun parseBareHttpUrl(
    line: String,
    start: Int,
    cache: InlineLinkScanCache? = null,
): ParsedLinkDestination? {
    if (start > 0 && line[start - 1] !in BARE_URL_PREFIX_CHARS) return null
    val schemeLen = httpSchemeLength(line, start)
    if (schemeLen == 0) return null
    val (scanEnd, lastNonTrim) = resolveBareUrlRun(line, start, cache)
    val schemeEnd = start + schemeLen
    var authDelim = schemeEnd
    while (authDelim < scanEnd && line[authDelim] !in "/?#") authDelim++
    val authLocked = authDelim < scanEnd &&
        (line[authDelim] == '/' || line[authDelim] == '#' || lastNonTrim > authDelim)
    if (authLocked && !isValidHttpAuthority(line.substring(schemeEnd, authDelim))) return null
    val end = trimBareUrlEnd(line, start, scanEnd)
    val safe = safeAutoLinkHttpUrl(line.substring(start, end)) ?: return null
    return ParsedLinkDestination(url = safe, endExclusive = end)
}

private fun finishLinkDestination(
    line: String,
    rawUrl: String,
    afterUrl: Int,
    allowTitle: Boolean,
): ParsedLinkDestination? {
    if (line.getOrNull(afterUrl) == ')') {
        return ParsedLinkDestination(url = rawUrl, endExclusive = afterUrl + 1)
    }
    if (!allowTitle) return null
    var k = afterUrl
    while (k < line.length && line[k].isWhitespace()) k++
    if (k > afterUrl && line.getOrNull(k) == '"') {
        val closeQ = line.indexOf('"', k + 1)
        if (closeQ != -1 && line.getOrNull(closeQ + 1) == ')') {
            return ParsedLinkDestination(url = rawUrl, endExclusive = closeQ + 2)
        }
    }
    return null
}

private fun parseAngleBracketLinkDestination(
    line: String,
    start: Int,
    allowTitle: Boolean,
): ParsedLinkDestination? {
    var i = start + 1
    while (i < line.length) {
        val ch = line[i]
        if (ch == '<' || ch == '\r' || ch == '\n') return null
        if (ch == '>') {
            val inner = line.substring(start + 1, i).trim()
            return if (inner.isEmpty()) null else finishLinkDestination(line, inner, i + 1, allowTitle)
        }
        i++
    }
    return null
}

private fun populateRunParenMatches(line: String, openParenIndex: Int, cache: InlineLinkScanCache) {
    var runStart = openParenIndex
    while (runStart > 0 && !line[runStart - 1].isWhitespace()) runStart--
    val stack = ArrayDeque<Int>()
    var j = runStart
    while (j < line.length && !line[j].isWhitespace()) {
        when (line[j]) {
            '(' -> stack.addLast(j)
            ')' -> if (stack.isNotEmpty()) cache.parenMatch[stack.removeLast()] = j
        }
        j++
    }
    val runEnd = j
    if (stack.isNotEmpty()) {
        val innermost = stack.removeLast()
        cache.parenMatch[innermost] = if (runEnd < line.length) -(runEnd + 2) else -1
    }
    while (stack.isNotEmpty()) {
        cache.parenMatch[stack.removeLast()] = -1
    }
}

private fun findUnbracketedLinkCloseParen(
    line: String,
    openParenIndex: Int,
    cache: InlineLinkScanCache?,
): Int {
    if (cache != null) {
        cache.parenMatch[openParenIndex]?.let { return it }
        populateRunParenMatches(line, openParenIndex, cache)
        return cache.parenMatch[openParenIndex] ?: -1
    }
    var depth = 0
    var scan = openParenIndex + 1
    while (scan < line.length && !line[scan].isWhitespace()) {
        when (line[scan]) {
            '(' -> depth++
            ')' -> {
                if (depth == 0) return scan
                depth--
            }
        }
        scan++
    }
    return if (depth == 0 && scan < line.length) -(scan + 2) else -1
}

/**
 * Parses a CommonMark inline link destination starting at `(` in `[label](dest)`.
 * Supports `<...>` destinations (allowing spaces and parentheses, rejecting nested `<` or newlines),
 * bare destinations with balanced parentheses (rejecting internal whitespace), and optional
 * double-quoted titles when [allowTitle] is enabled.
 */
internal fun parseMarkdownLinkDestination(
    line: String,
    openParenIndex: Int,
    cache: InlineLinkScanCache? = null,
    allowTitle: Boolean = false,
): ParsedLinkDestination? {
    val start = openParenIndex + 1
    if (start >= line.length) return null
    if (line[start] == '<') return parseAngleBracketLinkDestination(line, start, allowTitle)
    val matched = findUnbracketedLinkCloseParen(line, openParenIndex, cache)
    if (matched >= 0) {
        return if (matched <= start) null else ParsedLinkDestination(line.substring(start, matched), matched + 1)
    }
    if (!allowTitle || matched == -1) return null
    val runEnd = -matched - 2
    if (runEnd <= start) return null
    return finishLinkDestination(line, line.substring(start, runEnd), runEnd, allowTitle = true)
}
