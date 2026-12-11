package cc.westness.redstart

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay

internal data class CodeCardColors(
    val cardBg: Color,
    val headerBg: Color,
    val borderColor: Color,
    val mutedColor: Color,
    val subtleColor: Color,
    val addedFg: Color,
    val removedFg: Color,
    val hunkFg: Color,
    val addedBg: Color,
    val removedBg: Color,
    val addedIntraBg: Color,
    val removedIntraBg: Color,
    val hunkBg: Color,
    val addedCodeDefault: Color,
    val removedCodeDefault: Color,
)

internal fun codeCardColorsFor(isDark: Boolean): CodeCardColors = if (isDark) {
    CodeCardColors(
        cardBg = Color(0xFF0B1220),
        headerBg = Color(0xFF111B2E),
        borderColor = Color(0xFF1E293B),
        mutedColor = Color(0xFF94A3B8),
        subtleColor = Color(0xFF64748B),
        addedFg = Color(0xFF4ADE80),
        removedFg = Color(0xFFF87171),
        hunkFg = Color(0xFF60A5FA),
        addedBg = Color(0x2622C55E),
        removedBg = Color(0x26EF4444),
        addedIntraBg = Color(0x6B2EA043),
        removedIntraBg = Color(0x6BF85149),
        hunkBg = Color(0x243B82F6),
        addedCodeDefault = Color(0xFFD1FAE5),
        removedCodeDefault = Color(0xFFFEE2E2),
    )
} else {
    CodeCardColors(
        cardBg = Color(0xFFF6F8FA),
        headerBg = Color(0xFFEFF2F5),
        borderColor = Color(0xFFD0D7DE),
        mutedColor = Color(0xFF57606A),
        subtleColor = Color(0xFF6E7781),
        addedFg = Color(0xFF1A7F37),
        removedFg = Color(0xFFCF222E),
        hunkFg = Color(0xFF0969DA),
        addedBg = Color(0xFFE6FFEC),
        removedBg = Color(0xFFFFEBE9),
        addedIntraBg = Color(0x613FB950),
        removedIntraBg = Color(0x66FF8182),
        hunkBg = Color(0xFFDDF4FF),
        addedCodeDefault = Color(0xFF24292F),
        removedCodeDefault = Color(0xFF24292F),
    )
}

private fun extractHighlightHints(language: String, syntaxHint: String): Pair<String?, String?> {
    val trimLang = language.trim()
    val trimHint = syntaxHint.trim()
    val langHint = trimLang.takeIf { it.isNotEmpty() && !it.contains(' ') && !it.contains('/') }
    val pathHint = listOf(trimHint, trimLang).firstOrNull { it.contains('.') || it.contains('/') }
    return langHint to pathHint
}

@Composable
private fun rememberCodeCardHighlight(
    code: String,
    language: String,
    syntaxHint: String,
    isDiff: Boolean,
    precomputedHighlight: SemanticHighlightUi?,
    isComplete: Boolean,
): SemanticHighlightUi? {
    if (precomputedHighlight != null) return precomputedHighlight
    val provider = LocalHostHighlightFetcher.current ?: return null
    val (langHint, pathHint) = remember(language, syntaxHint) { extractHighlightHints(language, syntaxHint) }
    val cacheKey = remember(provider.hostKey, code, langHint, pathHint, isDiff) {
        HostHighlightCache.makeKey(provider.hostKey, code, langHint, pathHint, isDiff)
    }
    var fetched by remember(cacheKey) { mutableStateOf(HostHighlightCache.get(cacheKey)) }
    LaunchedEffect(cacheKey, isComplete, provider) {
        if (!isComplete) {
            fetched = null
            return@LaunchedEffect
        }
        val cached = HostHighlightCache.get(cacheKey)
        if (cached != null) {
            fetched = cached
            return@LaunchedEffect
        }
        fetched = HostHighlightCache.getOrFetch(cacheKey) {
            provider.fetch(code, langHint, pathHint, isDiff)
        }
    }
    return fetched
}

