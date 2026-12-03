package cc.westness.redstart

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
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
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay

internal sealed interface MdBlock {
    data class TextBlock(val text: String) : MdBlock
    data class CodeBlock(val language: String, val code: String) : MdBlock
}

internal fun parseMarkdownBlocks(raw: String): List<MdBlock> {
    val blocks = mutableListOf<MdBlock>()
    val lines = raw.lines()
    val textBuf = StringBuilder()
    val codeBuf = StringBuilder()
    var inCode = false
    var codeLang = ""

    fun flushText() {
        val s = textBuf.toString().trimEnd()
        if (s.isNotEmpty()) {
            blocks.add(MdBlock.TextBlock(s))
        }
        textBuf.clear()
    }

    for (line in lines) {
        val trimmed = line.trimStart()
        if (trimmed.startsWith("```")) {
            if (!inCode) {
                flushText()
                inCode = true
                codeLang = trimmed.removePrefix("```").trim()
            } else {
                blocks.add(MdBlock.CodeBlock(codeLang, codeBuf.toString().trimEnd()))
                codeBuf.clear()
                inCode = false
                codeLang = ""
            }
        } else if (inCode) {
            if (codeBuf.isNotEmpty()) codeBuf.append('\n')
            codeBuf.append(line)
        } else {
            if (textBuf.isNotEmpty()) textBuf.append('\n')
            textBuf.append(line)
        }
    }

    if (inCode && codeBuf.isNotEmpty()) {
        blocks.add(MdBlock.CodeBlock(codeLang, codeBuf.toString().trimEnd()))
    } else {
        flushText()
    }
    return blocks
}

@Composable
fun MarkdownText(
    markdown: String,
    modifier: Modifier = Modifier,
) {
    val blocks = remember(markdown) { parseMarkdownBlocks(markdown) }
    val codeBg = MaterialTheme.colorScheme.surfaceVariant
    val primaryColor = MaterialTheme.colorScheme.primary

    SelectionContainer {
        Column(
            modifier = modifier.fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            blocks.forEach { block ->
                when (block) {
                    is MdBlock.TextBlock -> {
                        val annotated = remember(block.text, codeBg, primaryColor) {
                            renderInlineMarkdown(block.text, codeBg, primaryColor)
                        }
                        Text(
                            text = annotated,
                            style = MaterialTheme.typography.bodyMedium,
                        )
                    }
                    is MdBlock.CodeBlock -> {
                        CodeBlockCard(language = block.language, code = block.code)
                    }
                }
            }
        }
    }
}

internal data class DiffSummary(
    val added: Int,
    val removed: Int,
)

internal fun isUnifiedDiff(language: String, code: String): Boolean {
    if (language.equals("diff", ignoreCase = true) || language.equals("patch", ignoreCase = true)) {
        return true
    }
    val hasHeader = (code.startsWith("--- ") || code.contains("\n--- ")) &&
        (code.startsWith("+++ ") || code.contains("\n+++ "))
    val hasHunk = code.startsWith("@@ ") || code.contains("\n@@ ")
    return hasHeader || hasHunk
}

internal fun summarizeDiff(code: String): DiffSummary {
    var added = 0
    var removed = 0
    for (line in code.lines()) {
        when {
            line.startsWith("+") && !line.startsWith("+++") -> added++
            line.startsWith("-") && !line.startsWith("---") -> removed++
        }
    }
    return DiffSummary(added = added, removed = removed)
}

