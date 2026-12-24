package cc.westness.redstart

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Lightbulb
import androidx.compose.material.icons.outlined.PriorityHigh
import androidx.compose.material.icons.outlined.Warning
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.BaselineShift
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import cc.westness.redstart.ui.theme.LocalChatTypography

private data class CalloutStyle(
    val label: String,
    val icon: ImageVector,
    val accent: Color,
)

private fun calloutStyleFor(kind: CalloutKind, isDark: Boolean): CalloutStyle = when (kind) {
    CalloutKind.NOTE -> CalloutStyle(
        label = "Note",
        icon = Icons.Outlined.Info,
        accent = if (isDark) Color(0xFF60A5FA) else Color(0xFF2563EB),
    )
    CalloutKind.TIP -> CalloutStyle(
        label = "Tip",
        icon = Icons.Outlined.Lightbulb,
        accent = if (isDark) Color(0xFF4ADE80) else Color(0xFF16A34A),
    )
    CalloutKind.IMPORTANT -> CalloutStyle(
        label = "Important",
        icon = Icons.Outlined.PriorityHigh,
        accent = if (isDark) Color(0xFFC084FC) else Color(0xFF9333EA),
    )
    CalloutKind.WARNING -> CalloutStyle(
        label = "Warning",
        icon = Icons.Outlined.Warning,
        accent = if (isDark) Color(0xFFFBBF24) else Color(0xFFD97706),
    )
    CalloutKind.CAUTION -> CalloutStyle(
        label = "Caution",
        icon = Icons.Outlined.ErrorOutline,
        accent = if (isDark) Color(0xFFF87171) else Color(0xFFDC2626),
    )
}

@Composable
internal fun MarkdownCalloutCard(
    kind: CalloutKind,
    text: String,
    codeBg: Color,
    primaryColor: Color,
    caretAlpha: Float = 0f,
) {
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val style = calloutStyleFor(kind, isDark)
    val context = LocalContext.current
    val workspaceFileHandler = LocalWorkspaceFileHandler.current
    val openUrl: (String) -> Unit = remember(context) {
        { safeUrl ->
            runCatching {
                context.startActivity(
                    android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(safeUrl)),
                )
            }
        }
    }
    val segments = remember(text) { splitMultilineWithInlineImages(text) }
    val lastTextIdx = remember(segments) { segments.indexOfLast { it is MdBlock.TextBlock } }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(8.dp))
            .background(style.accent.copy(alpha = if (isDark) 0.11f else 0.08f))
            .drawBehind {
                drawRect(color = style.accent, topLeft = Offset.Zero, size = Size(3.dp.toPx(), size.height))
            }
            .padding(start = 13.dp, end = 10.dp, top = 8.dp, bottom = 8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(
                imageVector = style.icon,
                contentDescription = null,
                tint = style.accent,
                modifier = Modifier.size(16.dp),
            )
            Text(
                text = style.label,
                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                color = style.accent,
            )
        }
        val chatTypography = LocalChatTypography.current
        segments.forEachIndexed { idx, seg ->
            when (seg) {
                is MdBlock.ImageBlock -> MarkdownImageCard(alt = seg.alt, url = seg.url)
                is MdBlock.TextBlock -> {
                    val annotated = remember(seg.text, codeBg, primaryColor, workspaceFileHandler, openUrl, chatTypography.codeFontFamily) {
                        renderInlineMarkdown(
                            text = seg.text,
                            codeBg = codeBg,
                            primaryColor = primaryColor,
                            onWorkspaceFile = workspaceFileHandler,
                            onOpenUrl = openUrl,
                            codeFontFamily = chatTypography.codeFontFamily,
                        )
                    }
                    val displayText = if (caretAlpha > 0f && idx == lastTextIdx) {
                        annotated.withStreamingCaret(primaryColor, caretAlpha)
                    } else {
                        annotated
                    }
                    Text(
                        text = displayText,
                        style = chatTypography.bodyStyle,
                    )
                }
                else -> Unit
            }
        }
    }
}

