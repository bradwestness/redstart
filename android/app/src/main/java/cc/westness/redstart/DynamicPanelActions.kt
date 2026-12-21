package cc.westness.redstart

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material3.Button
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import uniffi.redstart_core.CorePanelAction

internal typealias PanelActionTrigger = (
    actionId: String,
    value: String?,
    confirmPrompt: String?,
    onDispatched: (() -> Unit)?,
) -> Unit

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PanelActionsBlock(
    title: String?,
    items: List<CorePanelAction>,
    onTriggerAction: PanelActionTrigger,
) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        BlockSectionTitle(title)
        items.forEach { act ->
            when (act.kind) {
                "input" -> PanelInputActionRow(act, onTriggerAction)
                "pick" -> Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(text = act.label, style = MaterialTheme.typography.labelMedium)
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        act.options.forEach { opt ->
                            FilterChip(
                                selected = false,
                                onClick = { onTriggerAction(act.id, opt.value, act.confirmPrompt, null) },
                                label = { Text(opt.label) },
                            )
                        }
                    }
                }
                else -> OutlinedButton(
                    onClick = { onTriggerAction(act.id, null, act.confirmPrompt, null) },
                ) {
                    if (!act.suggestCommand.isNullOrBlank()) {
                        Icon(
                            imageVector = Icons.Default.Terminal,
                            contentDescription = null,
                            modifier = Modifier.size(16.dp),
                        )
                        Spacer(Modifier.width(6.dp))
                    }
                    Text(act.label)
                }
            }
        }
    }
}

@Composable
private fun PanelInputActionRow(
    act: CorePanelAction,
    onTriggerAction: PanelActionTrigger,
) {
    var text by remember(act.id, act.defaultValue) { mutableStateOf(act.defaultValue.orEmpty()) }
    val submitInput = {
        val trimmed = text.trim()
        if (trimmed.isNotEmpty()) {
            onTriggerAction(act.id, trimmed, act.confirmPrompt) { text = "" }
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(text = act.label, style = MaterialTheme.typography.labelMedium)
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            OutlinedTextField(
                value = text,
                onValueChange = { text = it },
                placeholder = { Text(act.placeholder ?: "Enter value…") },
                singleLine = true,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                keyboardActions = KeyboardActions(onSend = { submitInput() }),
                modifier = Modifier.weight(1f),
            )
            Button(
                onClick = submitInput,
                enabled = text.isNotBlank(),
            ) {
                Text(act.submitLabel ?: "Submit")
            }
        }
    }
}