@Composable
fun CodeBlockCard(
    language: String,
    code: String,
    modifier: Modifier = Modifier,
    syntaxHint: String = language,
    softWrap: Boolean = false,
    precomputedHighlight: SemanticHighlightUi? = null,
    isComplete: Boolean = true,
    isDiff: Boolean? = null,
) {
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val colors = remember(isDark) { codeCardColorsFor(isDark) }
    val resolvedIsDiff = remember(language, code, isDiff) { isDiff ?: isUnifiedDiff(language, code) }
    val activeHighlight = rememberCodeCardHighlight(
        code = code,
        language = language,
        syntaxHint = syntaxHint,
        isDiff = resolvedIsDiff,
        precomputedHighlight = precomputedHighlight,
        isComplete = isComplete,
    )
    val diffStats = remember(code, resolvedIsDiff) { if (resolvedIsDiff) summarizeDiff(code) else null }
    val lines = remember(code) { code.split('\n').map { it.removeSuffix("\r") } }
    val headerLabel = remember(language, activeHighlight, resolvedIsDiff) {
        resolveCodeCardHeaderLabel(language, activeHighlight, resolvedIsDiff)
    }

    Surface(
        color = colors.cardBg,
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(0.5.dp, colors.borderColor),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column {
            CodeBlockHeaderRow(
                headerLabel = headerLabel,
                code = code,
                lineCount = lines.size,
                diffStats = diffStats,
                colors = colors,
            )
            if (resolvedIsDiff) {
                CodeBlockDiffBody(
                    lines = lines,
                    highlight = activeHighlight,
                    isDark = isDark,
                    colors = colors,
                )
            } else {
                CodeBlockPlainBody(
                    code = code,
                    highlight = activeHighlight,
                    isDark = isDark,
                    softWrap = softWrap,
                )
            }
        }
    }
}

private fun resolveCodeCardHeaderLabel(
    language: String,
    highlight: SemanticHighlightUi?,
    isDiff: Boolean,
): String {
    if (language.isNotBlank()) return language
    val detected = highlight?.language?.takeIf { it.isNotBlank() && it != "Plain Text" && it != "Code" }
    return detected?.lowercase() ?: if (isDiff) "diff" else "code"
}

@Composable
private fun CodeBlockHeaderRow(
    headerLabel: String,
    code: String,
    lineCount: Int,
    diffStats: DiffSummary?,
    colors: CodeCardColors,
) {
    val context = LocalContext.current
    var copied by remember { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(1500)
            copied = false
        }
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.headerBg)
            .padding(start = 10.dp, end = 4.dp, top = 2.dp, bottom = 2.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = headerLabel,
                style = MaterialTheme.typography.labelSmall.copy(
                    fontFamily = FontFamily.Monospace,
                    fontWeight = FontWeight.SemiBold,
                ),
                color = colors.mutedColor,
            )
            if (diffStats != null && (diffStats.added > 0 || diffStats.removed > 0)) {
                Text(
                    text = "+${diffStats.added}",
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = colors.addedFg,
                )
                Text(
                    text = "-${diffStats.removed}",
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = colors.removedFg,
                )
            } else if (lineCount > 1) {
                Text(
                    text = "$lineCount lines",
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = colors.subtleColor,
                )
            }
        }
        IconButton(
            onClick = {
                val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                cm?.setPrimaryClip(ClipData.newPlainText("code", code))
                copied = true
            },
            modifier = Modifier.size(30.dp),
        ) {
            Icon(
                imageVector = if (copied) Icons.Default.Check else Icons.Default.ContentCopy,
                contentDescription = if (copied) "Copied code" else "Copy code",
                tint = if (copied) colors.addedFg else colors.mutedColor,
                modifier = Modifier.size(16.dp),
            )
        }
    }
}