private val INLINE_LATEX_SYMBOLS = mapOf(
    "alpha" to "α", "beta" to "β", "gamma" to "γ", "delta" to "δ", "epsilon" to "ε",
    "varepsilon" to "ε", "zeta" to "ζ", "eta" to "η", "theta" to "θ", "iota" to "ι",
    "kappa" to "κ", "lambda" to "λ", "mu" to "μ", "nu" to "ν", "xi" to "ξ", "pi" to "π",
    "rho" to "ρ", "sigma" to "σ", "tau" to "τ", "upsilon" to "υ", "phi" to "φ", "varphi" to "φ",
    "chi" to "χ", "psi" to "ψ", "omega" to "ω",
    "Gamma" to "Γ", "Delta" to "Δ", "Theta" to "Θ", "Lambda" to "Λ", "Xi" to "Ξ",
    "Pi" to "Π", "Sigma" to "Σ", "Phi" to "Φ", "Psi" to "Ψ", "Omega" to "Ω",
    "infty" to "∞", "pm" to "±", "mp" to "∓", "times" to "×", "cdot" to "·", "div" to "÷",
    "le" to "≤", "leq" to "≤", "ge" to "≥", "geq" to "≥", "ne" to "≠", "neq" to "≠",
    "approx" to "≈", "equiv" to "≡", "sim" to "∼", "propto" to "∝",
    "in" to "∈", "notin" to "∉", "subset" to "⊂", "subseteq" to "⊆", "cup" to "∪", "cap" to "∩",
    "to" to "→", "rightarrow" to "→", "leftarrow" to "←", "leftrightarrow" to "↔",
    "Rightarrow" to "⇒", "forall" to "∀", "exists" to "∃", "partial" to "∂", "nabla" to "∇",
    "sum" to "∑", "prod" to "∏", "int" to "∫", "dots" to "…", "ldots" to "…", "cdots" to "⋯",
)

private val INLINE_LATEX_BB = mapOf(
    'R' to "ℝ", 'N' to "ℕ", 'Z' to "ℤ", 'Q' to "ℚ", 'C' to "ℂ", 'E' to "𝔼", 'P' to "ℙ",
)

private val CURRENCY_ONLY_REGEX = Regex("""^\d[\d,.]*[kKmMbB]?$""")

private fun readBracedGroup(src: String, start: Int): Pair<String, Int> {
    var depth = 0
    var j = start
    while (j < src.length) {
        if (src[j] == '\\' && j + 1 < src.length) {
            j += 2
            continue
        }
        if (src[j] == '{') depth++
        else if (src[j] == '}' && --depth == 0) return src.substring(start + 1, j) to (j + 1)
        j++
    }
    return src.substring(start + 1) to src.length
}

private fun isAsciiAlpha(ch: Char): Boolean = ch in 'A'..'Z' || ch in 'a'..'z'

private fun readLatexGroup(src: String, start: Int): Pair<String, Int> {
    var idx = start
    while (idx < src.length && src[idx] == ' ') idx++
    if (idx >= src.length) return "" to idx
    if (src[idx] == '{') return readBracedGroup(src, idx)
    if (src[idx] != '\\') return src[idx].toString() to (idx + 1)
    var j = idx + 1
    while (j < src.length && isAsciiAlpha(src[j])) j++
    if (j == idx + 1 && j < src.length) j++
    return src.substring(idx, j) to j
}

private fun AnnotatedString.Builder.appendLatexNamedCmd(
    cmd: String,
    src: String,
    argStart: Int,
    depth: Int,
): Int = when (cmd) {
    "left", "right" -> argStart
    "quad", "qquad" -> {
        append("  ")
        argStart
    }
    "frac", "dfrac", "tfrac" -> {
        val (num, n1) = readLatexGroup(src, argStart)
        val (den, n2) = readLatexGroup(src, n1)
        append("(")
        appendInlineLatex(num, depth + 1)
        append(")/(")
        appendInlineLatex(den, depth + 1)
        append(")")
        n2
    }
    "sqrt" -> {
        var nextStart = argStart
        if (nextStart < src.length && src[nextStart] == '[') {
            val endB = src.indexOf(']', nextStart + 1)
            if (endB != -1) nextStart = endB + 1
        }
        val (arg, n1) = readLatexGroup(src, nextStart)
        append("√(")
        appendInlineLatex(arg, depth + 1)
        append(")")
        n1
    }
    "mathbb" -> {
        val (arg, n1) = readLatexGroup(src, argStart)
        arg.forEach { c -> append(INLINE_LATEX_BB[c] ?: c.toString()) }
        n1
    }
    "text", "mathrm", "operatorname" -> {
        val (arg, n1) = readLatexGroup(src, argStart)
        withStyle(SpanStyle(fontStyle = FontStyle.Normal)) { append(arg) }
        n1
    }
    "mathbf", "boldsymbol" -> {
        val (arg, n1) = readLatexGroup(src, argStart)
        withStyle(SpanStyle(fontWeight = FontWeight.Bold)) { appendInlineLatex(arg, depth + 1) }
        n1
    }
    else -> {
        append(INLINE_LATEX_SYMBOLS[cmd] ?: cmd)
        argStart
    }
}

private fun AnnotatedString.Builder.appendLatexCommand(src: String, start: Int, depth: Int): Int {
    var j = start + 1
    while (j < src.length && isAsciiAlpha(src[j])) j++
    if (j == start + 1) {
        val esc = src.getOrNull(j)
        append(if (esc == ',' || esc == ';' || esc == ':') "\u2009" else esc?.toString().orEmpty())
        return (j + 1).coerceAtMost(src.length)
    }
    return appendLatexNamedCmd(src.substring(start + 1, j), src, j, depth)
}

