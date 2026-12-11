package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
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
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.UserQuestionInfo

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun PermissionRequestCard(
    item: TimelineItem.Permission,
    onRespond: (ULong, PermissionOption?, Map<String, String>) -> Unit,
) {
    if (item.questions.isNotEmpty()) {
        AskUserQuestionCard(item = item, onRespond = onRespond)
        return
    }
    val hasRejectOption = item.options.any(::isRejectPermissionOption)
    Card(
        modifier = Modifier.fillMaxWidth(),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.6f)),
        colors = CardDefaults.cardColors(
            containerColor = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.25f),
        ),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = "Permission Requested",
                style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.primary,
            )
            Text(
                text = item.title,
                style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
            )
            if (item.resolvedLabel != null) {
                Text(text = "Decision: ${item.resolvedLabel}", style = MaterialTheme.typography.labelSmall)
            } else {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    item.options.forEach { opt ->
                        if (isRejectPermissionOption(opt)) {
                            OutlinedButton(onClick = { onRespond(item.requestId, opt, emptyMap()) }) {
                                Text(opt.name)
                            }
                        } else {
                            Button(onClick = { onRespond(item.requestId, opt, emptyMap()) }) {
                                Text(opt.name)
                            }
                        }
                    }
                    if (!hasRejectOption) {
                        OutlinedButton(onClick = { onRespond(item.requestId, null, emptyMap()) }) {
                            Text("Deny")
                        }
                    }
                }
            }
        }
    }
}

private fun isRejectPermissionOption(option: PermissionOption): Boolean =
    option.kind?.contains("reject", ignoreCase = true) == true ||
        option.optionId.equals("cancel", ignoreCase = true)

@Composable
private fun AskUserQuestionCard(
    item: TimelineItem.Permission,
    onRespond: (ULong, PermissionOption?, Map<String, String>) -> Unit,
) {
    val submitOption = remember(item.options) {
        item.options.firstOrNull { it.kind?.contains("allow", ignoreCase = true) == true }
            ?: item.options.firstOrNull()
    }
    val cancelOption = remember(item.options) { item.options.firstOrNull(::isRejectPermissionOption) }
    var selectedMap by remember(item.requestId) {
        mutableStateOf(
            item.questions.mapIndexedNotNull { idx, q ->
                val first = q.options.firstOrNull()?.label
                if (!q.multiSelect && first != null) idx to setOf(first) else null
            }.toMap(),
        )
    }
    var customSelected by remember(item.requestId) { mutableStateOf<Set<Int>>(emptySet()) }
    var customTexts by remember(item.requestId) { mutableStateOf<Map<Int, String>>(emptyMap()) }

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
                text = if (item.questions.size == 1) "Question" else "Questions (${item.questions.size})",
                style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.primary,
            )
            if (item.resolvedLabel != null) {
                ResolvedQuestionsSummary(item.questions, item.resolvedLabel)
            } else {
                item.questions.forEachIndexed { qIdx, q ->
                    QuestionSection(
                        question = q,
                        selectedLabels = selectedMap[qIdx].orEmpty(),
                        isCustomSelected = qIdx in customSelected,
                        customText = customTexts[qIdx].orEmpty(),
                        onSelectOption = { label ->
                            if (q.multiSelect) {
                                val cur = selectedMap[qIdx].orEmpty()
                                val next = if (label in cur) cur - label else cur + label
                                selectedMap = selectedMap + (qIdx to next)
                            } else {
                                customSelected = customSelected - qIdx
                                selectedMap = selectedMap + (qIdx to setOf(label))
                            }
                        },
                        onToggleCustom = {
                            if (q.multiSelect) {
                                customSelected = if (qIdx in customSelected) customSelected - qIdx else customSelected + qIdx
                            } else {
                                selectedMap = selectedMap - qIdx
                                customSelected = customSelected + qIdx
                            }
                        },
                        onCustomTextChange = { customTexts = customTexts + (qIdx to it) },
                    )
                }
                val answers = collectQuestionAnswers(item.questions, selectedMap, customSelected, customTexts)
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Button(
                        enabled = answers.isNotEmpty(),
                        onClick = { onRespond(item.requestId, submitOption, answers) },
                    ) {
                        Text(submitOption?.name ?: "Submit")
                    }
                    OutlinedButton(onClick = { onRespond(item.requestId, cancelOption, emptyMap()) }) {
                        Text(cancelOption?.name ?: "Cancel")
                    }
                }
            }
        }
    }
}

