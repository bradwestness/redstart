package cc.westness.redstart

/**
 * Converts a raw JSON object/array string (including partially truncated JSON blobs from tool
 * payloads) into a clean human-readable `Key: Value` per-line format. Returns `null` if [raw]
 * does not start with `{` or `[`.
 */
internal fun formatToolJsonToKv(raw: String): String? {
    val trimmed = raw.trim()
    if (!trimmed.startsWith("{") && !trimmed.startsWith("[")) return null

    val truncMarker = "\n… (truncated)"
    val hadTrunc = trimmed.endsWith(truncMarker) || trimmed.endsWith("... (truncated)")
    val core = trimmed
        .removeSuffix(truncMarker)
        .removeSuffix("\n... (truncated)")
        .removeSuffix("... (truncated)")
        .trim()

    val strictParsed = parseJsonValue(core)
    if (strictParsed is Map<*, *> || strictParsed is List<*>) {
        val sb = StringBuilder()
        appendJsonKv(strictParsed, 0, sb)
        if (hadTrunc) sb.append("\n… (truncated)")
        return sb.toString().trimEnd()
    }

    val fallback = parseTruncatedJsonPairs(core)
    if (fallback.isNotEmpty()) {
        return buildString {
            fallback.forEachIndexed { idx, (k, v) ->
                if (idx > 0) append('\n')
                append(k).append(": ").append(v)
            }
            if (hadTrunc) append("\n… (truncated)")
        }
    }
    return null
}

/**
 * Minimal pure-Kotlin RFC 8259 JSON parser returning `Map<String, Any?>`, `List<Any?>`,
 * `String`, `Boolean`, `Double`/`Long`, or `null`. Avoids Android `org.json` stub differences
 * in pure JVM unit tests.
 */
internal fun parseJsonValue(raw: String): Any? {
    val p = SimpleJsonParser(raw)
    val value = p.parseValue() ?: return null
    p.skipWs()
    return if (p.pos == raw.length) value else null
}

private class SimpleJsonParser(private val s: String) {
    var pos: Int = 0

    fun skipWs() {
        while (pos < s.length && s[pos].isWhitespace()) pos++
    }

    fun parseValue(depth: Int = 0): Any? {
        if (depth > 16) return null
        skipWs()
        if (pos >= s.length) return null
        return when (s[pos]) {
            '{' -> parseObject(depth + 1)
            '[' -> parseArray(depth + 1)
            '"' -> parseString()
            't' -> if (s.startsWith("true", pos)) { pos += 4; true } else null
            'f' -> if (s.startsWith("false", pos)) { pos += 5; false } else null
            'n' -> if (s.startsWith("null", pos)) { pos += 4; JSON_NULL } else null
            '-', in '0'..'9' -> parseNumber()
            else -> null
        }
    }

    private fun parseObject(depth: Int): Map<String, Any?>? {
        pos++
        skipWs()
        val map = linkedMapOf<String, Any?>()
        if (pos < s.length && s[pos] == '}') {
            pos++
            return map
        }
        while (pos < s.length) {
            skipWs()
            if (pos >= s.length || s[pos] != '"') return null
            val key = parseString() ?: return null
            skipWs()
            if (pos >= s.length || s[pos] != ':') return null
            pos++
            val v = parseValue(depth) ?: return null
            map[key] = if (v === JSON_NULL) null else v
            skipWs()
            if (pos >= s.length) return null
            when (s[pos]) {
                ',' -> pos++
                '}' -> { pos++; return map }
                else -> return null
            }
        }
        return null
    }

    private fun parseArray(depth: Int): List<Any?>? {
        pos++
        skipWs()
        val list = mutableListOf<Any?>()
        if (pos < s.length && s[pos] == ']') {
            pos++
            return list
        }
        while (pos < s.length) {
            val v = parseValue(depth) ?: return null
            list.add(if (v === JSON_NULL) null else v)
            skipWs()
            if (pos >= s.length) return null
            when (s[pos]) {
                ',' -> pos++
                ']' -> { pos++; return list }
                else -> return null
            }
        }
        return null
    }

    private fun parseEscapeChar(): Char? {
        if (pos >= s.length) return null
        return when (val esc = s[pos++]) {
            '"', '\\', '/' -> esc
            'b' -> '\b'
            'f' -> '\u000C'
            'n' -> '\n'
            'r' -> '\r'
            't' -> '\t'
            'u' -> parseUnicodeEscape()
            else -> esc
        }
    }

    private fun parseUnicodeEscape(): Char? {
        if (pos + 4 > s.length) return null
        val code = s.substring(pos, pos + 4).toIntOrNull(16) ?: return null
        pos += 4
        return code.toChar()
    }

    private fun parseString(): String? {
        pos++
        val sb = StringBuilder()
        while (pos < s.length) {
            val ch = s[pos++]
            if (ch == '"') return sb.toString()
            if (ch == '\\') {
                sb.append(parseEscapeChar() ?: return null)
            } else {
                sb.append(ch)
            }
        }
        return null
    }