@Composable
fun CodeBlockCard(
    language: String,
    code: String,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val isDiff = remember(language, code) { isUnifiedDiff(language, code) }
    val highlightLang = remember(language, code) { resolveHighlightLanguage(language, code) }
    val diffStats = remember(code, isDiff) { if (isDiff) summarizeDiff(code) else null }
    val lines = remember(code) { code.lines() }
    var copied by remember { mutableStateOf(false) }

    val cardBg = if (isDark) Color(0xFF0B1220) else Color(0xFFF6F8FA)
    val headerBg = if (isDark) Color(0xFF111B2E) else Color(0xFFEFF2F5)
    val borderColor = if (isDark) Color(0xFF1E293B) else Color(0xFFD0D7DE)
    val mutedColor = if (isDark) Color(0xFF94A3B8) else Color(0xFF57606A)
    val subtleColor = if (isDark) Color(0xFF64748B) else Color(0xFF6E7781)
    val addedFg = if (isDark) Color(0xFF4ADE80) else Color(0xFF1A7F37)
    val removedFg = if (isDark) Color(0xFFF87171) else Color(0xFFCF222E)
    val hunkFg = if (isDark) Color(0xFF60A5FA) else Color(0xFF0969DA)
    val addedBg = if (isDark) Color(0x2622C55E) else Color(0xFFE6FFEC)
    val removedBg = if (isDark) Color(0x26EF4444) else Color(0xFFFFEBE9)
    val hunkBg = if (isDark) Color(0x243B82F6) else Color(0xFFDDF4FF)
    val addedCodeDefault = if (isDark) Color(0xFFD1FAE5) else Color(0xFF24292F)
    val removedCodeDefault = if (isDark) Color(0xFFFEE2E2) else Color(0xFF24292F)

    LaunchedEffect(copied) {
        if (copied) {
            delay(1500)
            copied = false
        }
    }

    Surface(
        color = cardBg,
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(1.dp, borderColor),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(headerBg)
                    .padding(start = 10.dp, end = 4.dp, top = 2.dp, bottom = 2.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = language.ifBlank { if (isDiff) "diff" else "code" },
                        style = MaterialTheme.typography.labelSmall.copy(
                            fontFamily = FontFamily.Monospace,
                            fontWeight = FontWeight.SemiBold,
                        ),
                        color = mutedColor,
                    )
                    if (diffStats != null && (diffStats.added > 0 || diffStats.removed > 0)) {
                        Text(
                            text = "+${diffStats.added}",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = addedFg,
                        )
                        Text(
                            text = "-${diffStats.removed}",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = removedFg,
                        )
                    } else if (lines.size > 1) {
                        Text(
                            text = "${lines.size} lines",
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = subtleColor,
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
                        tint = if (copied) addedFg else mutedColor,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
            if (isDiff) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(vertical = 6.dp),
                ) {
                    lines.forEach { line ->
                        val isAdded = line.startsWith("+") && !line.startsWith("+++")
                        val isRemoved = line.startsWith("-") && !line.startsWith("---")
                        val isHunk = line.startsWith("@@")
                        val isFileHeader = line.startsWith("---") || line.startsWith("+++")
                        val bg = when {
                            isAdded -> addedBg
                            isRemoved -> removedBg
                            isHunk -> hunkBg
                            else -> Color.Transparent
                        }
                        val annotatedLine = remember(line, highlightLang, isDark) {
                            buildAnnotatedString {
                                when {
                                    isHunk -> withStyle(SpanStyle(color = hunkFg)) { append(line) }
                                    isFileHeader -> withStyle(SpanStyle(color = mutedColor, fontWeight = FontWeight.Medium)) { append(line) }
                                    isAdded -> {
                                        withStyle(SpanStyle(color = addedFg, fontWeight = FontWeight.Bold)) { append("+") }
                                        append(highlightCodeLine(line.drop(1), highlightLang, isDark = isDark, defaultColor = addedCodeDefault))
                                    }
                                    isRemoved -> {
                                        withStyle(SpanStyle(color = removedFg, fontWeight = FontWeight.Bold)) { append("-") }
                                        append(highlightCodeLine(line.drop(1), highlightLang, isDark = isDark, defaultColor = removedCodeDefault))
                                    }
                                    else -> {
                                        append(highlightCodeLine(line.ifEmpty { " " }, highlightLang, isDark = isDark))
                                    }
                                }
                            }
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
                }
            } else {
                val highlighted = remember(code, highlightLang, isDark) {
                    highlightCodeBlock(code, highlightLang, isDark = isDark)
                }
                Text(
                    text = highlighted,
                    softWrap = false,
                    style = MaterialTheme.typography.bodySmall.copy(
                        fontFamily = FontFamily.Monospace,
                        lineHeight = 18.sp,
                    ),
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = 10.dp, vertical = 8.dp),
                )
            }
        }
    }
}