internal fun buildHighlightedDiffLine(
    line: String,
    role: DiffLineRole,
    spans: List<SemanticSpan>?,
    isDark: Boolean,
    colors: CodeCardColors,
    intraline: List<IntralineRange>? = null,
): Pair<Color, AnnotatedString> {
    val bg = when (role) {
        DiffLineRole.ADD -> colors.addedBg
        DiffLineRole.DEL -> colors.removedBg
        DiffLineRole.HUNK -> colors.hunkBg
        DiffLineRole.FILE_HEADER, DiffLineRole.CONTEXT -> Color.Transparent
    }
    val text = buildAnnotatedString {
        when (role) {
            DiffLineRole.HUNK -> withStyle(SpanStyle(color = colors.hunkFg)) { append(line) }
            DiffLineRole.FILE_HEADER -> withStyle(SpanStyle(color = colors.mutedColor, fontWeight = FontWeight.Medium)) {
                append(line)
            }
            DiffLineRole.ADD -> {
                withStyle(SpanStyle(color = colors.addedFg, fontWeight = FontWeight.Bold)) { append("+") }
                append(
                    applySemanticHighlightLine(
                        line.drop(1), spans, isDark, colors.addedCodeDefault, 1, intraline, colors.addedIntraBg,
                    ),
                )
            }
            DiffLineRole.DEL -> {
                withStyle(SpanStyle(color = colors.removedFg, fontWeight = FontWeight.Bold)) { append("-") }
                append(
                    applySemanticHighlightLine(
                        line.drop(1), spans, isDark, colors.removedCodeDefault, 1, intraline, colors.removedIntraBg,
                    ),
                )
            }
            DiffLineRole.CONTEXT -> append(applySemanticHighlightLine(line.ifEmpty { " " }, spans, isDark))
        }
    }
    return bg to text
}

@Composable
private fun CodeBlockDiffBody(
    lines: List<String>,
    highlight: SemanticHighlightUi?,
    isDark: Boolean,
    colors: CodeCardColors,
) {
    var showAllDiffLines by remember(lines) { mutableStateOf(false) }
    val roles = remember(lines) { classifyDiffLines(lines) }
    val visibleLines = if (showAllDiffLines || lines.size <= 250) lines else lines.take(250)
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(vertical = 6.dp),
    ) {
        visibleLines.forEachIndexed { lineIdx, line ->
            val lineSpans = highlight?.lines?.getOrNull(lineIdx)
            val lineIntraline = highlight?.intraline?.getOrNull(lineIdx)
            val role = roles.getOrElse(lineIdx) { DiffLineRole.CONTEXT }
            val (bg, annotatedLine) = remember(line, role, lineSpans, lineIntraline, isDark) {
                buildHighlightedDiffLine(line, role, lineSpans, isDark, colors, lineIntraline)
            }
            Text(
                text = annotatedLine,
                softWrap = false,
                style = MaterialTheme.typography.bodySmall.copy(
                    fontFamily = FontFamily.Monospace,
                    lineHeight = 18.sp,
                ),
                modifier = Modifier
                    .fillMaxWidth()
                    .background(bg)
                    .padding(horizontal = 10.dp, vertical = 1.dp),
            )
        }
        if (!showAllDiffLines && lines.size > 250) {
            Text(
                text = "Show remaining ${lines.size - 250} lines…",
                style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                color = colors.hunkFg,
                modifier = Modifier
                    .clickable { showAllDiffLines = true }
                    .padding(horizontal = 10.dp, vertical = 8.dp),
            )
        }
    }
}

@Composable
private fun CodeBlockPlainBody(
    code: String,
    highlight: SemanticHighlightUi?,
    isDark: Boolean,
    softWrap: Boolean,
) {
    val highlighted = remember(code, highlight, isDark) {
        applySemanticHighlightBlock(code, highlight, isDark = isDark)
    }
    val textModifier = if (softWrap) {
        Modifier
            .fillMaxWidth()
            .padding(horizontal = 10.dp, vertical = 8.dp)
    } else {
        Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 10.dp, vertical = 8.dp)
    }
    Text(
        text = highlighted,
        softWrap = softWrap,
        style = MaterialTheme.typography.bodySmall.copy(
            fontFamily = FontFamily.Monospace,
            lineHeight = 18.sp,
        ),
        modifier = textModifier,
    )
}
