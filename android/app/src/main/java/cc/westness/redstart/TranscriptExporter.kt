package cc.westness.redstart

import android.content.Context
import android.content.Intent
import androidx.core.content.FileProvider
import java.io.File

internal fun shareSessionTranscript(context: Context, state: RedstartUiState) {
    if (state.items.isEmpty()) return
    val title = state.sessions
        .firstOrNull { it.id == state.sessionId }
        ?.title
        ?.takeIf { it.isNotBlank() }
        ?: state.hostName
    val markdown = formatTranscriptMarkdown(
        title = title,
        hostName = state.hostName,
        cwd = state.cwd,
        items = state.items,
    )
    runCatching {
        val shareIntent = if (markdown.length > 100_000) {
            val exportDir = File(context.cacheDir, "exports").apply { mkdirs() }
            val exportFile = File(exportDir, "redstart-transcript-${System.currentTimeMillis()}.md")
            exportFile.writeText(markdown)
            val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", exportFile)
            Intent(Intent.ACTION_SEND).apply {
                type = "text/markdown"
                putExtra(Intent.EXTRA_SUBJECT, title)
                putExtra(Intent.EXTRA_STREAM, uri)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
        } else {
            Intent(Intent.ACTION_SEND).apply {
                type = "text/plain"
                putExtra(Intent.EXTRA_SUBJECT, title)
                putExtra(Intent.EXTRA_TEXT, markdown)
            }
        }
        context.startActivity(Intent.createChooser(shareIntent, "Export transcript"))
    }
}

/**
 * Formats an active Redstart session timeline into a clean, shareable Markdown transcript.
 */
internal fun formatTranscriptMarkdown(
    title: String,
    hostName: String,
    cwd: String,
    items: List<TimelineItem>,
): String = buildString {
    val cleanTitle = title.trim().ifEmpty { "Redstart Session" }
    appendLine("# $cleanTitle")
    appendLine()
    appendLine("- **Host:** $hostName")
    if (cwd.isNotBlank()) {
        appendLine("- **Directory:** `$cwd`")
    }
    appendLine()
    appendLine("---")
    appendLine()

    items.forEach { item ->
        when (item) {
            is TimelineItem.Chat -> appendChatTranscriptItem(item)
            is TimelineItem.Tool -> {
                val statusTag = when (item.status) {
                    "completed" -> "done"
                    "failed", "error" -> "failed"
                    else -> item.status
                }
                appendLine("> **Tool (`$statusTag`):** `${item.title}`")
                appendLine()
            }
            is TimelineItem.Permission -> {
                val decision = item.resolvedLabel ?: "pending"
                appendLine("> **Permission ($decision):** ${item.title}")
                appendLine()
            }
            is TimelineItem.Elicitation -> {
                val decision = item.resolvedLabel ?: "pending"
                appendLine("> **Input ($decision):** ${item.message}")
                appendLine()
            }
            is TimelineItem.SystemDivider -> {
                appendLine("---")
                appendLine("_${item.label}_")
                appendLine()
            }
            is TimelineItem.Subagent -> {
                appendLine("> **Subagent (`${item.status}`):** ${item.role}")
                appendLine()
            }
            is TimelineItem.SharedMedia -> {
                appendLine("![${item.label}](${item.path})")
                appendLine()
            }
        }
    }
}.trimEnd() + "\n"

private fun StringBuilder.appendChatTranscriptItem(item: TimelineItem.Chat) {
    if (item.sender == "You") {
        appendLine("## You")
        appendLine()
        val (displayText, resolved) = UserAttachments.resolveForDisplay(item.body, item.attachments, item.imageCount)
        if (displayText.isNotBlank()) appendLine(displayText.trim())
        val chips = UserAttachments.summarizeChips(resolved)
        if (chips.isNotEmpty()) {
            appendLine()
            appendLine("_${chips.joinToString(" · ") { it.text }}_")
        }
        appendLine()
        return
    }
    appendLine("## ${item.sender}")
    appendLine()
    if (item.thought.isNotBlank()) {
        appendLine("<details>")
        appendLine("<summary>Thought</summary>")
        appendLine()
        appendLine(item.thought.trim())
        appendLine()
        appendLine("</details>")
        appendLine()
    }
    if (item.body.isNotBlank()) {
        appendLine(item.body.trim())
        appendLine()
    }
}
