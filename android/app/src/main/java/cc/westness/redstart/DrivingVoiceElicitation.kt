package cc.westness.redstart

import org.json.JSONObject
import uniffi.redstart_core.ElicitationFieldInfo
import uniffi.redstart_core.PermissionOption

private const val MAX_VOICE_CHOICES = 5
private const val MAX_SPOKEN_PROMPT_CHARS = 120
private const val MAX_SPOKEN_OPTION_CHARS = 48

private val MULTI_SPACE_RE = Regex("\\s+")
private val OPTION_NUMBER_RE = Regex("\\b(?:option|choice|number)?\\s*([1-5])\\b")
private val CLEAN_MARKDOWN_RE = Regex("[*_~#\\[\\]]")

private val REPEAT_PHRASES = setOf(
    "repeat", "say that again", "repeat that", "say again", "pardon", "what", "what was that",
)
private val CANCEL_CHOICE_PHRASES = setOf(
    "cancel", "cancel that", "cancel it", "cancel this", "cancel please", "please cancel", "no cancel", "just cancel",
    "decline", "decline that", "decline it", "decline this", "decline please", "please decline", "no decline",
    "skip", "skip that", "skip it", "skip this", "skip please", "please skip", "no skip",
    "never mind", "never mind that", "nevermind", "nevermind that", "no never mind", "no nevermind",
    "abort", "abort that", "abort it", "abort this", "abort please", "please abort", "no abort",
    "stop", "stop that", "stop it", "please stop",
)

private val ORDINAL_WORDS = mapOf(
    "one" to 1, "first" to 1, "option one" to 1, "number one" to 1, "choice one" to 1, "the first" to 1, "first one" to 1,
    "two" to 2, "second" to 2, "option two" to 2, "number two" to 2, "choice two" to 2, "the second" to 2, "second one" to 2,
    "three" to 3, "third" to 3, "option three" to 3, "number three" to 3, "choice three" to 3, "the third" to 3, "third one" to 3,
    "four" to 4, "fourth" to 4, "option four" to 4, "number four" to 4, "choice four" to 4, "the fourth" to 4, "fourth one" to 4,
    "five" to 5, "fifth" to 5, "option five" to 5, "number five" to 5, "choice five" to 5, "the fifth" to 5, "fifth one" to 5,
)

internal data class SpokenChoiceOption(
    val index: Int,
    val label: String,
    val value: String,
)

internal sealed interface DrivingChoiceTarget {
    data class PermissionQuestion(
        val requestId: ULong,
        val approveOption: PermissionOption?,
        val denyOption: PermissionOption?,
    ) : DrivingChoiceTarget

    data class ElicitationField(
        val requestIdJson: String,
        val fieldName: String,
        val isBoolean: Boolean,
    ) : DrivingChoiceTarget
}

internal sealed interface DrivingInteractivePlan {
    val itemKey: String

    data class PermissionApproval(
        override val itemKey: String,
        val requestId: ULong,
        val title: String,
        val allowOnceOption: PermissionOption?,
        val allowAlwaysOption: PermissionOption?,
        val denyOption: PermissionOption?,
    ) : DrivingInteractivePlan

    data class SingleChoiceQuestion(
        override val itemKey: String,
        val target: DrivingChoiceTarget,
        val promptText: String,
        val options: List<SpokenChoiceOption>,
    ) : DrivingInteractivePlan

    data class ScreenOnly(
        override val itemKey: String,
        val reason: String,
    ) : DrivingInteractivePlan
}

internal sealed interface DrivingVoiceAnswer {
    data class ResolvePermission(
        val requestId: ULong,
        val option: PermissionOption?,
        val answers: Map<String, String> = emptyMap(),
        val spokenConfirmation: String,
    ) : DrivingVoiceAnswer

    data class ResolveElicitation(
        val requestIdJson: String,
        val action: String,
        val contentJson: String?,
        val spokenConfirmation: String,
    ) : DrivingVoiceAnswer

    data object RepeatPrompt : DrivingVoiceAnswer
    data object Unrecognized : DrivingVoiceAnswer
}

