package cc.westness.redstart

internal sealed interface WellKnownToolView {
    data class Checklist(val steps: List<StepItem>) : WellKnownToolView {
        data class StepItem(val title: String, val status: String)
        val completedCount: Int get() = steps.count { it.status == "done" || it.status == "completed" }
    }

    data class Subagent(
        val role: String?,
        val typeName: String?,
        val model: String?,
        val prompt: String?,
    ) : WellKnownToolView

    data class KeyValueSummary(
        val badges: List<String>,
        val body: String?,
    ) : WellKnownToolView

    data class QuestionPrompt(
        val questions: List<QuestionItem>,
    ) : WellKnownToolView {
        data class OptionItem(
            val label: String,
            val description: String? = null,
        )

        data class QuestionItem(
            val question: String,
            val header: String? = null,
            val options: List<OptionItem>,
            val multiSelect: Boolean = false,
        )
    }
}

internal fun parseWellKnownToolDetail(title: String, detail: String?): WellKnownToolView? {
    if (detail.isNullOrBlank()) return null
    val lowerTitle = title.lowercase()
    val trimmed = detail.trim()

    if (isAskQuestionToolTitle(title) || trimmed.startsWith("questions:") || trimmed.startsWith("{\"questions\"")) {
        parseAskQuestionDetail(trimmed)?.takeIf { it.isNotEmpty() }?.let {
            return WellKnownToolView.QuestionPrompt(it)
        }
    }
    if (isChecklistDetailCandidate(lowerTitle, trimmed)) {
        parseChecklistDetail(trimmed)?.takeIf { it.isNotEmpty() }?.let {
            return WellKnownToolView.Checklist(it)
        }
    }
    parseSubagentToolDetail(lowerTitle, trimmed)?.let { return it }
    return parseSummaryToolDetail(lowerTitle, trimmed)
}

private fun isChecklistDetailCandidate(lowerTitle: String, trimmed: String): Boolean =
    lowerTitle.contains("update_steps") ||
        lowerTitle.contains("update_plan") ||
        lowerTitle.contains("todo") ||
        trimmed.startsWith("steps:") ||
        trimmed.startsWith("todos:") ||
        trimmed.startsWith("plan:") ||
        trimmed.startsWith("{\"steps\"") ||
        trimmed.startsWith("{\"todos\"") ||
        trimmed.startsWith("{\"plan\"")

private fun parseSubagentToolDetail(lowerTitle: String, trimmed: String): WellKnownToolView.Subagent? {
    val isSubagent = lowerTitle.contains("invoke_subagent") ||
        lowerTitle.contains("subagent") ||
        lowerTitle == "run agent" ||
        lowerTitle == "run task"
    if (!isSubagent) return null
    val kv = extractFlatKeyValues(trimmed)
    val role = kv["Role"] ?: kv["role"] ?: kv["description"]
    val typeName = kv["TypeName"] ?: kv["typeName"] ?: kv["subagent_type"]
    val model = kv["Model"] ?: kv["model"]
    val prompt = kv["Prompt"] ?: kv["prompt"]
    if (role == null && typeName == null && prompt == null) return null
    return WellKnownToolView.Subagent(role = role, typeName = typeName, model = model, prompt = prompt)
}

private fun parseSummaryToolDetail(lowerTitle: String, trimmed: String): WellKnownToolView.KeyValueSummary? = when {
    lowerTitle.contains("send_message") -> parseSendMessageSummary(trimmed)
    lowerTitle.contains("search_web") || lowerTitle.contains("web_search") || lowerTitle.contains("websearch") ->
        parseWebSearchSummary(trimmed)
    lowerTitle.contains("web_fetch") || lowerTitle.contains("webfetch") || lowerTitle.contains("fetch_url") ->
        parseWebFetchSummary(trimmed)
    lowerTitle.contains("save_memory") -> parseMemorySummary(trimmed)
    lowerTitle.contains("exitplanmode") || lowerTitle.contains("exit_plan_mode") -> parseExitPlanSummary(trimmed)
    isPhoneMcpToolTitle(lowerTitle) -> parsePhoneMcpSummary(trimmed)
    else -> null
}

