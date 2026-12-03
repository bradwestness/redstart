package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp

/**
 * Recognizes interactive question tools across ACP agents:
 * - Antigravity (`ask_question`)
 * - Claude Code / Qwen (`AskUserQuestion`, `ask_user_question`)
 * - Codex (`request_user_input`)
 * - OpenCode (`question`)
 */
internal fun isAskQuestionToolTitle(title: String): Boolean {
    val low = title.trim().lowercase()
    return low.contains("ask_question") ||
        low.contains("ask_user_question") ||
        low.contains("askuserquestion") ||
        low.contains("request_user_input") ||
        low == "question" ||
        low == "run question"
}

/**
 * Parses question payloads from either raw JSON or `redstart-protocol`'s `Key: Value` YAML lines.
 */
internal fun parseAskQuestionDetail(detail: String?): List<WellKnownToolView.QuestionPrompt.QuestionItem>? {
    val trimmed = detail?.trim()?.takeIf { it.isNotEmpty() } ?: return null

    // 1. JSON payload (`rawInput` / `rawOutput`)
    if (trimmed.startsWith("{")) {
        val core = trimmed
            .removeSuffix("\n… (truncated)")
            .removeSuffix("\n... (truncated)")
            .removeSuffix("... (truncated)")
            .trim()
        val obj = parseJsonValue(core) as? Map<*, *>
        val arr = obj?.get("questions") as? List<*>
        if (arr != null && arr.isNotEmpty()) {
            val out = buildList {
                for (rawQ in arr) {
                    val qObj = rawQ as? Map<*, *> ?: continue
                    val qText = (qObj["question"] as? String)?.trim().orEmpty()
                    if (qText.isEmpty()) continue
                    val header = (qObj["header"] as? String)?.trim()?.takeIf { it.isNotEmpty() }
                    val multi = (qObj["is_multi_select"] as? Boolean)
                        ?: (qObj["multiSelect"] as? Boolean)
                        ?: (qObj["multi_select"] as? Boolean)
                        ?: (qObj["multiple"] as? Boolean)
                        ?: false
                    val rawOpts = qObj["options"] as? List<*> ?: emptyList<Any?>()
                    val opts = buildList {
                        for (rawOpt in rawOpts) {
                            when (rawOpt) {
                                is String -> rawOpt.trim().takeIf { it.isNotEmpty() }?.let {
                                    add(WellKnownToolView.QuestionPrompt.OptionItem(label = it))
                                }
                                is Map<*, *> -> {
                                    val lbl = (rawOpt["label"] as? String ?: rawOpt["name"] as? String)?.trim().orEmpty()
                                    val desc = (rawOpt["description"] as? String)?.trim()?.takeIf { it.isNotEmpty() }
                                    if (lbl.isNotEmpty()) {
                                        add(WellKnownToolView.QuestionPrompt.OptionItem(label = lbl, description = desc))
                                    }
                                }
                            }
                        }
                    }
                    add(
                        WellKnownToolView.QuestionPrompt.QuestionItem(
                            question = qText,
                            header = header,
                            options = opts,
                            multiSelect = multi,
                        ),
                    )
                }
            }
            if (out.isNotEmpty()) return out
        }
    }

    // 2. Structured KV lines emitted by redstart-protocol
    val questions = mutableListOf<WellKnownToolView.QuestionPrompt.QuestionItem>()
    var curQuestion: String? = null
    var curHeader: String? = null
    var curMulti = false
    var curOptions = mutableListOf<WellKnownToolView.QuestionPrompt.OptionItem>()
    var inOptionsList = false
    var itemDashIndent = -1

    fun flushQuestion() {
        val qText = curQuestion?.trim()?.takeIf { it.isNotEmpty() }
        if (qText != null) {
            questions.add(
                WellKnownToolView.QuestionPrompt.QuestionItem(
                    question = qText,
                    header = curHeader?.takeIf { it.isNotBlank() },
                    options = curOptions.toList(),
                    multiSelect = curMulti,
                ),
            )
        }
        curQuestion = null
        curHeader = null
        curMulti = false
        curOptions = mutableListOf()
        inOptionsList = false
    }

    fun applyQuestionField(keyRaw: String, valRaw: String) {
        val k = keyRaw.trim().lowercase()
        val v = valRaw.trim()
        when (k) {
            "question" -> {
                inOptionsList = false
                curQuestion = v
            }
            "header" -> {
                inOptionsList = false
                curHeader = v
            }
            "is_multi_select", "multiselect", "multi_select", "multiple" -> {
                inOptionsList = false
                curMulti = v.equals("true", ignoreCase = true)
            }
            "options" -> {
                inOptionsList = true
            }
            else -> {
                inOptionsList = false
            }
        }
    }

    for (rawLine in trimmed.lines()) {
        val indent = rawLine.indexOfFirst { !it.isWhitespace() }.let { if (it < 0) rawLine.length else it }
        val s = rawLine.trim()
        if (s.isEmpty() || s == "questions:") continue

        if (s.startsWith("- ")) {
            val rest = s.removePrefix("- ").trim()
            if (inOptionsList && (itemDashIndent < 0 || indent > itemDashIndent)) {
                val optColon = rest.indexOf(':')
                if (optColon in 1..20) {
                    val optKey = rest.substring(0, optColon).trim().lowercase()
                    val optVal = rest.substring(optColon + 1).trim()
                    if (optKey == "label" || optKey == "name") {
                        curOptions.add(WellKnownToolView.QuestionPrompt.OptionItem(label = optVal))
                        continue
                    }
                }
                if (rest.isNotEmpty()) {
                    curOptions.add(WellKnownToolView.QuestionPrompt.OptionItem(label = rest))
                }
                continue
            }
            if (itemDashIndent < 0) itemDashIndent = indent
            if (indent <= itemDashIndent) {
                flushQuestion()
                val colon = rest.indexOf(':')
                if (colon > 0) {
                    applyQuestionField(rest.substring(0, colon), rest.substring(colon + 1))
                }
                continue
            }
        }

        if (inOptionsList && itemDashIndent >= 0 && indent > itemDashIndent + 2) {
            val colon = s.indexOf(':')
            if (colon in 1..20) {
                val optKey = s.substring(0, colon).trim().lowercase()
                val optVal = s.substring(colon + 1).trim()
                if (optKey == "description" && curOptions.isNotEmpty()) {
                    val last = curOptions.removeAt(curOptions.lastIndex)
                    curOptions.add(last.copy(description = optVal))
                    continue
                } else if ((optKey == "label" || optKey == "name") && optVal.isNotEmpty()) {
                    curOptions.add(WellKnownToolView.QuestionPrompt.OptionItem(label = optVal))
                    continue
                }
            }
        }

        val colon = s.indexOf(':')
        if (colon > 0) {
            applyQuestionField(s.substring(0, colon), s.substring(colon + 1))
        }
    }
    flushQuestion()
    return questions.takeIf { it.isNotEmpty() }
}