/**
 * Pure hands-free classifier, prompt formatter, and voice-answer parser for Driving Mode
 * permissions and elicitations. Keeps sensitive, URL, and multi-field inputs screen-only.
 */
internal object DrivingVoiceElicitation {
    fun interactiveItemKey(item: TimelineItem): String? = when (item) {
        is TimelineItem.Permission -> "p:${item.rawRequestIdJson}"
        is TimelineItem.Elicitation -> "e:${item.requestIdJson}"
        else -> null
    }

    fun latestUnresolvedInteractiveItem(items: List<TimelineItem>): TimelineItem? =
        items.lastOrNull { item ->
            when (item) {
                is TimelineItem.Permission -> item.resolvedLabel == null
                is TimelineItem.Elicitation -> item.resolvedLabel == null
                else -> false
            }
        }

    fun classify(item: TimelineItem): DrivingInteractivePlan? = when (item) {
        is TimelineItem.Permission -> if (item.resolvedLabel != null) null else classifyPermission(item)
        is TimelineItem.Elicitation -> if (item.resolvedLabel != null) null else classifyElicitation(item)
        else -> null
    }

    fun formatSpokenPrompt(plan: DrivingInteractivePlan): String = when (plan) {
        is DrivingInteractivePlan.ScreenOnly ->
            "This needs your screen when it's safe to pull over."
        is DrivingInteractivePlan.PermissionApproval -> {
            val title = cleanSpokenSegment(plan.title, MAX_SPOKEN_PROMPT_CHARS).ifEmpty { "an action" }
            val choices = buildList {
                if (plan.allowOnceOption != null) add("allow")
                if (plan.allowAlwaysOption != null) add("allow always")
                if (plan.denyOption != null) add("deny")
            }
            val cue = formatChoiceList(choices.ifEmpty { listOf("allow", "deny") })
            "Permission requested: $title. Say $cue."
        }
        is DrivingInteractivePlan.SingleChoiceQuestion -> {
            val q = cleanSpokenSegment(plan.promptText, MAX_SPOKEN_PROMPT_CHARS).ifEmpty { "Choose an option" }
            val isBool = plan.target is DrivingChoiceTarget.ElicitationField && plan.target.isBoolean
            if (isBool) {
                "$q. Say yes, no, or cancel."
            } else {
                val spokenOpts = plan.options.joinToString(". ") { opt ->
                    "${opt.index}: ${cleanSpokenSegment(opt.label, MAX_SPOKEN_OPTION_CHARS)}"
                }
                "$q. $spokenOpts. Say the option number or name, or say cancel."
            }
        }
    }

    fun formatRetryHint(plan: DrivingInteractivePlan): String = when (plan) {
        is DrivingInteractivePlan.PermissionApproval ->
            if (plan.allowAlwaysOption != null) {
                "Didn't catch that. Say allow, allow always, or deny."
            } else {
                "Didn't catch that. Say allow or deny."
            }
        is DrivingInteractivePlan.SingleChoiceQuestion -> {
            val isBool = plan.target is DrivingChoiceTarget.ElicitationField && plan.target.isBoolean
            if (isBool) {
                "Didn't catch that. Say yes, no, or cancel."
            } else {
                "Didn't catch that. Say a number from 1 to ${plan.options.size}, or say cancel."
            }
        }
        is DrivingInteractivePlan.ScreenOnly ->
            "Handle this on screen when it's safe to pull over."
    }

    fun parseVoiceAnswer(plan: DrivingInteractivePlan, rawTranscript: String): DrivingVoiceAnswer {
        val norm = DrivingVoiceSafety.normalizeSpoken(rawTranscript)
        if (norm.isEmpty()) return DrivingVoiceAnswer.Unrecognized
        if (norm in REPEAT_PHRASES) return DrivingVoiceAnswer.RepeatPrompt
        return when (plan) {
            is DrivingInteractivePlan.ScreenOnly -> DrivingVoiceAnswer.Unrecognized
            is DrivingInteractivePlan.PermissionApproval -> parsePermissionApproval(plan, norm)
            is DrivingInteractivePlan.SingleChoiceQuestion -> parseSingleChoiceAnswer(plan, norm)
        }
    }