private fun AnnotatedString.Builder.appendInlineLatex(src: String, depth: Int = 0) {
    if (depth > 6) {
        append(src)
        return
    }
    var i = 0
    while (i < src.length) {
        val ch = src[i]
        i = when {
            ch == '\\' -> appendLatexCommand(src, i, depth)
            ch == '^' || ch == '_' -> {
                val (arg, next) = readLatexGroup(src, i + 1)
                val shift = if (ch == '^') BaselineShift.Superscript else BaselineShift.Subscript
                withStyle(SpanStyle(baselineShift = shift, fontSize = 11.sp)) {
                    appendInlineLatex(arg, depth + 1)
                }
                next
            }
            ch == '{' || ch == '}' -> i + 1
            ch == '-' -> {
                append('−')
                i + 1
            }
            else -> {
                append(ch)
                i + 1
            }
        }
    }
}

internal data class InlineMathScanResult(
    val nextIndex: Int,
    val reachedEnd: Int = -1,
)

private fun skipAtomicInlineInMath(
    line: String,
    idx: Int,
    cache: InlineLinkScanCache,
    allowLinks: Boolean,
): Int = when (line[idx]) {
    '`' -> findInlineCodeSpanEnd(line, idx)
    '[' -> if (allowLinks) findMarkdownLinkEnd(line, idx, cache) else -1
    '<' -> parseAngleAutoLinkUrl(line, idx)?.endExclusive ?: -1
    'h', 'H' -> parseBareHttpUrl(line, idx, cache)?.endExclusive ?: -1
    else -> -1
}

private fun hasValidInlineMathOpen(line: String, start: Int): Boolean =
    start + 2 < line.length && line[start + 1] != '$' && !line[start + 1].isWhitespace()

private fun isValidInlineMathClose(line: String, start: Int, end: Int): Boolean {
    val validEnd = end > start + 1 && !line[end - 1].isWhitespace()
    val followedByDigit = line.getOrNull(end + 1)?.isDigit() == true
    return validEnd && !followedByDigit
}

private fun isMathScanStopChar(line: String, index: Int): Boolean =
    line[index] == '\n' || (line[index] == '$' && line[index - 1] != '\\')

private fun scanMathStopIndex(
    line: String,
    start: Int,
    cache: InlineLinkScanCache,
    allowLinks: Boolean,
): Int {
    var end = start + 1
    var visited: MutableList<Int>? = null
    while (end < line.length) {
        val cachedStop = cache.mathNextStop[end]
        if (cachedStop != null) {
            end = cachedStop
            break
        }
        if (isMathScanStopChar(line, end)) break
        val skipEnd = skipAtomicInlineInMath(line, end, cache, allowLinks)
        if (skipEnd > end) {
            val nl = line.indexOf('\n', end)
            if (nl != -1 && nl < skipEnd) {
                end = nl
                break
            }
            val list = visited ?: mutableListOf(start + 1).also { visited = it }
            list.add(end)
            list.add(skipEnd)
            end = skipEnd
            continue
        }
        end++
    }
    visited?.forEach { pos -> cache.mathNextStop[pos] = end }
    return end
}

private fun findInlineMathClosingDollar(
    line: String,
    start: Int,
    cache: InlineLinkScanCache,
    allowLinks: Boolean,
): Pair<Int, Int> {
    if (!hasValidInlineMathOpen(line, start)) return -1 to -1
    val end = scanMathStopIndex(line, start, cache, allowLinks)
    if (end >= line.length) return -1 to line.length
    if (line[end] == '\n') return -1 to end
    return if (isValidInlineMathClose(line, start, end)) (end to -1) else (-1 to -1)
}

internal fun AnnotatedString.Builder.tryAppendInlineMath(
    line: String,
    start: Int,
    cache: InlineLinkScanCache = InlineLinkScanCache(),
    allowLinks: Boolean = true,
): InlineMathScanResult {
    val (end, reachedEnd) = findInlineMathClosingDollar(line, start, cache, allowLinks)
    val expr = if (end > start) line.substring(start + 1, end).trim() else ""
    if (expr.isEmpty() || CURRENCY_ONLY_REGEX.matches(expr)) {
        append('$')
        return InlineMathScanResult(nextIndex = start + 1, reachedEnd = reachedEnd)
    }
    withStyle(SpanStyle(fontFamily = FontFamily.Serif, fontStyle = FontStyle.Italic)) {
        appendInlineLatex(expr)
    }
    return InlineMathScanResult(nextIndex = end + 1)
}
