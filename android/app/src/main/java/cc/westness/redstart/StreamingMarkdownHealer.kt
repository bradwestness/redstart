package cc.westness.redstart

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import uniffi.redstart_core.healStreamingMarkdown as coreHealStreamingMarkdown
import uniffi.redstart_core.splitFrozenMarkdownPrefix as coreSplitFrozenMarkdownPrefix
import uniffi.redstart_core.splitFrozenStructuredPrefix as coreSplitFrozenStructuredPrefix

internal data class FrozenStructuredSplit(
    val prefix: String,
    val tail: String,
)

/** Optimistically heals incomplete trailing Markdown syntax during active streaming via `redstart-core`. */
internal fun healStreamingMarkdown(raw: String): String = coreHealStreamingMarkdown(raw)

/** Splits streaming Markdown at the last immutable blank-line boundary via `redstart-core`. */
internal fun splitFrozenMarkdownPrefix(raw: String): FrozenStructuredSplit {
    val split = coreSplitFrozenMarkdownPrefix(raw)
    return FrozenStructuredSplit(prefix = split.prefix, tail = split.tail)
}

/** Splits streaming Markdown immediately after the last closed structured block + blank line via `redstart-core`. */
internal fun splitFrozenStructuredPrefix(raw: String): FrozenStructuredSplit {
    val split = coreSplitFrozenStructuredPrefix(raw)
    return FrozenStructuredSplit(prefix = split.prefix, tail = split.tail)
}

@Composable
internal fun rememberStreamingMarkdownBlocks(
    markdown: String,
    isStreaming: Boolean,
): List<MdBlock> {
    if (!isStreaming) {
        return remember(markdown) { parseMarkdownBlocks(markdown) }
    }
    val split = remember(markdown) { splitFrozenStructuredPrefix(markdown) }
    val committedBlocks = remember(split.prefix) {
        if (split.prefix.isEmpty()) emptyList() else parseMarkdownBlocks(split.prefix)
    }
    val tailBlocks = remember(split.tail) {
        if (split.tail.isEmpty()) emptyList() else parseMarkdownBlocks(split.tail)
    }
    return remember(committedBlocks, tailBlocks) {
        if (committedBlocks.isEmpty()) tailBlocks else committedBlocks + tailBlocks
    }
}

@Composable
internal fun rememberStreamingInlineMarkdown(
    text: String,
    isStreaming: Boolean,
    codeBg: Color,
    primaryColor: Color,
    workspaceFileHandler: ((String) -> Unit)?,
    onOpenUrl: (String) -> Unit,
    codeFontFamily: FontFamily = FontFamily.Monospace,
): AnnotatedString {
    if (!isStreaming) {
        return remember(text, codeBg, primaryColor, workspaceFileHandler, onOpenUrl, codeFontFamily) {
            renderInlineMarkdown(
                text = text,
                codeBg = codeBg,
                primaryColor = primaryColor,
                onWorkspaceFile = workspaceFileHandler,
                onOpenUrl = onOpenUrl,
                codeFontFamily = codeFontFamily,
            )
        }
    }
    val lastNewline = text.lastIndexOf('\n')
    if (lastNewline < 0) {
        return remember(text, codeBg, primaryColor, workspaceFileHandler, onOpenUrl, codeFontFamily) {
            renderInlineMarkdown(
                text = text,
                codeBg = codeBg,
                primaryColor = primaryColor,
                onWorkspaceFile = workspaceFileHandler,
                onOpenUrl = onOpenUrl,
                codeFontFamily = codeFontFamily,
            )
        }
    }
    val stablePrefix = text.substring(0, lastNewline)
    val activeLine = text.substring(lastNewline + 1)
    val stableAnnotated = remember(stablePrefix, codeBg, primaryColor, workspaceFileHandler, onOpenUrl, codeFontFamily) {
        renderInlineMarkdown(
            text = stablePrefix,
            codeBg = codeBg,
            primaryColor = primaryColor,
            onWorkspaceFile = workspaceFileHandler,
            onOpenUrl = onOpenUrl,
            codeFontFamily = codeFontFamily,
        )
    }
    val activeAnnotated = remember(activeLine, codeBg, primaryColor, workspaceFileHandler, onOpenUrl, codeFontFamily) {
        renderInlineMarkdown(
            text = activeLine,
            codeBg = codeBg,
            primaryColor = primaryColor,
            onWorkspaceFile = workspaceFileHandler,
            onOpenUrl = onOpenUrl,
            codeFontFamily = codeFontFamily,
        )
    }
    return remember(stableAnnotated, activeAnnotated) {
        buildAnnotatedString {
            append(stableAnnotated)
            append('\n')
            append(activeAnnotated)
        }
    }
}