private fun renderInlineMarkdown(
    text: String,
    codeBg: Color,
    primaryColor: Color,
): AnnotatedString = buildAnnotatedString {
    val lines = text.lines()
    lines.forEachIndexed { lineIdx, rawLine ->
        val trimmed = rawLine.trimStart()
        val (content, headingLevel) = when {
            trimmed.startsWith("### ") -> trimmed.removePrefix("### ") to 3
            trimmed.startsWith("## ") -> trimmed.removePrefix("## ") to 2
            trimmed.startsWith("# ") -> trimmed.removePrefix("# ") to 1
            trimmed.startsWith("- ") || trimmed.startsWith("* ") -> "• ${trimmed.drop(2)}" to 0
            else -> rawLine to 0
        }

        if (headingLevel > 0) {
            val size = when (headingLevel) {
                1 -> 19.sp
                2 -> 17.sp
                else -> 15.5.sp
            }
            withStyle(SpanStyle(fontWeight = FontWeight.Bold, fontSize = size)) {
                appendFormattedRuns(content, codeBg, primaryColor)
            }
        } else {
            appendFormattedRuns(content, codeBg, primaryColor)
        }

        if (lineIdx < lines.lastIndex) append('\n')
    }
}

private fun AnnotatedString.Builder.appendFormattedRuns(
    line: String,
    codeBg: Color,
    primaryColor: Color,
) {
    var i = 0
    while (i < line.length) {
        when {
            line.startsWith("**", i) -> {
                val end = line.indexOf("**", i + 2)
                if (end > i + 2) {
                    withStyle(SpanStyle(fontWeight = FontWeight.Bold)) {
                        append(line.substring(i + 2, end))
                    }
                    i = end + 2
                } else {
                    append("**")
                    i += 2
                }
            }
            line[i] == '`' -> {
                val end = line.indexOf('`', i + 1)
                if (end > i + 1) {
                    withStyle(
                        SpanStyle(
                            fontFamily = FontFamily.Monospace,
                            background = codeBg,
                            fontSize = 13.5.sp,
                        ),
                    ) {
                        append(" ${line.substring(i + 1, end)} ")
                    }
                    i = end + 1
                } else {
                    append('`')
                    i += 1
                }
            }
            line[i] == '*' -> {
                val end = line.indexOf('*', i + 1)
                if (end > i + 1) {
                    withStyle(SpanStyle(fontStyle = FontStyle.Italic)) {
                        append(line.substring(i + 1, end))
                    }
                    i = end + 1
                } else {
                    append('*')
                    i += 1
                }
            }
            line[i] == '[' -> {
                val closeBracket = line.indexOf(']', i + 1)
                if (closeBracket > i + 1 && closeBracket + 1 < line.length && line[closeBracket + 1] == '(') {
                    val closeParen = line.indexOf(')', closeBracket + 2)
                    if (closeParen > closeBracket + 2) {
                        val label = line.substring(i + 1, closeBracket)
                        withStyle(SpanStyle(color = primaryColor, fontWeight = FontWeight.Medium)) {
                            append(label)
                        }
                        i = closeParen + 1
                    } else {
                        append('[')
                        i += 1
                    }
                } else {
                    append('[')
                    i += 1
                }
            }
            else -> {
                append(line[i])
                i += 1
            }
        }
    }
}
