package cc.westness.redstart

import org.json.JSONArray
import org.json.JSONObject
import uniffi.redstart_core.ElicitationFieldInfo
import uniffi.redstart_core.ElicitationOptionInfo
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.PromptResourceAttachment
import uniffi.redstart_core.UserQuestionInfo
import uniffi.redstart_core.UserQuestionOptionInfo

private val NUMBERED_LINE_RE = Regex("^(\\d+)[.\\):]\\s*(.*)$")
private val INTEGER_RE = Regex("^[+-]?\\d+$")
private val ALL_RECOMMENDED_RE = Regex("\\b(all\\s+)?recommended\\b", RegexOption.IGNORE_CASE)
private const val SYNTHETIC_UI_PERM_KEY_BIT = 0x8000_0000_0000_0000uL
private const val RUST_SYNTHETIC_PERM_ID_BASE = 0x4000_0000_0000_0001uL

internal sealed interface ComposerQuestionReply {
    data class ElicitationAnswer(val requestIdJson: String, val contentJson: String) : ComposerQuestionReply
    data class PermissionAnswer(val requestId: ULong, val option: PermissionOption?, val answers: Map<String, String>) : ComposerQuestionReply
    data object Blocked : ComposerQuestionReply
}

internal object ElicitationReplyHelper {
    private fun isOpenQuestionItem(item: TimelineItem): Boolean =
        (item is TimelineItem.Elicitation && item.resolvedLabel == null) ||
            (item is TimelineItem.Permission && item.resolvedLabel == null && item.questions.isNotEmpty())

    fun hasPendingElicitation(items: List<TimelineItem>): Boolean = items.any(::isOpenQuestionItem)

    fun resolveComposerReply(
        items: List<TimelineItem>,
        trimmed: String,
        images: List<PendingImageAttachment>,
        resources: List<PromptResourceAttachment>,
        audioClip: RecordedAudioClip?,
    ): ComposerQuestionReply? {
        val pending = items.lastOrNull(::isOpenQuestionItem) ?: return null
        val hasAttachments = images.isNotEmpty() || resources.isNotEmpty() || audioClip != null
        if (hasAttachments || trimmed.isEmpty()) return ComposerQuestionReply.Blocked
        return when (pending) {
            is TimelineItem.Elicitation -> buildComposerElicitationContentJson(pending, trimmed)
                ?.let { ComposerQuestionReply.ElicitationAnswer(pending.requestIdJson, it) }
                ?: ComposerQuestionReply.Blocked
            is TimelineItem.Permission -> buildComposerPermissionAnswers(pending, trimmed)?.let { ans ->
                val opt = HandsFreeVoiceSafety.findAllowOnceOption(pending.options)
                    ?: pending.options.firstOrNull { it.kind?.contains("allow", ignoreCase = true) == true }
                    ?: pending.options.firstOrNull()
                ComposerQuestionReply.PermissionAnswer(pending.requestId, opt, ans)
            } ?: ComposerQuestionReply.Blocked
            else -> null
        }
    }

    fun buildComposerPermissionAnswers(item: TimelineItem.Permission, rawText: String): Map<String, String>? {
        val ans = rawText.trim()
        val qs = item.questions
        if (ans.isEmpty() || qs.isEmpty()) return null
        val out = LinkedHashMap<String, String>()
        if (qs.size == 1) {
            out["0"] = matchPermissionOption(qs[0], ans)
        } else {
            val lines = ans.lines().map { it.trim() }.filter { it.isNotEmpty() }
            val allNumbered = lines.size >= 2 && lines.all { NUMBERED_LINE_RE.containsMatchIn(it) }
            when {
                allNumbered || lines.size == qs.size -> lines.forEachIndexed { idx, line ->
                    val m = NUMBERED_LINE_RE.matchEntire(line)
                    val ti = m?.groupValues?.get(1)?.toIntOrNull()?.minus(1) ?: idx
                    val clean = m?.groupValues?.get(2)?.trim() ?: line
                    if (ti in qs.indices && clean.isNotEmpty()) out[ti.toString()] = matchPermissionOption(qs[ti], clean)
                }
                ALL_RECOMMENDED_RE.containsMatchIn(ans) -> qs.forEachIndexed { idx, q ->
                    out[idx.toString()] = matchPermissionOption(q, "recommended")
                }
                else -> out["0"] = ans
            }
        }
        return out.takeIf { it.isNotEmpty() }
    }