private fun isPhoneMcpToolTitle(lowerTitle: String): Boolean =
    lowerTitle.contains("notify_phone") ||
        lowerTitle.contains("open_url_on_phone") ||
        lowerTitle.contains("speak_on_phone") ||
        lowerTitle.contains("speak_on_speaker") ||
        lowerTitle.contains("copy_to_phone_clipboard") ||
        lowerTitle.contains("send_file_to_phone")

private fun parseSendMessageSummary(trimmed: String): WellKnownToolView.KeyValueSummary? {
    val kv = extractFlatKeyValues(trimmed)
    val recipient = kv["Recipient"] ?: kv["recipient"]
    val message = kv["Message"] ?: kv["message"]
    if (recipient == null && message == null) return null
    return WellKnownToolView.KeyValueSummary(
        badges = listOfNotNull(recipient?.let { "To: ${it.take(12)}" }),
        body = message,
    )
}

private fun parseWebSearchSummary(trimmed: String): WellKnownToolView.KeyValueSummary? {
    val kv = extractFlatKeyValues(trimmed)
    val query = kv["query"] ?: kv["Query"] ?: return null
    val domain = kv["domain"] ?: kv["Domain"]
    return WellKnownToolView.KeyValueSummary(
        badges = listOfNotNull("Web search", domain?.let { "site:$it" }),
        body = query,
    )
}

private fun parseWebFetchSummary(trimmed: String): WellKnownToolView.KeyValueSummary? {
    val kv = extractFlatKeyValues(trimmed)
    val url = kv["url"] ?: kv["Url"] ?: kv["uri"]
    val prompt = kv["prompt"] ?: kv["Prompt"]
    if (url == null && prompt == null) return null
    return WellKnownToolView.KeyValueSummary(
        badges = listOfNotNull("Web fetch", url?.take(48)),
        body = prompt ?: url,
    )
}

private fun parseMemorySummary(trimmed: String): WellKnownToolView.KeyValueSummary? {
    val kv = extractFlatKeyValues(trimmed)
    val fact = kv["fact"] ?: kv["memory"] ?: kv["content"] ?: return null
    return WellKnownToolView.KeyValueSummary(badges = listOf("Memory"), body = fact)
}

private fun parseExitPlanSummary(trimmed: String): WellKnownToolView.KeyValueSummary? {
    val kv = extractFlatKeyValues(trimmed)
    val planText = kv["plan"] ?: kv["summary"] ?: return null
    return WellKnownToolView.KeyValueSummary(badges = listOf("Plan ready"), body = planText)
}

private fun parsePhoneMcpSummary(trimmed: String): WellKnownToolView.KeyValueSummary? {
    val kv = extractFlatKeyValues(trimmed)
    val titleVal = kv["title"] ?: kv["label"]
    val bodyVal = kv["body"] ?: kv["url"] ?: kv["text"] ?: kv["path"]
    if (titleVal == null && bodyVal == null) return null
    return WellKnownToolView.KeyValueSummary(badges = listOfNotNull(titleVal), body = bodyVal)
}

private fun stripTruncatedSuffix(trimmed: String): String = trimmed
    .removeSuffix("\n… (truncated)")
    .removeSuffix("\n... (truncated)")
    .removeSuffix("... (truncated)")
    .trim()

private fun parseChecklistDetail(trimmed: String): List<WellKnownToolView.Checklist.StepItem>? {
    if (trimmed.startsWith("{")) {
        parseChecklistJson(trimmed)?.let { return it }
    }
    return parseChecklistKvLines(trimmed)
}