private fun collectQuestionAnswers(
    questions: List<UserQuestionInfo>,
    selectedMap: Map<Int, Set<String>>,
    customSelected: Set<Int>,
    customTexts: Map<Int, String>,
): Map<String, String> = buildMap {
    questions.forEachIndexed { idx, q ->
        val picked = selectedMap[idx].orEmpty().toMutableList()
        if (idx in customSelected) {
            val custom = customTexts[idx]?.trim().orEmpty()
            if (custom.isNotEmpty()) picked.add(custom)
        }
        if (picked.isNotEmpty()) {
            put(idx.toString(), if (q.multiSelect) picked.joinToString(", ") else picked.last())
        }
    }
}

@Composable
private fun ResolvedQuestionsSummary(questions: List<UserQuestionInfo>, resolvedLabel: String) {
    questions.forEach { q ->
        Text(
            text = q.question,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
    Text(
        text = "Answered: $resolvedLabel",
        style = MaterialTheme.typography.labelMedium,
        color = MaterialTheme.colorScheme.primary,
    )
}

@Composable
private fun QuestionSection(
    question: UserQuestionInfo,
    selectedLabels: Set<String>,
    isCustomSelected: Boolean,
    customText: String,
    onSelectOption: (String) -> Unit,
    onToggleCustom: () -> Unit,
    onCustomTextChange: (String) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        val headerText = question.header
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
            text = question.question,
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = FontWeight.Medium,
        )
        question.options.forEach { opt ->
            val isSelected = opt.label in selectedLabels && (question.multiSelect || !isCustomSelected)
            QuestionOptionCard(
                label = opt.label,
                description = opt.description,
                multiSelect = question.multiSelect,
                isSelected = isSelected,
                onClick = { onSelectOption(opt.label) },
            )
        }
        QuestionCustomOptionCard(
            multiSelect = question.multiSelect,
            isCustom = isCustomSelected,
            customText = customText,
            onToggleCustom = onToggleCustom,
            onCustomTextChange = onCustomTextChange,
        )
    }
}

@Composable
private fun QuestionOptionCard(
    label: String,
    description: String?,
    multiSelect: Boolean,
    isSelected: Boolean,
    onClick: () -> Unit,
) {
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
        modifier = Modifier.fillMaxWidth().clickable(onClick = onClick),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (multiSelect) {
                Checkbox(checked = isSelected, onCheckedChange = null)
            } else {
                RadioButton(selected = isSelected, onClick = null)
            }
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = label,
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal,
                )
                if (!description.isNullOrBlank()) {
                    Text(
                        text = description,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }
}

@Composable
private fun QuestionCustomOptionCard(
    multiSelect: Boolean,
    isCustom: Boolean,
    customText: String,
    onToggleCustom: () -> Unit,
    onCustomTextChange: (String) -> Unit,
) {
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
        modifier = Modifier.fillMaxWidth().clickable(onClick = onToggleCustom),
    ) {
        Column(modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp)) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (multiSelect) {
                    Checkbox(checked = isCustom, onCheckedChange = null)
                } else {
                    RadioButton(selected = isCustom, onClick = null)
                }
                Text(text = "Other…", style = MaterialTheme.typography.bodyMedium)
            }
            if (isCustom) {
                OutlinedTextField(
                    value = customText,
                    onValueChange = onCustomTextChange,
                    placeholder = { Text("Type your answer…") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth().padding(top = 6.dp),
                )
            }
        }
    }
}