    private fun skipDigits() {
        while (pos < s.length && s[pos].isDigit()) pos++
    }

    private fun consumeChar(c: Char): Boolean {
        if (pos < s.length && s[pos] == c) {
            pos++
            return true
        }
        return false
    }

    private fun parseNumber(): Any? {
        val start = pos
        consumeChar('-')
        skipDigits()
        var isFloat = consumeChar('.')
        if (isFloat) skipDigits()
        if (consumeChar('e') || consumeChar('E')) {
            isFloat = true
            if (!consumeChar('+')) consumeChar('-')
            skipDigits()
        }
        val numStr = s.substring(start, pos)
        return if (isFloat) numStr.toDoubleOrNull() else numStr.toLongOrNull() ?: numStr.toDoubleOrNull()
    }

    companion object {
        private val JSON_NULL = Any()
    }
}

private fun appendJsonKv(value: Any?, indent: Int, out: StringBuilder) {
    if (out.length >= 6000 || indent > 6) return
    val pad = "  ".repeat(indent)
    when (value) {
        is Map<*, *> -> appendJsonMap(value, pad, indent, out)
        is List<*> -> appendJsonList(value, pad, indent, out)
        else -> {
            out.append(pad)
            appendJsonScalar(value, indent, out)
            out.append('\n')
        }
    }
}

private fun appendJsonMap(map: Map<*, *>, pad: String, indent: Int, out: StringBuilder) {
    if (map.isEmpty()) {
        out.append(pad).append("{}\n")
        return
    }
    for ((k, v) in map) {
        if (out.length >= 6000) break
        appendJsonKvEntry(pad, k.toString(), v, indent + 1, out)
    }
}

private fun appendJsonList(list: List<*>, pad: String, indent: Int, out: StringBuilder) {
    if (list.isEmpty()) {
        out.append(pad).append("[]\n")
        return
    }
    for (item in list.take(24)) {
        if (out.length >= 6000) break
        appendJsonListItem(item, pad, indent, out)
    }
}

private fun appendJsonListItem(item: Any?, pad: String, indent: Int, out: StringBuilder) {
    when {
        item is Map<*, *> && item.isNotEmpty() -> {
            var first = true
            for ((k, v) in item) {
                if (out.length >= 6000) break
                val pfx = if (first) "$pad- " else "$pad  "
                first = false
                appendJsonKvEntry(pfx, k.toString(), v, indent + 2, out)
            }
        }
        item is List<*> -> {
            out.append(pad).append("-\n")
            appendJsonKv(item, indent + 1, out)
        }
        else -> {
            out.append(pad).append("- ")
            appendJsonScalar(item, indent + 1, out)
            out.append('\n')
        }
    }
}

private fun appendJsonKvEntry(prefix: String, key: String, value: Any?, childIndent: Int, out: StringBuilder) {
    when {
        value is Map<*, *> && value.isNotEmpty() -> {
            out.append(prefix).append(key).append(":\n")
            appendJsonKv(value, childIndent, out)
        }
        value is List<*> && value.isNotEmpty() -> {
            out.append(prefix).append(key).append(":\n")
            appendJsonKv(value, childIndent, out)
        }
        else -> {
            out.append(prefix).append(key).append(": ")
            appendJsonScalar(value, childIndent, out)
            out.append('\n')
        }
    }
}

private fun appendJsonScalar(value: Any?, indent: Int, out: StringBuilder) {
    when (value) {
        null -> out.append("null")
        is Map<*, *> -> out.append("{}")
        is List<*> -> out.append("[]")
        is String -> {
            if (value.contains('\n')) {
                val subPad = "  ".repeat(indent)
                out.append('\n')
                val lines = value.lines().take(20)
                lines.forEachIndexed { idx, line ->
                    out.append(subPad).append(line)
                    if (idx < lines.lastIndex) out.append('\n')
                }
            } else {
                out.append(value)
            }
        }
        else -> out.append(value.toString())
    }
}

private val TRUNCATED_JSON_KV_REGEX = Regex(""""([^"\\]{1,64})"\s*:\s*(?:"((?:[^"\\]|\\.)*)"?|([^{}\[\],]+))""")

private fun parseTruncatedJsonPairs(raw: String): List<Pair<String, String>> {
    val out = mutableListOf<Pair<String, String>>()
    for (m in TRUNCATED_JSON_KV_REGEX.findAll(raw)) {
        val key = m.groupValues[1]
        val strVal = m.groupValues[2]
        val primVal = m.groupValues[3].trim()
        val display = if (strVal.isNotEmpty()) {
            strVal.replace("\\n", "\n").replace("\\\"", "\"").replace("\\\\", "\\")
        } else {
            primVal
        }
        if (key.isNotBlank() && display.isNotBlank()) {
            out.add(key to display)
            if (out.size >= 16) break
        }
    }
    return out
}
