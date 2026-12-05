package cc.westness.redstart

internal const val MAX_HOST_SVG_CHARS = 256 * 1024
internal const val MAX_HOST_CHART_SVG_CHARS = 64 * 1024

private val SVG_ROOT_PREFIX_REGEX = Regex("""^<svg(?=[\s>/])""")
private val DISALLOWED_SVG_TAG_REGEX = Regex(
    """<\s*/?\s*(?:[^\s/>=:]+:)?(?:script|foreignobject|use|image|feimage|iframe|object|embed|style|a)\b""",
    RegexOption.IGNORE_CASE,
)
private val DISALLOWED_SVG_ATTR_REGEX = Regex(
    """(?:^|[\s/"'])(?:(?:[^\s/>=:]+:)?href|style|on[a-z]+)\s*=""",
    RegexOption.IGNORE_CASE,
)
private val SVG_URL_CALL_REGEX = Regex("""url\s*\(""", RegexOption.IGNORE_CASE)
private val XML_NUMERIC_ENTITY_REGEX = Regex("""&#(?:[xX]0*([0-9a-fA-F]{1,6})|0*([0-9]{1,7}));""")

internal fun isSafeHostSvg(xml: String, maxChars: Int = MAX_HOST_SVG_CHARS): Boolean {
    if (xml.isEmpty() || xml.length > maxChars) return false
    val trimmed = xml.trim()
    if (!SVG_ROOT_PREFIX_REGEX.containsMatchIn(trimmed)) return false
    if (!trimmed.endsWith("</svg>") && !trimmed.endsWith("/>")) return false
    if (trimmed.contains("<!") || trimmed.contains("<?")) return false
    if (DISALLOWED_SVG_TAG_REGEX.containsMatchIn(trimmed)) return false
    return hasOnlySafeTags(trimmed)
}

private fun hasOnlySafeTags(svg: String): Boolean {
    var cursor = 0
    while (cursor < svg.length) {
        val open = svg.indexOf('<', cursor)
        if (open < 0) break
        val close = findSafeTagEnd(svg, open + 1)
        if (close < 0) return false
        val tagBody = svg.substring(open + 1, close)
        val decoded = decodeNumericXmlEntitiesStrict(tagBody) ?: return false
        if (DISALLOWED_SVG_ATTR_REGEX.containsMatchIn(decoded)) return false
        if (!hasOnlyFragmentUrls(decoded)) return false
        cursor = close + 1
    }
    return true
}

/**
 * Finds the closing `>` of an XML tag starting at [start], tracking quoted attribute values and
 * failing closed on unclosed quotes, nested `<`, or unescaped `>` inside attribute quotes.
 */
private fun findSafeTagEnd(svg: String, start: Int): Int {
    var quote: Char? = null
    for (i in start until svg.length) {
        val ch = svg[i]
        if (quote != null) {
            if (ch == quote) {
                quote = null
            } else if (ch == '<' || ch == '>') {
                return -1
            }
        } else {
            when (ch) {
                '\'', '"' -> quote = ch
                '<' -> return -1
                '>' -> return i
            }
        }
    }
    return -1
}

private fun hasOnlyFragmentUrls(tagBody: String): Boolean {
    for (match in SVG_URL_CALL_REGEX.findAll(tagBody)) {
        val after = tagBody.substring(match.range.last + 1).trimStart()
        val unquoted = after.trimStart('"', '\'').trimStart()
        if (!unquoted.startsWith("#")) return false
    }
    return true
}

private fun decodeNumericXmlEntitiesStrict(input: String): String? {
    if (!input.contains("&#")) return input
    var invalid = false
    val decoded = XML_NUMERIC_ENTITY_REGEX.replace(input) { match ->
        val hex = match.groupValues[1]
        val dec = match.groupValues[2]
        val code = if (hex.isNotEmpty()) hex.toIntOrNull(16) else dec.toIntOrNull(10)
        if (code != null && code in 1..0x10FFFF && code !in 0xD800..0xDFFF) {
            String(Character.toChars(code))
        } else {
            invalid = true
            match.value
        }
    }
    if (invalid || decoded.contains("&#")) return null
    return decoded
}
