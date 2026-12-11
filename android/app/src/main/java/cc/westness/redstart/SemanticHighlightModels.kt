package cc.westness.redstart

import androidx.compose.ui.graphics.Color
import org.json.JSONObject
import uniffi.redstart_core.coreParseSemanticHighlightJson

internal object SemanticTokenKind {
    const val PLAIN = 0
    const val KEYWORD = 1
    const val TYPE = 2
    const val STRING = 3
    const val COMMENT = 4
    const val NUMBER = 5
    const val ANNOTATION = 6
    const val PROPERTY = 7
    const val FUNCTION = 8
    const val OPERATOR = 9
    const val DIFF_ADD = 10
    const val DIFF_DEL = 11
    const val DIFF_HUNK = 12
    const val DIFF_META = 13
}

data class SemanticSpan(
    val start: Int,
    val length: Int,
    val kind: Int,
)

data class IntralineRange(
    val start: Int,
    val length: Int,
)

internal object SemanticFoldKind {
    const val REGION = 0
    const val COMMENT = 1
    const val IMPORTS = 2
    const val HUNK = 3
}

data class FoldRangeUi(
    val start: Int,
    val end: Int,
    val kind: Int = SemanticFoldKind.REGION,
)

data class SemanticHighlightUi(
    val language: String,
    val lines: List<List<SemanticSpan>>,
    val intraline: List<List<IntralineRange>> = emptyList(),
    val folds: List<FoldRangeUi> = emptyList(),
)

internal data class SyntaxPalette(
    val defaultText: Color,
    val keyword: Color,
    val typeName: Color,
    val string: Color,
    val comment: Color,
    val number: Color,
    val annotation: Color,
    val property: Color,
    val function: Color,
    val operator: Color,
    val diffAdd: Color,
    val diffDel: Color,
    val diffHunk: Color,
    val diffMeta: Color,
) {
    companion object {
        val Dark = SyntaxPalette(
            defaultText = Color(0xFFE2E8F0),
            keyword = Color(0xFFFF7B72),
            typeName = Color(0xFFFFA657),
            string = Color(0xFFA5D6FF),
            comment = Color(0xFF7D8590),
            number = Color(0xFF79C0FF),
            annotation = Color(0xFFD2A8FF),
            property = Color(0xFF7EE787),
            function = Color(0xFFD2A8FF),
            operator = Color(0xFFFF7B72),
            diffAdd = Color(0xFF86EFAC),
            diffDel = Color(0xFFFCA5A5),
            diffHunk = Color(0xFF93C5FD),
            diffMeta = Color(0xFF94A3B8),
        )

        val Light = SyntaxPalette(
            defaultText = Color(0xFF24292F),
            keyword = Color(0xFFCF222E),
            typeName = Color(0xFF953800),
            string = Color(0xFF0A3069),
            comment = Color(0xFF6E7781),
            number = Color(0xFF0550AE),
            annotation = Color(0xFF8250DF),
            property = Color(0xFF116329),
            function = Color(0xFF8250DF),
            operator = Color(0xFFCF222E),
            diffAdd = Color(0xFF1A7F37),
            diffDel = Color(0xFFCF222E),
            diffHunk = Color(0xFF0969DA),
            diffMeta = Color(0xFF57606A),
        )

        fun forTheme(isDark: Boolean): SyntaxPalette = if (isDark) Dark else Light
    }
}

internal fun parseSemanticHighlightJson(obj: JSONObject?): SemanticHighlightUi? {
    if (obj == null) return null
    return coreParseSemanticHighlightJson(obj.toString())?.toUi()
}