    fun composerPlaceholder(state: RedstartUiState): String = when {
        hasPendingElicitation(state.items) -> "Reply to agent's question…"
        state.isGenerating && state.busySendMode == BusySendMode.INTERRUPT -> "Interrupt & steer…"
        state.isGenerating -> "Queue follow-up…"
        else -> "Ask, /cmd, or @file…"
    }

    fun buildComposerElicitationContentJson(item: TimelineItem.Elicitation, rawText: String): String? {
        val ans = rawText.trim()
        if (item.mode != "form" || ans.isEmpty() || item.fields.isEmpty()) return null
        val byName = item.fields.associateBy { it.name }
        val otherMap = LinkedHashMap<String, ElicitationFieldInfo>()
        val companionNames = HashSet<String>()
        for (f in item.fields) {
            if (f.name.endsWith("_other")) {
                val base = f.name.removeSuffix("_other")
                if (byName.containsKey(base)) {
                    otherMap[base] = f
                    companionNames.add(f.name)
                }
            }
        }
        val primary = item.fields.filterNot { it.name in companionNames }
        val content = JSONObject()
        when {
            primary.size == 1 -> assignField(content, primary[0], otherMap[primary[0].name], ans)
            primary.size > 1 -> assignMultiQuestion(content, primary, otherMap, ans)
        }
        if (content.length() == 0) return null
        if (item.fields.any { it.required && !content.has(it.name) }) return null
        return content.toString()
    }

    fun markInteractiveResolvedInList(
        list: MutableList<TimelineItem>,
        kind: String,
        requestIdJson: String,
        requestId: ULong? = null,
        elicitationId: String? = null,
    ): Boolean {
        var changed = false
        for (i in list.indices) {
            val cur = list[i]
            val matched = when {
                kind == "elicitation" && cur is TimelineItem.Elicitation ->
                    matchesResolvedElicitation(cur, requestIdJson, elicitationId)
                kind == "permission" && cur is TimelineItem.Permission ->
                    matchesResolvedPermission(cur, requestId, requestIdJson)
                else -> false
            }
            if (matched) {
                list[i] = when (cur) {
                    is TimelineItem.Elicitation -> cur.copy(resolvedLabel = "Answered")
                    is TimelineItem.Permission -> cur.copy(resolvedLabel = "Answered")
                    else -> cur
                }
                changed = true
            }
        }
        return changed
    }

    private fun matchesResolvedElicitation(
        cur: TimelineItem.Elicitation,
        requestIdJson: String,
        elicitationId: String?,
    ): Boolean {
        if (cur.resolvedLabel != null) return false
        val matchesReqId = requestIdJson.isNotEmpty() && cur.requestIdJson == requestIdJson
        val matchesElicId = !elicitationId.isNullOrBlank() && cur.elicitationId == elicitationId
        return matchesReqId || matchesElicId
    }

    private fun matchesResolvedPermission(
        cur: TimelineItem.Permission,
        requestId: ULong?,
        requestIdJson: String,
    ): Boolean {
        if (cur.resolvedLabel != null) return false
        val matchesRawJson = requestIdJson.isNotEmpty() && cur.rawRequestIdJson == requestIdJson
        val matchesHandle = requestId != null && cur.requestId == requestId
        return matchesRawJson || matchesHandle
    }

    fun parsePendingElicitationJson(obj: JSONObject): TimelineItem.Elicitation? {
        val idVal = obj.opt("id") ?: return null
        val reqIdJson = serializeRpcId(idVal) ?: return null
        val params = obj.optJSONObject("params") ?: return null
        val rawMode = params.optSafeString("mode").trim().lowercase()
        val url = params.optSafeString("url").trim().takeIf { it.isNotEmpty() }
        val mode = if (rawMode == "url" || (rawMode.isEmpty() && url != null)) "url" else "form"
        val message = params.optSafeString("message").trim().ifEmpty { "Input requested" }.take(2048)
        val elicitationId = params.optSafeString("elicitationId").trim().takeIf { it.isNotEmpty() }
        val fields = if (mode == "form") parseSchemaFields(params.optJSONObject("requestedSchema")) else emptyList()
        return TimelineItem.Elicitation(
            id = "el-$reqIdJson",
            requestIdJson = reqIdJson,
            mode = mode,
            message = message,
            elicitationId = elicitationId,
            url = url,
            fields = fields,
        )
    }

