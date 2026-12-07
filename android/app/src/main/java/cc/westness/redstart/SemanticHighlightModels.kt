package cc.westness.redstart

import androidx.compose.ui.graphics.Color
import org.json.JSONArray
import org.json.JSONObject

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

private const val MAX_PARSED_LINES = 6_000
private const val MAX_PARSED_SPANS_PER_LINE = 256
private const val MAX_PARSED_FOLDS = 2_048

internal fun parseSemanticHighlightJson(obj: JSONObject?): SemanticHighlightUi? {
    val linesArr = obj?.optJSONArray("lines") ?: return null
    val lineCount = linesArr.length().coerceAtMost(MAX_PARSED_LINES)
    val lines = List(lineCount) { idx -> parseSemanticSpanRow(linesArr.optJSONArray(idx)) }
    val intraArr = obj.optJSONArray("intraline")
    val intraline = if (intraArr != null && intraArr.length() > 0) {
        val intraCount = intraArr.length().coerceAtMost(MAX_PARSED_LINES)
        List(intraCount) { idx -> parseIntralineRow(intraArr.optJSONArray(idx)) }
    } else {
        emptyList()
    }
    val folds = parseFoldRangesArray(obj.optJSONArray("folds"))
    return SemanticHighlightUi(
        language = obj.optString("language", ""),
        lines = lines,
        intraline = intraline,
        folds = folds,
    )
}

private fun parseFoldRangesArray(arr: JSONArray?): List<FoldRangeUi> {
    if (arr == null || arr.length() == 0) return emptyList()
    val count = arr.length().coerceAtMost(MAX_PARSED_FOLDS)
    val out = ArrayList<FoldRangeUi>(count)
    for (i in 0 until count) {
        val tuple = arr.optJSONArray(i) ?: continue
        if (tuple.length() < 2) continue
        val start = tuple.optInt(0, -1)
        val end = tuple.optInt(1, -1)
        val kind = if (tuple.length() >= 3) tuple.optInt(2, SemanticFoldKind.REGION) else SemanticFoldKind.REGION
        if (start >= 0 && end > start) {
            out.add(FoldRangeUi(start, end, kind))
        }
    }
    return out
}

private fun parseIntralineRow(rowArr: JSONArray?): List<IntralineRange> {
    if (rowArr == null || rowArr.length() == 0) return emptyList()
    val rangeCount = rowArr.length().coerceAtMost(MAX_PARSED_SPANS_PER_LINE)
    val ranges = ArrayList<IntralineRange>(rangeCount)
    for (j in 0 until rangeCount) {
        val tuple = rowArr.optJSONArray(j) ?: continue
        if (tuple.length() < 2) continue
        val start = tuple.optInt(0, -1)
        val len = tuple.optInt(1, 0)
        if (start >= 0 && len > 0) {
            ranges.add(IntralineRange(start, len))
        }
    }
    return ranges
}

private fun parseSemanticSpanRow(rowArr: JSONArray?): List<SemanticSpan> {
    if (rowArr == null || rowArr.length() == 0) return emptyList()
    val spanCount = rowArr.length().coerceAtMost(MAX_PARSED_SPANS_PER_LINE)
    val spans = ArrayList<SemanticSpan>(spanCount)
    for (j in 0 until spanCount) {
        val tuple = rowArr.optJSONArray(j) ?: continue
        if (tuple.length() < 3) continue
        val start = tuple.optInt(0, -1)
        val len = tuple.optInt(1, 0)
        val kind = tuple.optInt(2, SemanticTokenKind.PLAIN)
        if (start >= 0 && len > 0 && kind != SemanticTokenKind.PLAIN) {
            spans.add(SemanticSpan(start, len, kind))
        }
    }
    return spans
}
