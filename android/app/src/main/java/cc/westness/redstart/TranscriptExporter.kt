package cc.westness.redstart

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
            is TimelineItem.Chat -> {
                if (item.sender == "You") {
                    appendLine("## You")
                    appendLine()
                    if (item.body.isNotBlank()) {
                        appendLine(item.body.trim())
                    }
                    if (item.imageCount > 0) {
                        appendLine()
                        appendLine("_${if (item.imageCount == 1) "1 image attached" else "${item.imageCount} images attached"}_")
                    }
                    appendLine()
                } else {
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
            }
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
        }
    }
}.trimEnd() + "\n"
