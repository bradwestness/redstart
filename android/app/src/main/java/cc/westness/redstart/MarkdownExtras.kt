package cc.westness.redstart

import android.content.ContentValues
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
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
    val annotated = remember(text, codeBg, primaryColor, workspaceFileHandler, context) {
        renderInlineMarkdown(
            text = text,
            codeBg = codeBg,
            primaryColor = primaryColor,
            onWorkspaceFile = workspaceFileHandler,
        ) { safeUrl ->
            runCatching {
                context.startActivity(
                    android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(safeUrl)),
                )
            }
        }
    }
    val displayText = if (caretAlpha > 0f) annotated.withStreamingCaret(primaryColor, caretAlpha) else annotated

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(IntrinsicSize.Min)
            .background(style.accent.copy(alpha = if (isDark) 0.11f else 0.08f), RoundedCornerShape(8.dp)),
    ) {
        Box(
            modifier = Modifier
                .width(3.dp)
                .fillMaxHeight()
                .background(style.accent, RoundedCornerShape(topStart = 8.dp, bottomStart = 8.dp)),
        )
        Column(
            modifier = Modifier
                .weight(1f)
                .padding(horizontal = 10.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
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
            if (text.isNotBlank()) {
                Text(
                    text = displayText,
                    style = MaterialTheme.typography.bodyMedium,
                )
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

private fun findInlineMathClosingDollar(line: String, start: Int): Int {
    if (start + 2 >= line.length || line[start + 1] == '$' || line[start + 1].isWhitespace()) return -1
    var end = start + 1
    while (end < line.length) {
        if (line[end] == '$' && line[end - 1] != '\\') break
        end++
    }
    val validEnd = end < line.length && end > start + 1 && !line[end - 1].isWhitespace()
    val followedByDigit = line.getOrNull(end + 1)?.isDigit() == true
    return if (validEnd && !followedByDigit) end else -1
}

internal fun AnnotatedString.Builder.tryAppendInlineMath(line: String, start: Int): Int {
    val end = findInlineMathClosingDollar(line, start)
    val expr = if (end > start) line.substring(start + 1, end).trim() else ""
    if (expr.isEmpty() || CURRENCY_ONLY_REGEX.matches(expr)) {
        append('$')
        return start + 1
    }
    withStyle(SpanStyle(fontFamily = FontFamily.Serif, fontStyle = FontStyle.Italic)) {
        appendInlineLatex(expr)
    }
    return end + 1
}

internal fun saveSvgBitmapAsPng(
    context: Context,
    source: Bitmap,
    kind: String,
    isDark: Boolean,
): Boolean {
    val pad = 24
    val out = Bitmap.createBitmap(source.width + pad * 2, source.height + pad * 2, Bitmap.Config.ARGB_8888)
    return try {
        val canvas = Canvas(out)
        canvas.drawColor(if (isDark) android.graphics.Color.rgb(11, 18, 32) else android.graphics.Color.WHITE)
        canvas.drawBitmap(source, pad.toFloat(), pad.toFloat(), null)
        val cleanKind = kind.lowercase().filter { it in 'a'..'z' }.ifEmpty { "diagram" }
        val fileName = "redstart-$cleanKind-${System.currentTimeMillis()}.png"
        writePngToPictures(context, out, fileName)
    } catch (_: Throwable) {
        false
    } finally {
        out.recycle()
    }
}

private fun writePngToPictures(context: Context, bitmap: Bitmap, fileName: String): Boolean {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        val resolver = context.contentResolver
        val values = ContentValues().apply {
            put(MediaStore.Images.Media.DISPLAY_NAME, fileName)
            put(MediaStore.Images.Media.MIME_TYPE, "image/png")
            put(MediaStore.Images.Media.RELATIVE_PATH, "${Environment.DIRECTORY_PICTURES}/Redstart")
            put(MediaStore.Images.Media.IS_PENDING, 1)
        }
        val uri = resolver.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values) ?: return false
        val ok = resolver.openOutputStream(uri)?.use { stream ->
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, stream)
        } == true
        if (ok) {
            values.clear()
            values.put(MediaStore.Images.Media.IS_PENDING, 0)
            resolver.update(uri, values, null, null)
        } else {
            resolver.delete(uri, null, null)
        }
        return ok
    }
    @Suppress("DEPRECATION")
    val dir = java.io.File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_PICTURES), "Redstart")
    dir.mkdirs()
    val target = java.io.File(dir, fileName)
    return target.outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
}
