package cc.westness.redstart

import uniffi.redstart_core.CoreCalloutKind
import uniffi.redstart_core.CoreMarkdownBlock
import uniffi.redstart_core.CoreTableAlign
import uniffi.redstart_core.parseMarkdownBlocks as coreParseMarkdownBlocks
import uniffi.redstart_core.splitMultilineWithInlineImages as coreSplitMultilineWithInlineImages

internal enum class TableAlign { LEFT, CENTER, RIGHT }

internal enum class CalloutKind { NOTE, TIP, IMPORTANT, WARNING, CAUTION }

internal data class TaskListItem(
    val checked: Boolean,
    val text: String,
    val indentLevel: Int = 0,
)

internal sealed interface MdBlock {
    data class TextBlock(val text: String) : MdBlock
    data class CodeBlock(val language: String, val code: String, val closed: Boolean = true) : MdBlock
    data class MathBlock(val latex: String, val closed: Boolean = true) : MdBlock
    data class TableBlock(
        val headers: List<String>,
        val alignments: List<TableAlign>,
        val rows: List<List<String>>,
    ) : MdBlock
    data class ImageBlock(val alt: String, val url: String) : MdBlock
    data class BlockquoteBlock(val text: String) : MdBlock
    data class CalloutBlock(val kind: CalloutKind, val text: String) : MdBlock
    data class TaskListBlock(val items: List<TaskListItem>) : MdBlock
    data object HorizontalRule : MdBlock
}

private fun CoreTableAlign.toUi(): TableAlign = when (this) {
    CoreTableAlign.LEFT -> TableAlign.LEFT
    CoreTableAlign.CENTER -> TableAlign.CENTER
    CoreTableAlign.RIGHT -> TableAlign.RIGHT
}

private fun CoreCalloutKind.toUi(): CalloutKind = when (this) {
    CoreCalloutKind.NOTE -> CalloutKind.NOTE
    CoreCalloutKind.TIP -> CalloutKind.TIP
    CoreCalloutKind.IMPORTANT -> CalloutKind.IMPORTANT
    CoreCalloutKind.WARNING -> CalloutKind.WARNING
    CoreCalloutKind.CAUTION -> CalloutKind.CAUTION
}

private fun CoreMarkdownBlock.toUi(): MdBlock = when (this) {
    is CoreMarkdownBlock.Text -> MdBlock.TextBlock(text)
    is CoreMarkdownBlock.Code -> MdBlock.CodeBlock(language, code, closed)
    is CoreMarkdownBlock.Math -> MdBlock.MathBlock(latex, closed)
    is CoreMarkdownBlock.Table -> MdBlock.TableBlock(headers, alignments.map(CoreTableAlign::toUi), rows)
    is CoreMarkdownBlock.Image -> MdBlock.ImageBlock(alt, url)
    is CoreMarkdownBlock.Blockquote -> MdBlock.BlockquoteBlock(text)
    is CoreMarkdownBlock.Callout -> MdBlock.CalloutBlock(kind.toUi(), text)
    is CoreMarkdownBlock.TaskList -> MdBlock.TaskListBlock(
        items.map { TaskListItem(checked = it.checked, text = it.text, indentLevel = it.indentLevel.toInt()) },
    )
    CoreMarkdownBlock.HorizontalRule -> MdBlock.HorizontalRule
}


internal fun splitLineWithInlineImages(line: String, wrapText: (String) -> MdBlock): List<MdBlock>? {
    if (!line.contains("![")) return null
    val blocks = splitMultilineWithInlineImages(line)
    if (blocks.none { it is MdBlock.ImageBlock }) return null
    return blocks.map { block -> if (block is MdBlock.TextBlock) wrapText(block.text) else block }
}
internal fun splitMultilineWithInlineImages(text: String): List<MdBlock> =
    coreSplitMultilineWithInlineImages(text).map(CoreMarkdownBlock::toUi)

internal fun parseMarkdownBlocks(raw: String): List<MdBlock> =
    coreParseMarkdownBlocks(raw).map(CoreMarkdownBlock::toUi)