    private fun classifyPermission(item: TimelineItem.Permission): DrivingInteractivePlan {
        val key = "p:${item.rawRequestIdJson}"
        if (DrivingVoiceSafety.containsSensitiveText(item.title) ||
            item.options.any { DrivingVoiceSafety.containsSensitiveText(it.name) }
        ) {
            return DrivingInteractivePlan.ScreenOnly(key, "sensitive permission")
        }
        if (item.questions.isNotEmpty()) {
            return classifyPermissionQuestions(item, key)
        }
        val allowOnce = DrivingVoiceSafety.findAllowOnceOption(item.options)
        val allowAlways = DrivingVoiceSafety.findAllowAlwaysOption(item.options)
        val deny = DrivingVoiceSafety.findDenyOption(item.options)
        if (allowOnce == null && allowAlways == null && deny == null) {
            return DrivingInteractivePlan.ScreenOnly(key, "unrecognized permission options")
        }
        return DrivingInteractivePlan.PermissionApproval(
            itemKey = key,
            requestId = item.requestId,
            title = item.title,
            allowOnceOption = allowOnce,
            allowAlwaysOption = allowAlways,
            denyOption = deny,
        )
    }

    private fun classifyPermissionQuestions(
        item: TimelineItem.Permission,
        key: String,
    ): DrivingInteractivePlan {
        if (item.questions.size != 1) {
            return DrivingInteractivePlan.ScreenOnly(key, "multi-question prompt")
        }
        val q = item.questions[0]
        if (q.multiSelect || q.options.isEmpty() || q.options.size > MAX_VOICE_CHOICES) {
            return DrivingInteractivePlan.ScreenOnly(key, "complex question")
        }
        if (DrivingVoiceSafety.containsSensitiveText(q.question) ||
            DrivingVoiceSafety.containsSensitiveText(q.header.orEmpty()) ||
            q.options.any {
                DrivingVoiceSafety.containsSensitiveText(it.label) ||
                    DrivingVoiceSafety.containsSensitiveText(it.description.orEmpty())
            }
        ) {
            return DrivingInteractivePlan.ScreenOnly(key, "sensitive question")
        }
        val approveOpt = DrivingVoiceSafety.findAllowOnceOption(item.options)
            ?: return DrivingInteractivePlan.ScreenOnly(key, "no safe single-use approve option")
        val denyOpt = DrivingVoiceSafety.findDenyOption(item.options)
        val choices = q.options.mapIndexed { idx, opt ->
            SpokenChoiceOption(index = idx + 1, label = opt.label, value = opt.label)
        }
        return DrivingInteractivePlan.SingleChoiceQuestion(
            itemKey = key,
            target = DrivingChoiceTarget.PermissionQuestion(
                requestId = item.requestId,
                approveOption = approveOpt,
                denyOption = denyOpt,
            ),
            promptText = q.question,
            options = choices,
        )
    }

    private fun classifyElicitation(item: TimelineItem.Elicitation): DrivingInteractivePlan {
        val key = "e:${item.requestIdJson}"
        if (!item.mode.equals("form", ignoreCase = true) || !item.url.isNullOrBlank()) {
            return DrivingInteractivePlan.ScreenOnly(key, "non-form elicitation")
        }
        if (DrivingVoiceSafety.containsSensitiveText(item.message) || item.fields.any(::isSensitiveField)) {
            return DrivingInteractivePlan.ScreenOnly(key, "sensitive elicitation")
        }
        val (primaryFields, companionFields) = partitionPrimaryFields(item.fields)
        if (primaryFields.size != 1 || companionFields.any { it.required }) {
            return DrivingInteractivePlan.ScreenOnly(key, "multi-field form")
        }
        val field = primaryFields[0]
        val prompt = item.message.ifBlank { field.title }
        return when (field.fieldType) {
            "boolean" -> DrivingInteractivePlan.SingleChoiceQuestion(
                itemKey = key,
                target = DrivingChoiceTarget.ElicitationField(
                    requestIdJson = item.requestIdJson,
                    fieldName = field.name,
                    isBoolean = true,
                ),
                promptText = prompt,
                options = listOf(
                    SpokenChoiceOption(index = 1, label = "Yes", value = "true"),
                    SpokenChoiceOption(index = 2, label = "No", value = "false"),
                ),
            )
            "enum" -> {
                if (field.options.isEmpty() || field.options.size > MAX_VOICE_CHOICES) {
                    return DrivingInteractivePlan.ScreenOnly(key, "too many options")
                }
                DrivingInteractivePlan.SingleChoiceQuestion(
                    itemKey = key,
                    target = DrivingChoiceTarget.ElicitationField(
                        requestIdJson = item.requestIdJson,
                        fieldName = field.name,
                        isBoolean = false,
                    ),
                    promptText = prompt,
                    options = field.options.mapIndexed { idx, opt ->
                        SpokenChoiceOption(index = idx + 1, label = opt.label, value = opt.value)
                    },
                )
            }
            else -> DrivingInteractivePlan.ScreenOnly(key, "free-form input")
        }
    }