@Composable
internal fun ToolAskQuestionCard(
    toolCallId: String,
    questions: List<WellKnownToolView.QuestionPrompt.QuestionItem>,
    onSubmit: (String) -> Unit,
) {
    var selectedMap by remember(toolCallId) {
        mutableStateOf<Map<Int, Set<String>>>(
            questions.mapIndexedNotNull { idx, q ->
                val first = q.options.firstOrNull()?.label
                if (!q.multiSelect && first != null) idx to setOf(first) else null
            }.toMap(),
        )
    }
    var customSelected by remember(toolCallId) { mutableStateOf<Set<Int>>(emptySet()) }
    var customTexts by remember(toolCallId) { mutableStateOf<Map<Int, String>>(emptyMap()) }
    var submittedAnswer by remember(toolCallId) { mutableStateOf<String?>(null) }

    fun buildReplyText(): String {
        val parts = mutableListOf<String>()
        questions.forEachIndexed { idx, q ->
            val picked = selectedMap[idx].orEmpty().toMutableList()
            if (idx in customSelected) {
                val custom = customTexts[idx]?.trim().orEmpty()
                if (custom.isNotEmpty()) picked.add(custom)
            }
            if (picked.isNotEmpty()) {
                val ans = if (q.multiSelect) picked.joinToString(", ") else picked.last()
                if (questions.size == 1) {
                    parts.add(ans)
                } else {
                    parts.add("${idx + 1}. $ans")
                }
            }
        }
        return parts.joinToString("\n")
    }

    Card(
        modifier = Modifier.fillMaxWidth(),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.65f)),
        colors = CardDefaults.cardColors(
            containerColor = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.22f),
        ),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                text = if (questions.size == 1) "Question" else "Questions (${questions.size})",
                style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.primary,
            )

            if (submittedAnswer != null) {
                questions.forEach { q ->
                    Text(
                        text = q.question,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Text(
                    text = "Sent: $submittedAnswer",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                )
            } else {
                questions.forEachIndexed { qIdx, q ->
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        val headerText = q.header
                        if (!headerText.isNullOrBlank()) {
                            Surface(
                                shape = RoundedCornerShape(6.dp),
                                color = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.7f),
                            ) {
                                Text(
                                    text = headerText,
                                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                    color = MaterialTheme.colorScheme.onSecondaryContainer,
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                                )
                            }
                        }
                        Text(
                            text = q.question,
                            style = MaterialTheme.typography.bodyMedium,
                            fontWeight = FontWeight.Medium,
                        )
                        q.options.forEach { opt ->
                            val isSelected = opt.label in selectedMap[qIdx].orEmpty() && (q.multiSelect || qIdx !in customSelected)
                            val isRecommended = opt.label.startsWith("(Recommended)", ignoreCase = true)
                            val cleanLabel = if (isRecommended) {
                                opt.label.removePrefix("(Recommended)").removePrefix("(recommended)").trim()
                            } else {
                                opt.label
                            }
                            Surface(
                                shape = RoundedCornerShape(10.dp),
                                color = if (isSelected) {
                                    MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.55f)
                                } else {
                                    MaterialTheme.colorScheme.surface.copy(alpha = 0.55f)
                                },
                                border = BorderStroke(
                                    width = if (isSelected) 1.5.dp else 1.dp,
                                    color = if (isSelected) {
                                        MaterialTheme.colorScheme.primary
                                    } else {
                                        MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f)
                                    },
                                ),
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable {
                                        if (q.multiSelect) {
                                            val cur = selectedMap[qIdx].orEmpty()
                                            val next = if (opt.label in cur) cur - opt.label else cur + opt.label
                                            selectedMap = selectedMap + (qIdx to next)
                                        } else {
                                            customSelected = customSelected - qIdx
                                            selectedMap = selectedMap + (qIdx to setOf(opt.label))
                                        }
                                    },
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp),
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    if (q.multiSelect) {
                                        Checkbox(checked = isSelected, onCheckedChange = null)
                                    } else {
                                        RadioButton(selected = isSelected, onClick = null)
                                    }
                                    Column(modifier = Modifier.weight(1f)) {
                                        if (isRecommended) {
                                            Text(
                                                text = "RECOMMENDED",
                                                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                                color = MaterialTheme.colorScheme.primary,
                                            )
                                        }
                                        Text(
                                            text = cleanLabel,
                                            style = MaterialTheme.typography.bodyMedium,
                                            fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                                        )
                                        opt.description?.takeIf { it.isNotBlank() }?.let { optDesc ->
                                            Text(
                                                text = optDesc,
                                                style = MaterialTheme.typography.bodySmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            )
                                        }
                                    }
                                }
                            }
                        }

                        val isCustom = qIdx in customSelected
                        Surface(
                            shape = RoundedCornerShape(10.dp),
                            color = if (isCustom) {
                                MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.55f)
                            } else {
                                MaterialTheme.colorScheme.surface.copy(alpha = 0.55f)
                            },
                            border = BorderStroke(
                                width = if (isCustom) 1.5.dp else 1.dp,
                                color = if (isCustom) {
                                    MaterialTheme.colorScheme.primary
                                } else {
                                    MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.6f)
                                },
                            ),
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable {
                                    if (q.multiSelect) {
                                        customSelected = if (isCustom) customSelected - qIdx else customSelected + qIdx
                                    } else {
                                        selectedMap = selectedMap - qIdx
                                        customSelected = customSelected + qIdx
                                    }
                                },
                        ) {
                            Column(modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp)) {
                                Row(
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    if (q.multiSelect) {
                                        Checkbox(checked = isCustom, onCheckedChange = null)
                                    } else {
                                        RadioButton(selected = isCustom, onClick = null)
                                    }
                                    Text(
                                        text = "Other…",
                                        style = MaterialTheme.typography.bodyMedium,
                                    )
                                }
                                if (isCustom) {
                                    OutlinedTextField(
                                        value = customTexts[qIdx].orEmpty(),
                                        onValueChange = { customTexts = customTexts + (qIdx to it) },
                                        placeholder = { Text("Type your answer…") },
                                        singleLine = true,
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .padding(top = 6.dp),
                                    )
                                }
                            }
                        }
                    }
                }

                val replyText = buildReplyText()
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Button(
                        enabled = replyText.isNotBlank(),
                        onClick = {
                            submittedAnswer = replyText
                            onSubmit(replyText)
                        },
                    ) {
                        Text("Send Answer")
                    }
                }
            }
        }
    }
}