private fun parseChecklistJson(trimmed: String): List<WellKnownToolView.Checklist.StepItem>? {
    val obj = parseJsonValue(stripTruncatedSuffix(trimmed)) as? Map<*, *> ?: return null
    val arr = (obj["steps"] ?: obj["todos"] ?: obj["plan"]) as? List<*> ?: return null
    if (arr.isEmpty()) return null
    return arr.mapNotNull { rawItem ->
        val item = rawItem as? Map<*, *> ?: return@mapNotNull null
        val stepTitle = (item["title"] as? String)?.takeIf { it.isNotBlank() }
            ?: (item["content"] as? String)?.takeIf { it.isNotBlank() }
            ?: (item["step"] as? String)?.takeIf { it.isNotBlank() }
            ?: (item["description"] as? String).orEmpty()
        if (stepTitle.isBlank()) return@mapNotNull null
        val status = (item["status"] as? String)?.lowercase().orEmpty().ifBlank { "pending" }
        WellKnownToolView.Checklist.StepItem(title = stepTitle, status = status)
    }
}

private fun parseChecklistKvLines(trimmed: String): List<WellKnownToolView.Checklist.StepItem>? {
    val items = mutableListOf<WellKnownToolView.Checklist.StepItem>()
    var curStatus: String? = null
    var curTitle: String? = null
    fun flush() {
        val t = curTitle?.takeIf { it.isNotBlank() } ?: return
        items.add(WellKnownToolView.Checklist.StepItem(title = t, status = (curStatus ?: "pending").lowercase()))
        curStatus = null
        curTitle = null
    }
    for (line in trimmed.lines()) {
        val s = line.trim()
        val body = if (s.startsWith("- ")) {
            flush()
            s.removePrefix("- ").trim()
        } else {
            s
        }
        val colon = body.indexOf(':')
        if (colon <= 0) continue
        val key = body.substring(0, colon).trim().lowercase()
        val value = body.substring(colon + 1).trim()
        when (key) {
            "status" -> curStatus = value
            "title", "content", "step", "description" -> curTitle = value
        }
    }
    flush()
    return items.takeIf { it.isNotEmpty() }
}

private fun extractFlatKeyValues(trimmed: String): Map<String, String> {
    if (!trimmed.startsWith("{")) return parseKvLines(trimmed)
    val obj = parseJsonValue(stripTruncatedSuffix(trimmed)) as? Map<*, *>
    if (obj != null) {
        return buildMap {
            for ((k, v) in obj) {
                val str = v?.toString().orEmpty()
                if (str.isNotBlank()) put(k.toString(), str)
            }
        }
    }
    val formatted = formatToolJsonToKv(trimmed) ?: return emptyMap()
    return parseKvLines(formatted)
}

private fun parseKvHeader(line: String): Pair<String, String>? {
    val colon = line.indexOf(':')
    if (colon !in 1..40) return null
    val key = line.substring(0, colon)
    if (!key.all { it.isLetterOrDigit() || it == '_' || it == '-' }) return null
    return key to line.substring(colon + 1).trim()
}

private fun StringBuilder.appendContinuation(text: String) {
    if (isNotEmpty()) append('\n')
    append(text)
}

private fun parseKvLines(text: String): Map<String, String> {
    val map = linkedMapOf<String, String>()
    var currentKey: String? = null
    val currentVal = StringBuilder()
    fun flush() {
        val k = currentKey ?: return
        val v = currentVal.toString().trim()
        if (v.isNotEmpty()) map[k] = v
        currentKey = null
        currentVal.clear()
    }
    for (line in text.lines()) {
        if (line.startsWith("  ") && currentKey != null) {
            currentVal.appendContinuation(line.trimStart())
            continue
        }
        val header = parseKvHeader(line)
        if (header != null) {
            flush()
            currentKey = header.first
            currentVal.append(header.second)
        } else if (currentKey != null) {
            currentVal.appendContinuation(line)
        }
    }
    flush()
    return map
}