    private fun parsePermissionApproval(
        plan: DrivingInteractivePlan.PermissionApproval,
        norm: String,
    ): DrivingVoiceAnswer {
        if (DrivingVoiceSafety.isDenyUtterance(norm)) {
            return DrivingVoiceAnswer.ResolvePermission(
                requestId = plan.requestId,
                option = plan.denyOption,
                spokenConfirmation = "Denied.",
            )
        }
        if (DrivingVoiceSafety.isAllowAlwaysUtterance(norm)) {
            val opt = plan.allowAlwaysOption ?: plan.allowOnceOption
                ?: return DrivingVoiceAnswer.Unrecognized
            val confirmation = if (opt == plan.allowAlwaysOption) "Allowed always." else "Allowed."
            return DrivingVoiceAnswer.ResolvePermission(
                requestId = plan.requestId,
                option = opt,
                spokenConfirmation = confirmation,
            )
        }
        if (DrivingVoiceSafety.isAllowOnceUtterance(norm)) {
            // Safety: ambiguous "yes" or "allow" never escalates to allow_always when allow_once exists.
            val opt = plan.allowOnceOption ?: return DrivingVoiceAnswer.Unrecognized
            return DrivingVoiceAnswer.ResolvePermission(
                requestId = plan.requestId,
                option = opt,
                spokenConfirmation = "Allowed.",
            )
        }
        return DrivingVoiceAnswer.Unrecognized
    }

    private fun parseSingleChoiceAnswer(
        plan: DrivingInteractivePlan.SingleChoiceQuestion,
        norm: String,
    ): DrivingVoiceAnswer {
        if (isCancelChoiceUtterance(norm)) {
            return buildCancelChoiceAnswer(plan.target)
        }
        val matched = matchChoiceOption(plan, norm) ?: return DrivingVoiceAnswer.Unrecognized
        return when (val target = plan.target) {
            is DrivingChoiceTarget.PermissionQuestion -> DrivingVoiceAnswer.ResolvePermission(
                requestId = target.requestId,
                option = target.approveOption,
                answers = mapOf("0" to matched.value),
                spokenConfirmation = "Selected ${cleanSpokenSegment(matched.label, MAX_SPOKEN_OPTION_CHARS)}.",
            )
            is DrivingChoiceTarget.ElicitationField -> {
                val payload = JSONObject().apply {
                    if (target.isBoolean) {
                        put(target.fieldName, matched.value == "true")
                    } else {
                        put(target.fieldName, matched.value)
                    }
                }
                DrivingVoiceAnswer.ResolveElicitation(
                    requestIdJson = target.requestIdJson,
                    action = "accept",
                    contentJson = payload.toString(),
                    spokenConfirmation = "Selected ${cleanSpokenSegment(matched.label, MAX_SPOKEN_OPTION_CHARS)}.",
                )
            }
        }
    }