    fun parsePendingPermissionJson(obj: JSONObject): TimelineItem.Permission? {
        val idVal = obj.opt("id") ?: return null
        val rawIdJson = serializeRpcId(idVal) ?: return null
        val reqId = resolvePermissionUiKey(idVal, rawIdJson)
        val params = obj.optJSONObject("params") ?: return null
        val tc = params.optJSONObject("toolCall")
        val title = tc?.optSafeString("title")?.trim().orEmpty().ifEmpty { "Permission requested" }
        val options = parsePermissionOptions(params.optJSONArray("options"))
        val rawQ = tc?.optJSONObject("_meta")?.optJSONArray("qwenQuestions")
            ?: tc?.optJSONObject("rawInput")?.optJSONArray("questions")
        val questions = parsePermissionQuestions(rawQ)
        return TimelineItem.Permission(
            id = "p-$rawIdJson",
            requestId = reqId,
            title = title,
            options = options,
            questions = questions,
            rawRequestIdJson = rawIdJson,
        )
    }
}

private fun serializeRpcId(idVal: Any): String? = when (idVal) {
    is Byte, is Short, is Int, is Long, is java.math.BigInteger -> idVal.toString()
    is String -> JSONObject.quote(idVal)
    else -> null
}

private fun resolvePermissionUiKey(idVal: Any, rawRequestIdJson: String): ULong {
    val numeric = when (idVal) {
        is Byte, is Short, is Int, is Long, is java.math.BigInteger -> rawRequestIdJson.toULongOrNull()
        else -> null
    }
    if (numeric != null && numeric < RUST_SYNTHETIC_PERM_ID_BASE) {
        return numeric
    }
    var hash = 0xcbf29ce484222325uL
    for (b in rawRequestIdJson.toByteArray(Charsets.UTF_8)) {
        hash = (hash xor b.toUByte().toULong()) * 0x100000001b3uL
    }
    return hash or SYNTHETIC_UI_PERM_KEY_BIT
}

private fun assignMultiQuestion(
    content: JSONObject,
    primary: List<ElicitationFieldInfo>,
    otherMap: Map<String, ElicitationFieldInfo>,
    ans: String,
) {
    val lines = ans.lines().map { it.trim() }.filter { it.isNotEmpty() }
    val allNumbered = lines.size >= 2 && lines.all { NUMBERED_LINE_RE.containsMatchIn(it) }
    if (allNumbered || lines.size == primary.size) {
        lines.forEachIndexed { idx, line ->
            val m = NUMBERED_LINE_RE.matchEntire(line)
            val targetIdx = m?.groupValues?.get(1)?.toIntOrNull()?.minus(1) ?: idx
            val clean = m?.groupValues?.get(2)?.trim() ?: line
            if (targetIdx in primary.indices) {
                val pf = primary[targetIdx]
                assignField(content, pf, otherMap[pf.name], clean)
            }
        }
        return
    }
    if (ALL_RECOMMENDED_RE.containsMatchIn(ans)) {
        for (pf in primary) {
            matchOptionValue(pf, "recommended")?.let { content.put(pf.name, it) }
        }
        return
    }
    val firstOther = otherMap[primary[0].name]
    if (primary.none { it.required } && firstOther != null) {
        content.put(firstOther.name, ans)
    }
}

private fun assignField(
    content: JSONObject,
    field: ElicitationFieldInfo,
    otherField: ElicitationFieldInfo?,
    rawAnswer: String,
): Boolean {
    val ans = rawAnswer.trim()
    if (ans.isEmpty()) return false
    return when (field.fieldType) {
        "enum" -> assignEnum(content, field, otherField, ans)
        "multi_enum" -> assignMultiEnum(content, field, otherField, ans)
        "boolean" -> parseBoolAnswer(ans)?.also { content.put(field.name, it) } != null
        "integer" -> ans.takeIf { INTEGER_RE.matches(it) }?.toLongOrNull()?.also { content.put(field.name, it) } != null
        "number" -> ans.toDoubleOrNull()?.takeIf { it.isFinite() }?.also { content.put(field.name, it) } != null
        else -> { content.put(field.name, ans); true }
    }
}

