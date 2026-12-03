package cc.westness.redstart

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle

internal enum class HighlightLanguage {
    RUST,
    KOTLIN,
    PYTHON,
    JS_TS,
    JSON,
    TOML_YAML,
    SHELL,
    HTML_XML,
    CSS,
    SQL,
    GO,
    C_LIKE,
    PLAIN,
}

internal data class SyntaxPalette(
    val defaultText: Color,
    val keyword: Color,
    val typeName: Color,
    val string: Color,
    val comment: Color,
    val number: Color,
    val annotation: Color,
    val property: Color,
) {
    companion object {
        // GitHub Dark
        val Dark = SyntaxPalette(
            defaultText = Color(0xFFE2E8F0),
            keyword = Color(0xFFFF7B72),
            typeName = Color(0xFFFFA657),
            string = Color(0xFFA5D6FF),
            comment = Color(0xFF7D8590),
            number = Color(0xFF79C0FF),
            annotation = Color(0xFFD2A8FF),
            property = Color(0xFF7EE787),
        )

        // GitHub Light
        val Light = SyntaxPalette(
            defaultText = Color(0xFF24292F),
            keyword = Color(0xFFCF222E),
            typeName = Color(0xFF953800),
            string = Color(0xFF0A3069),
            comment = Color(0xFF6E7781),
            number = Color(0xFF0550AE),
            annotation = Color(0xFF8250DF),
            property = Color(0xFF116329),
        )

        fun forTheme(isDark: Boolean): SyntaxPalette = if (isDark) Dark else Light
    }
}

internal fun resolveHighlightLanguage(languageHint: String, code: String = ""): HighlightLanguage {
    val norm = languageHint.trim().lowercase().removePrefix(".")
    languageFromToken(norm)?.let { return it }

    // Extract extension from file paths / titles / diff headers like
    // `"crates/foo/src/lib.rs  +12 -3"` or `"Edit MainActivity.kt"`.
    inferLanguageFromText(languageHint)?.let { return it }

    // Infer language from unified diff file headers (e.g. `diff --git a/foo.rs b/foo.rs` or `+++ b/foo.rs`)
    for (line in code.lineSequence().take(12)) {
        val candidatePath = when {
            line.startsWith("+++ ") || line.startsWith("--- ") -> line.substring(4).trim()
                .substringBefore('\t')
                .substringBefore(' ')
                .removePrefix("a/")
                .removePrefix("b/")
            line.startsWith("diff --git ") -> line.substringAfterLast(' ').removePrefix("b/")
            else -> null
        }
        if (!candidatePath.isNullOrBlank() && candidatePath != "/dev/null") {
            inferLanguageFromText(candidatePath)?.let { return it }
        }
    }
    return HighlightLanguage.PLAIN
}

private fun inferLanguageFromText(text: String): HighlightLanguage? {
    val tokens = text.split(' ', '\t', '(', ')', '[', ']', ',', '`', '\'', '"')
    for (tok in tokens) {
        val clean = tok.trim().trimEnd(':', ';', '?')
        val dot = clean.lastIndexOf('.')
        if (dot >= 0 && dot < clean.lastIndex) {
            val ext = clean.substring(dot + 1).lowercase()
            languageFromToken(ext)?.let { return it }
        }
    }
    return null
}

private fun nextNonWhitespaceChar(line: String, startIndex: Int): Char? {
    var idx = startIndex
    val n = line.length
    while (idx < n) {
        val ch = line[idx]
        if (!ch.isWhitespace()) return ch
        idx++
    }
    return null
}

/**
 * Converts a raw JSON object/array string (including partially truncated JSON blobs from tool
 * payloads) into a clean human-readable `Key: Value` per-line format. Returns `null` if [raw]
 * does not start with `{` or `[`.
 */
