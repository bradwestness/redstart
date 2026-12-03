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

    // Infer language from unified diff file headers (e.g. `--- crates/foo/src/main.rs`)
    val headerPath = code.lineSequence()
        .take(6)
        .firstOrNull { it.startsWith("+++ ") || it.startsWith("--- ") }
        ?.substring(4)
        ?.trim()
        ?.substringBefore('\t')
        ?.substringBefore(' ')
        ?.removePrefix("a/")
        ?.removePrefix("b/")
    if (!headerPath.isNullOrBlank()) {
        val ext = headerPath.substringAfterLast('.', "").lowercase()
        languageFromToken(ext)?.let { return it }
    }
    return HighlightLanguage.PLAIN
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

    if (language == HighlightLanguage.HTML_XML) {
        highlightXmlLine(line, palette, baseColor)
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

    var i = 0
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
                line.substring(end).trimStart().startsWith(":")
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
            val restTrimmed = line.substring(end).trimStart()
            val color = when {
                language == HighlightLanguage.TOML_YAML && (restTrimmed.startsWith("=") || restTrimmed.startsWith(":")) ->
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