private fun assignEnum(
    content: JSONObject,
    field: ElicitationFieldInfo,
    otherField: ElicitationFieldInfo?,
    ans: String,
): Boolean {
    val matched = matchOptionValue(field, ans)
    if (matched != null) {
        content.put(field.name, matched)
        return true
    }
    if (otherField != null) {
        content.put(otherField.name, ans)
        return true
    }
    return false
}

private fun assignMultiEnum(
    content: JSONObject,
    field: ElicitationFieldInfo,
    otherField: ElicitationFieldInfo?,
    ans: String,
): Boolean {
    val parts = ans.split(',', ';').map { it.trim() }.filter { it.isNotEmpty() }
    val matched = parts.mapNotNull { matchOptionValue(field, it) }
    if (matched.isNotEmpty() && matched.size == parts.size) {
        content.put(field.name, JSONArray(matched))
        return true
    }
    if (otherField != null) {
        content.put(otherField.name, ans)
        return true
    }
    return false
}

private fun parseBoolAnswer(ans: String): Boolean? = when (ans.lowercase()) {
    "true", "yes", "y", "1", "on" -> true
    "false", "no", "n", "0", "off" -> false
    else -> null
}

private fun matchPermissionOption(q: UserQuestionInfo, rawAnswer: String): String {
    val field = ElicitationFieldInfo(
        name = "q", title = q.question, description = null, fieldType = "enum", required = false,
        options = q.options.map { ElicitationOptionInfo(it.label, it.label, it.description) },
        defaultValue = null,
    )
    return matchOptionValue(field, rawAnswer) ?: rawAnswer.trim()
}

private fun matchOptionValue(field: ElicitationFieldInfo, rawAnswer: String): String? {
    val ans = rawAnswer.trim()
    val opts = field.options
    if (ans.isEmpty() || opts.isEmpty()) return null
    val low = ans.lowercase()
    opts.firstOrNull { it.value.equals(ans, ignoreCase = true) }?.let { return it.value }
    ans.toIntOrNull()?.let { idx -> if (idx in 1..opts.size) return opts[idx - 1].value }
    if (low == "recommended" || low == "all recommended") {
        opts.firstOrNull { it.label.contains("(recommended)", ignoreCase = true) }?.let { return it.value }
    }
    opts.firstOrNull { it.label.trim().equals(ans, ignoreCase = true) }?.let { return it.value }
    val prefix = opts.filter { it.label.trim().startsWith(ans, ignoreCase = true) }
    return prefix.singleOrNull()?.value
}

private fun parseSchemaFields(schema: JSONObject?): List<ElicitationFieldInfo> {
    val props = schema?.optJSONObject("properties") ?: return emptyList()
    val requiredSet = HashSet<String>()
    val reqArr = schema.optJSONArray("required")
    if (reqArr != null) {
        for (i in 0 until reqArr.length()) reqArr.optSafeString(i).takeIf { it.isNotEmpty() }?.let(requiredSet::add)
    }
    val out = ArrayList<ElicitationFieldInfo>()
    val keys = props.keys()
    while (keys.hasNext() && out.size < 32) {
        val name = keys.next()
        val prop = props.optJSONObject(name) ?: continue
        out.add(parseSchemaField(name, prop, name in requiredSet))
    }
    return out
}

private fun parseSchemaField(name: String, prop: JSONObject, required: Boolean): ElicitationFieldInfo {
    val title = prop.optSafeString("title").trim().ifEmpty { name }.take(512)
    val desc = prop.optSafeString("description").trim().takeIf { it.isNotEmpty() }?.take(512)
    var fieldType = resolveJsonSchemaType(prop.opt("type"))
    val options = if (fieldType == "array") {
        extractSchemaOptions(prop.optJSONObject("items")).also { if (it.isNotEmpty()) fieldType = "multi_enum" }
    } else {
        extractSchemaOptions(prop).also { if (it.isNotEmpty()) fieldType = "enum" }
    }
    val defVal = prop.opt("default")?.takeIf { it !== JSONObject.NULL }?.toString()
    return ElicitationFieldInfo(name, title, desc, fieldType, required, options, defVal)
}

