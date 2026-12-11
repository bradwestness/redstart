package cc.westness.redstart

import uniffi.redstart_core.isSafeFileLinkUrl as coreIsSafeFileLinkUrl
import uniffi.redstart_core.isSafeWebLinkUrl as coreIsSafeWebLinkUrl
import uniffi.redstart_core.parseAngleAutoLinkUrl as coreParseAngleAutoLinkUrl
import uniffi.redstart_core.parseBareHttpUrl as coreParseBareHttpUrl
import uniffi.redstart_core.parseMarkdownLinkDestination as coreParseMarkdownLinkDestination
import uniffi.redstart_core.safeAutoLinkHttpUrl as coreSafeAutoLinkHttpUrl

internal data class ParsedLinkDestination(
    val url: String,
    val endExclusive: Int,
)
internal class InlineLinkScanCache {
    val mathNextStop: HashMap<Int, Int> = HashMap()
    var bareUrlRunStart: Int = -1
    var bareUrlRunEnd: Int = -1
    var failedUnbracketedParenRunEnd: Int = -1
}

private const val BARE_URL_PREFIX_CHARS = " \t\r\n([{:,;\"'—–"
private const val BARE_URL_STOP_CHARS = "<>\"'`\\"
private val URL_AUTH_DELIMS = charArrayOf('/', '?', '#')

internal fun isSafeWebLinkUrl(url: String): Boolean = coreIsSafeWebLinkUrl(url)

internal fun isSafeFileLinkUrl(url: String): Boolean = coreIsSafeFileLinkUrl(url)

internal fun safeAutoLinkHttpUrl(raw: String): String? = coreSafeAutoLinkHttpUrl(raw)

private fun httpPrefixLen(line: String, start: Int): Int = when {
    line.regionMatches(start, "https://", 0, 8, ignoreCase = true) -> 8
    line.regionMatches(start, "http://", 0, 7, ignoreCase = true) -> 7
    else -> 0
}

internal fun parseAngleAutoLinkUrl(line: String, start: Int): ParsedLinkDestination? {
    if (start < 0 || line.getOrNull(start) != '<' || httpPrefixLen(line, start + 1) == 0) return null
    return coreParseAngleAutoLinkUrl(line, start.toUInt())?.let {
        ParsedLinkDestination(url = it.url, endExclusive = it.endExclusiveUtf16.toInt())
    }
}

private fun resolveBareUrlRunEnd(line: String, start: Int, cache: InlineLinkScanCache?): Int {
    if (cache != null && start >= cache.bareUrlRunStart && start < cache.bareUrlRunEnd) {
        return cache.bareUrlRunEnd
    }
    var scan = start
    while (scan < line.length && !line[scan].isWhitespace() && !line[scan].isISOControl() &&
        line[scan] !in BARE_URL_STOP_CHARS
    ) {
        scan++
    }
    if (cache != null) {
        cache.bareUrlRunStart = start
        cache.bareUrlRunEnd = scan
    }
    return scan
}

internal fun parseBareHttpUrl(
    line: String,
    start: Int,
    cache: InlineLinkScanCache? = null,
): ParsedLinkDestination? {
    if (start < 0 || (start > 0 && line[start - 1] !in BARE_URL_PREFIX_CHARS)) return null
    val schemeLen = httpPrefixLen(line, start)
    if (schemeLen == 0) return null
    val runEnd = resolveBareUrlRunEnd(line, start, cache)
    val schemeEnd = start + schemeLen
    val authEnd = line.indexOfAny(URL_AUTH_DELIMS, schemeEnd).let { if (it in schemeEnd until runEnd) it else runEnd }
    if (authEnd < runEnd) {
        val auth = line.substring(schemeEnd, authEnd)
        if (!auth.contains('.') && !auth.equals("localhost", ignoreCase = true) && !auth.startsWith('[')) {
            return null
        }
    }
    val parsed = coreParseBareHttpUrl(line.substring(start, runEnd), 0u) ?: return null
    return ParsedLinkDestination(url = parsed.url, endExclusive = start + parsed.endExclusiveUtf16.toInt())
}

internal fun parseMarkdownLinkDestination(
    line: String,
    openParenIndex: Int,
    cache: InlineLinkScanCache? = null,
    allowTitle: Boolean = false,
): ParsedLinkDestination? {
    if (openParenIndex < 0 || line.getOrNull(openParenIndex) != '(') return null
    val nextCh = line.getOrNull(openParenIndex + 1) ?: return null
    if (nextCh != '<' && cache != null && openParenIndex < cache.failedUnbracketedParenRunEnd) {
        return null
    }
    val parsed = coreParseMarkdownLinkDestination(line, openParenIndex.toUInt(), allowTitle)
    if (parsed != null) {
        return ParsedLinkDestination(url = parsed.url, endExclusive = parsed.endExclusiveUtf16.toInt())
    }
    if (nextCh != '<' && cache != null && !allowTitle) {
        var scan = openParenIndex + 1
        while (scan < line.length && !line[scan].isWhitespace()) scan++
        cache.failedUnbracketedParenRunEnd = scan
    }
    return null
}
