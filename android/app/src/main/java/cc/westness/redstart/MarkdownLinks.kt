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
    var failedBareUrlRunEnd: Int = -1
    var failedUnbracketedParenRunEnd: Int = -1
}

private const val BARE_URL_STOP_CHARS = "<>\"'`\\"

internal fun isSafeWebLinkUrl(url: String): Boolean = coreIsSafeWebLinkUrl(url)

internal fun isSafeFileLinkUrl(url: String): Boolean = coreIsSafeFileLinkUrl(url)

internal fun safeAutoLinkHttpUrl(raw: String): String? = coreSafeAutoLinkHttpUrl(raw)

private fun hasHttpPrefix(line: String, start: Int): Boolean =
    line.regionMatches(start, "https://", 0, 8, ignoreCase = true) ||
        line.regionMatches(start, "http://", 0, 7, ignoreCase = true)

internal fun parseAngleAutoLinkUrl(line: String, start: Int): ParsedLinkDestination? {
    if (start < 0 || line.getOrNull(start) != '<' || !hasHttpPrefix(line, start + 1)) return null
    return coreParseAngleAutoLinkUrl(line, start.toUInt())?.let {
        ParsedLinkDestination(url = it.url, endExclusive = it.endExclusiveUtf16.toInt())
    }
}

internal fun parseBareHttpUrl(
    line: String,
    start: Int,
    cache: InlineLinkScanCache? = null,
): ParsedLinkDestination? {
    if (start < 0 || !hasHttpPrefix(line, start)) return null
    if (cache != null && start < cache.failedBareUrlRunEnd) return null
    val parsed = coreParseBareHttpUrl(line, start.toUInt())
    if (parsed != null) {
        return ParsedLinkDestination(url = parsed.url, endExclusive = parsed.endExclusiveUtf16.toInt())
    }
    if (cache != null) {
        var scan = start
        while (scan < line.length && !line[scan].isWhitespace() && !line[scan].isISOControl() &&
            line[scan] !in BARE_URL_STOP_CHARS
        ) {
            scan++
        }
        cache.failedBareUrlRunEnd = scan
    }
    return null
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