private fun resolveJsonSchemaType(raw: Any?): String = when (raw) {
    is String -> raw.ifBlank { "string" }
    is JSONArray -> (0 until raw.length()).firstNotNullOfOrNull { i ->
        raw.optSafeString(i).takeIf { it.isNotEmpty() && it != "null" }
    } ?: "string"
    else -> "string"
}

private fun extractSchemaOptions(obj: JSONObject?): List<ElicitationOptionInfo> {
    if (obj == null) return emptyList()
    val variants = obj.optJSONArray("oneOf") ?: obj.optJSONArray("anyOf")
    if (variants != null) {
        return buildList {
            for (i in 0 until minOf(variants.length(), 64)) {
                val v = variants.optJSONObject(i) ?: continue
                val c = v.opt("const")?.takeIf { it !== JSONObject.NULL }?.toString() ?: continue
                val label = v.optSafeString("title").trim().ifEmpty { c }.take(512)
                val desc = v.optSafeString("description").trim().takeIf { it.isNotEmpty() }?.take(512)
                add(ElicitationOptionInfo(c, label, desc))
            }
        }
    }
    val enumArr = obj.optJSONArray("enum") ?: return emptyList()
    val names = obj.optJSONArray("enumNames")
    return buildList {
        for (i in 0 until minOf(enumArr.length(), 64)) {
            val v = enumArr.opt(i)?.takeIf { it !== JSONObject.NULL }?.toString() ?: continue
            val lbl = names?.optSafeString(i)?.trim().orEmpty().ifEmpty { v }.take(512)
            add(ElicitationOptionInfo(v, lbl, null))
        }
    }
}

private fun parsePermissionOptions(arr: JSONArray?): List<PermissionOption> {
    if (arr == null) return emptyList()
    return buildList {
        for (i in 0 until arr.length()) {
            val o = arr.optJSONObject(i) ?: continue
            val id = o.optSafeString("optionId").trim().takeIf { it.isNotEmpty() } ?: continue
            val name = o.optSafeString("name").trim().ifEmpty { id }
            val kind = o.optSafeString("kind").trim().takeIf { it.isNotEmpty() }
            add(PermissionOption(id, name, kind))
        }
    }
}

private fun parsePermissionQuestions(arr: JSONArray?): List<UserQuestionInfo> {
    if (arr == null) return emptyList()
    return buildList {
        for (i in 0 until arr.length()) {
            val q = arr.optJSONObject(i) ?: continue
            val text = q.optSafeString("question").trim().takeIf { it.isNotEmpty() } ?: continue
            val header = q.optSafeString("header").trim().takeIf { it.isNotEmpty() }
            val multi = q.optBoolean("multiSelect", false) || q.optBoolean("multi_select", false)
            val opts = parsePermissionQuestionOptions(q.optJSONArray("options"))
            add(UserQuestionInfo(text, header, opts, multi))
        }
    }
}

private fun parsePermissionQuestionOptions(arr: JSONArray?): List<UserQuestionOptionInfo> {
    if (arr == null) return emptyList()
    return buildList {
        for (i in 0 until arr.length()) {
            val raw = arr.opt(i) ?: continue
            if (raw is String && raw.isNotBlank()) {
                add(UserQuestionOptionInfo(raw.trim(), null))
            } else if (raw is JSONObject) {
                val lbl = raw.optSafeString("label").trim().ifEmpty { raw.optSafeString("name").trim() }
                if (lbl.isNotEmpty()) {
                    add(UserQuestionOptionInfo(lbl, raw.optSafeString("description").trim().takeIf { it.isNotEmpty() }))
                }
            }
        }
    }
}

private fun JSONObject.optSafeString(key: String): String =
    if (isNull(key)) "" else optString(key, "")

private fun JSONArray.optSafeString(index: Int): String =
    if (isNull(index)) "" else optString(index, "")