    private fun buildCancelChoiceAnswer(target: DrivingChoiceTarget): DrivingVoiceAnswer = when (target) {
        is DrivingChoiceTarget.PermissionQuestion -> DrivingVoiceAnswer.ResolvePermission(
            requestId = target.requestId,
            option = target.denyOption,
            spokenConfirmation = "Cancelled.",
        )
        is DrivingChoiceTarget.ElicitationField -> DrivingVoiceAnswer.ResolveElicitation(
            requestIdJson = target.requestIdJson,
            action = "cancel",
            contentJson = null,
            spokenConfirmation = "Cancelled.",
        )
    }

    private fun matchChoiceOption(
        plan: DrivingInteractivePlan.SingleChoiceQuestion,
        norm: String,
    ): SpokenChoiceOption? {
        if (plan.target is DrivingChoiceTarget.ElicitationField && plan.target.isBoolean) {
            if (DrivingVoiceSafety.isBooleanFalseUtterance(norm)) return plan.options.firstOrNull { it.value == "false" }
            if (DrivingVoiceSafety.isBooleanTrueUtterance(norm)) return plan.options.firstOrNull { it.value == "true" }
        }
        ORDINAL_WORDS[norm]?.let { idx ->
            return plan.options.firstOrNull { it.index == idx }
        }
        OPTION_NUMBER_RE.matchEntire(norm)?.groupValues?.get(1)?.toIntOrNull()?.let { idx ->
            return plan.options.firstOrNull { it.index == idx }
        }
        return matchChoiceByLabel(plan.options, norm)
    }

    private fun matchChoiceByLabel(options: List<SpokenChoiceOption>, norm: String): SpokenChoiceOption? {
        if (norm == "recommended" || norm == "use recommended") {
            options.firstOrNull { it.label.contains("recommended", ignoreCase = true) }?.let { return it }
        }
        options.firstOrNull { DrivingVoiceSafety.normalizeSpoken(it.label) == norm }?.let { return it }
        if (norm.length < 3) return null
        return options.filter { DrivingVoiceSafety.normalizeSpoken(it.label).startsWith(norm) }.singleOrNull()
            ?: options.filter { opt ->
                DrivingVoiceSafety.normalizeSpoken(opt.label).split(' ').any { it == norm }
            }.singleOrNull()
    }

    private fun isCancelChoiceUtterance(norm: String): Boolean = norm in CANCEL_CHOICE_PHRASES

    private fun partitionPrimaryFields(
        fields: List<ElicitationFieldInfo>,
    ): Pair<List<ElicitationFieldInfo>, List<ElicitationFieldInfo>> {
        val names = fields.mapTo(HashSet()) { it.name }
        val primary = ArrayList<ElicitationFieldInfo>()
        val companions = ArrayList<ElicitationFieldInfo>()
        for (field in fields) {
            if (field.name.endsWith("_other") && names.contains(field.name.removeSuffix("_other"))) {
                companions.add(field)
            } else {
                primary.add(field)
            }
        }
        return primary to companions
    }

    private fun isSensitiveField(field: ElicitationFieldInfo): Boolean =
        DrivingVoiceSafety.containsSensitiveText(field.name) ||
            DrivingVoiceSafety.containsSensitiveText(field.title) ||
            DrivingVoiceSafety.containsSensitiveText(field.description.orEmpty()) ||
            field.options.any {
                DrivingVoiceSafety.containsSensitiveText(it.label) ||
                    DrivingVoiceSafety.containsSensitiveText(it.value) ||
                    DrivingVoiceSafety.containsSensitiveText(it.description.orEmpty())
            }

    private fun cleanSpokenSegment(raw: String, maxChars: Int): String =
        raw.replace("`", "")
            .replace(CLEAN_MARKDOWN_RE, " ")
            .replace(MULTI_SPACE_RE, " ")
            .trim()
            .take(maxChars)
            .trimEnd('.', ':', ',', ';', ' ')

    private fun formatChoiceList(choices: List<String>): String = when (choices.size) {
        0 -> ""
        1 -> choices[0]
        2 -> "${choices[0]} or ${choices[1]}"
        else -> "${choices.dropLast(1).joinToString(", ")}, or ${choices.last()}"
    }
}