internal fun formatToolJsonToKv(raw: String): String? {
    val trimmed = raw.trim()
    if (!trimmed.startsWith("{") && !trimmed.startsWith("[")) return null

    // Strip any trailing truncation notice before attempting strict JSON parse.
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

    // Best-effort fallback for truncated single-line JSON like `{"Prompt":"Perform a...`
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
        pos++ // '{'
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
        pos++ // '['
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

    private fun parseString(): String? {
        pos++ // '"'
        val sb = StringBuilder()
        while (pos < s.length) {
            val ch = s[pos++]
            if (ch == '"') return sb.toString()
            if (ch == '\\') {
                if (pos >= s.length) return null
                when (val esc = s[pos++]) {
                    '"', '\\', '/' -> sb.append(esc)
                    'b' -> sb.append('\b')
                    'f' -> sb.append('\u000C')
                    'n' -> sb.append('\n')
                    'r' -> sb.append('\r')
                    't' -> sb.append('\t')
                    'u' -> {
                        if (pos + 4 > s.length) return null
                        val code = s.substring(pos, pos + 4).toIntOrNull(16) ?: return null
                        sb.append(code.toChar())
                        pos += 4
                    }
                    else -> sb.append(esc)
                }
            } else {
                sb.append(ch)
            }
        }
        return null
    }

    private fun parseNumber(): Any? {
        val start = pos
        if (pos < s.length && s[pos] == '-') pos++
        while (pos < s.length && s[pos].isDigit()) pos++
        var isFloat = false
        if (pos < s.length && s[pos] == '.') {
            isFloat = true
            pos++
            while (pos < s.length && s[pos].isDigit()) pos++
        }
        if (pos < s.length && (s[pos] == 'e' || s[pos] == 'E')) {
            isFloat = true
            pos++
            if (pos < s.length && (s[pos] == '+' || s[pos] == '-')) pos++
            while (pos < s.length && s[pos].isDigit()) pos++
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
        is Map<*, *> -> {
            if (value.isEmpty()) {
                out.append(pad).append("{}\n")
                return
            }
            for ((k, v) in value) {
                if (out.length >= 6000) break
                appendJsonKvEntry(pad, k.toString(), v, indent + 1, out)
            }
        }
        is List<*> -> {
            if (value.isEmpty()) {
                out.append(pad).append("[]\n")
                return
            }
            for (item in value.take(24)) {
                if (out.length >= 6000) break
                if (item is Map<*, *> && item.isNotEmpty()) {
                    var first = true
                    for ((k, v) in item) {
                        if (out.length >= 6000) break
                        val pfx = if (first) "$pad- " else "$pad  "
                        first = false
                        appendJsonKvEntry(pfx, k.toString(), v, indent + 2, out)
                    }
                } else if (item is List<*>) {
                    out.append(pad).append("-\n")
                    appendJsonKv(item, indent + 1, out)
                } else {
                    out.append(pad).append("- ")
                    appendJsonScalar(item, indent + 1, out)
                    out.append('\n')
                }
            }
        }
        else -> {
            out.append(pad)
            appendJsonScalar(value, indent, out)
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

private fun languageFromToken(token: String): HighlightLanguage? = when (token) {
    "rs", "rust" -> HighlightLanguage.RUST
    "kt", "kts", "kotlin" -> HighlightLanguage.KOTLIN
    "py", "python" -> HighlightLanguage.PYTHON
    "js", "jsx", "ts", "tsx", "mjs", "cjs", "javascript", "typescript" -> HighlightLanguage.JS_TS
    "json", "jsonc" -> HighlightLanguage.JSON
    "toml", "yaml", "yml", "ini", "conf", "properties" -> HighlightLanguage.TOML_YAML
    "sh", "bash", "zsh", "shell", "fish" -> HighlightLanguage.SHELL
    "html", "htm", "xml", "svg", "xhtml" -> HighlightLanguage.HTML_XML
    "css", "scss", "less" -> HighlightLanguage.CSS
    "sql", "sqlite", "postgres" -> HighlightLanguage.SQL
    "go", "golang" -> HighlightLanguage.GO
    "c", "h", "cc", "cpp", "cxx", "hpp", "cs", "csharp", "java", "swift", "dart" -> HighlightLanguage.C_LIKE
    else -> null
}

private val RUST_KEYWORDS = setOf(
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
    "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod",
    "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
    "trait", "true", "type", "unsafe", "use", "where", "while",
)

private val KOTLIN_KEYWORDS = setOf(
    "abstract", "actual", "annotation", "as", "break", "by", "catch", "class", "companion",
    "const", "constructor", "continue", "crossinline", "data", "do", "else", "enum", "expect",
    "external", "false", "final", "finally", "for", "fun", "if", "import", "in", "infix",
    "init", "inline", "inner", "interface", "internal", "is", "lateinit", "noinline", "null",
    "object", "open", "operator", "out", "override", "package", "private", "protected",
    "public", "reified", "return", "sealed", "super", "suspend", "tailrec", "this", "throw",
    "true", "try", "typealias", "val", "var", "vararg", "when", "where", "while",
)

private val PYTHON_KEYWORDS = setOf(
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
    "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
    "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise",
    "return", "try", "while", "with", "yield",
)

private val JS_TS_KEYWORDS = setOf(
    "as", "async", "await", "break", "case", "catch", "class", "const", "continue",
    "debugger", "default", "delete", "do", "else", "enum", "export", "extends", "false",
    "finally", "for", "from", "function", "if", "implements", "import", "in", "instanceof",
    "interface", "let", "new", "null", "of", "package", "private", "protected", "public",
    "readonly", "return", "static", "super", "switch", "this", "throw", "true", "try",
    "type", "typeof", "undefined", "var", "void", "while", "yield",
)

private val GO_KEYWORDS = setOf(
    "break", "case", "chan", "const", "continue", "default", "defer", "else", "fallthrough",
    "false", "for", "func", "go", "goto", "if", "import", "interface", "map", "nil",
    "package", "range", "return", "select", "struct", "switch", "true", "type", "var",
)

private val C_LIKE_KEYWORDS = setOf(
    "abstract", "async", "await", "bool", "break", "case", "catch", "char", "class", "const",
    "continue", "default", "do", "double", "else", "enum", "explicit", "export", "extends",
    "extern", "false", "final", "finally", "float", "for", "if", "implements", "import",
    "in", "int", "interface", "long", "namespace", "new", "null", "nullptr", "override",
    "package", "private", "protected", "public", "readonly", "record", "return", "sealed",
    "short", "signed", "sizeof", "static", "string", "struct", "super", "switch", "template",
    "this", "throw", "true", "try", "typedef", "typename", "unsigned", "using", "var",
    "virtual", "void", "volatile", "while",
)

private val SHELL_KEYWORDS = setOf(
    "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function", "if",
    "in", "local", "readonly", "return", "set", "then", "unset", "until", "while",
)

private val SQL_KEYWORDS = setOf(
    "add", "all", "alter", "and", "as", "asc", "between", "by", "case", "create", "delete",
    "desc", "distinct", "drop", "else", "end", "exists", "from", "group", "having", "if",
    "in", "index", "inner", "insert", "into", "is", "join", "left", "like", "limit", "match",
    "not", "null", "on", "or", "order", "outer", "primary", "replace", "right", "select",
    "set", "table", "then", "union", "unique", "update", "using", "values", "virtual",
    "when", "where", "with",
)

private fun keywordsFor(lang: HighlightLanguage): Set<String> = when (lang) {
    HighlightLanguage.RUST -> RUST_KEYWORDS
    HighlightLanguage.KOTLIN -> KOTLIN_KEYWORDS
    HighlightLanguage.PYTHON -> PYTHON_KEYWORDS
    HighlightLanguage.JS_TS -> JS_TS_KEYWORDS
    HighlightLanguage.GO -> GO_KEYWORDS
    HighlightLanguage.C_LIKE -> C_LIKE_KEYWORDS
    HighlightLanguage.SHELL -> SHELL_KEYWORDS
    HighlightLanguage.SQL -> SQL_KEYWORDS
    else -> emptySet()
}

internal fun highlightCodeLine(
    line: String,
    language: HighlightLanguage,
    isDark: Boolean = true,
    defaultColor: Color? = null,
): AnnotatedString = buildAnnotatedString {
    if (line.isEmpty()) return@buildAnnotatedString
    val palette = SyntaxPalette.forTheme(isDark)
    val baseColor = defaultColor ?: palette.defaultText
    if (language == HighlightLanguage.PLAIN) {
        withStyle(SpanStyle(color = baseColor)) { append(line) }
        return@buildAnnotatedString
    }

    // Style leading `123: ` line-number prefixes emitted by `read_file` tools cleanly in muted color,
    // then syntax-highlight the actual source code that follows.
    var codeStart = 0
    if (language != HighlightLanguage.JSON && language != HighlightLanguage.TOML_YAML) {
        val prefixLen = findLineNumberPrefixLength(line)
        if (prefixLen > 0) {
            withStyle(SpanStyle(color = palette.comment)) {
                append(line.substring(0, prefixLen))
            }
            codeStart = prefixLen
        }
    }

    if (language == HighlightLanguage.HTML_XML) {
        highlightXmlLine(line.substring(codeStart), palette, baseColor)
        return@buildAnnotatedString
    }

    val keywords = keywordsFor(language)
    val usesHashComment = language == HighlightLanguage.PYTHON ||
        language == HighlightLanguage.SHELL ||
        language == HighlightLanguage.TOML_YAML
    val usesSlashComment = language != HighlightLanguage.PYTHON &&
        language != HighlightLanguage.SHELL &&
        language != HighlightLanguage.TOML_YAML &&
        language != HighlightLanguage.SQL
    val usesDashComment = language == HighlightLanguage.SQL

    var i = codeStart
    val n = line.length
    while (i < n) {
        val c = line[i]

        // Line comments
        if (usesSlashComment && c == '/' && i + 1 < n && line[i + 1] == '/') {
            withStyle(SpanStyle(color = palette.comment, fontStyle = FontStyle.Italic)) {
                append(line.substring(i))
            }
            return@buildAnnotatedString
        }
        if (usesHashComment && c == '#') {
            withStyle(SpanStyle(color = palette.comment, fontStyle = FontStyle.Italic)) {
                append(line.substring(i))
            }
            return@buildAnnotatedString
        }
        if (usesDashComment && c == '-' && i + 1 < n && line[i + 1] == '-') {
            withStyle(SpanStyle(color = palette.comment, fontStyle = FontStyle.Italic)) {
                append(line.substring(i))
            }
            return@buildAnnotatedString
        }

        // Rust attributes `#[...]` or Kotlin/Python annotations `@Foo`
        if (language == HighlightLanguage.RUST && c == '#' && i + 1 < n && (line[i + 1] == '[' || line[i + 1] == '!')) {
            val end = line.indexOf(']', i).let { if (it >= 0) it + 1 else n }
            withStyle(SpanStyle(color = palette.annotation)) {
                append(line.substring(i, end))
            }
            i = end
            continue
        }
        if (c == '@' && (language == HighlightLanguage.KOTLIN || language == HighlightLanguage.PYTHON || language == HighlightLanguage.JS_TS || language == HighlightLanguage.C_LIKE)) {
            var end = i + 1
            while (end < n && (line[end].isLetterOrDigit() || line[end] == '_')) end++
            if (end > i + 1) {
                withStyle(SpanStyle(color = palette.annotation)) {
                    append(line.substring(i, end))
                }
                i = end
                continue
            }
        }

        // String literals (`"`, `'`, `` ` ``)
        if (c == '"' || c == '`' || (c == '\'' && language != HighlightLanguage.RUST)) {
            val quote = c
            var end = i + 1
            while (end < n) {
                if (line[end] == '\\' && end + 1 < n) {
                    end += 2
                    continue
                }
                if (line[end] == quote) {
                    end++
                    break
                }
                end++
            }
            val token = line.substring(i, end)
            val isJsonKey = language == HighlightLanguage.JSON &&
                nextNonWhitespaceChar(line, end) == ':'
            withStyle(SpanStyle(color = if (isJsonKey) palette.property else palette.string)) {
                append(token)
            }
            i = end
            continue
        }

        // Numbers
        if (c.isDigit() && (i == 0 || !line[i - 1].isLetterOrDigit() && line[i - 1] != '_')) {
            var end = i + 1
            while (end < n && (line[end].isLetterOrDigit() || line[end] == '.' || line[end] == '_')) {
                end++
            }
            withStyle(SpanStyle(color = palette.number)) {
                append(line.substring(i, end))
            }
            i = end
            continue
        }

        // Identifiers, keywords, types, TOML/YAML keys
        if (c.isLetter() || c == '_') {
            var end = i + 1
            while (end < n && (line[end].isLetterOrDigit() || line[end] == '_' || (language == HighlightLanguage.TOML_YAML && line[end] == '-'))) {
                end++
            }
            val word = line.substring(i, end)
            val lookup = if (language == HighlightLanguage.SQL) word.lowercase() else word
            val nextCh = if (language == HighlightLanguage.TOML_YAML) {
                nextNonWhitespaceChar(line, end)
            } else {
                null
            }
            val color = when {
                language == HighlightLanguage.TOML_YAML && (nextCh == '=' || nextCh == ':') ->
                    palette.property
                language == HighlightLanguage.JSON && (word == "true" || word == "false" || word == "null") ->
                    palette.keyword
                lookup in keywords -> palette.keyword
                word.first().isUpperCase() && word.any { it.isLowerCase() } -> palette.typeName
                language == HighlightLanguage.RUST && end < n && line[end] == '!' -> palette.annotation
                else -> baseColor
            }
            val weight = if (lookup in keywords) FontWeight.Medium else FontWeight.Normal
            withStyle(SpanStyle(color = color, fontWeight = weight)) {
                append(word)
            }
            i = end
            continue
        }

        withStyle(SpanStyle(color = baseColor)) { append(c) }
        i++
    }
}

private fun findLineNumberPrefixLength(line: String): Int {
    val n = line.length
    var idx = 0
    while (idx < n && line[idx] == ' ') idx++
    val digitStart = idx
    while (idx < n && line[idx].isDigit()) idx++
    if (idx == digitStart || idx - digitStart > 6) return 0
    if (idx < n && line[idx] == ':') {
        val afterColon = idx + 1
        return if (afterColon < n && line[afterColon] == ' ') afterColon + 1 else afterColon
    }
    return 0
}

private fun AnnotatedString.Builder.highlightXmlLine(
    line: String,
    palette: SyntaxPalette,
    defaultColor: Color,
) {
    var i = 0
    val n = line.length
    while (i < n) {
        if (line[i] == '<') {
            val end = line.indexOf('>', i).let { if (it >= 0) it + 1 else n }
            val tag = line.substring(i, end)
            if (tag.startsWith("<!--")) {
                withStyle(SpanStyle(color = palette.comment, fontStyle = FontStyle.Italic)) {
                    append(tag)
                }
            } else {
                var j = 0
                while (j < tag.length) {
                    val ch = tag[j]
                    if (ch == '"' || ch == '\'') {
                        val close = tag.indexOf(ch, j + 1).let { if (it >= 0) it + 1 else tag.length }
                        withStyle(SpanStyle(color = palette.string)) { append(tag.substring(j, close)) }
                        j = close.coerceAtLeast(j + 1)
                    } else if ((j == 1 || (j == 2 && tag[1] == '/')) && (ch.isLetter() || ch == '_')) {
                        var k = j + 1
                        while (k < tag.length && (tag[k].isLetterOrDigit() || tag[k] == '-' || tag[k] == ':' || tag[k] == '_')) k++
                        withStyle(SpanStyle(color = palette.property)) { append(tag.substring(j, k)) }
                        j = k
                    } else {
                        withStyle(SpanStyle(color = palette.annotation)) { append(ch) }
                        j++
                    }
                }
            }
            i = end
        } else {
            val next = line.indexOf('<', i).let { if (it >= 0) it else n }
            withStyle(SpanStyle(color = defaultColor)) { append(line.substring(i, next)) }
            i = next
        }
    }
}

internal fun highlightCodeBlock(
    code: String,
    language: HighlightLanguage,
    isDark: Boolean = true,
): AnnotatedString = buildAnnotatedString {
    val lines = code.lines()
    lines.forEachIndexed { idx, line ->
        append(highlightCodeLine(line, language, isDark = isDark))
        if (idx < lines.lastIndex) append('\n')
    }
}
