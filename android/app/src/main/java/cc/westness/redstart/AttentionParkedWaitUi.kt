package cc.westness.redstart

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Send
import androidx.compose.material.icons.rounded.AccountTree
import androidx.compose.material.icons.rounded.Bedtime
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.QuestionAnswer
import androidx.compose.material.icons.rounded.Sensors
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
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
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.unit.dp

data class ParkedWaitActionRequest(
    val action: String,
    val approved: Boolean? = null,
    val text: String? = null,
    val selectedOption: String? = null,
)

internal fun parkedWaitKindIcon(item: AttentionItemUi): ImageVector = when (item.parkedWait?.waitKind) {
    "human" -> Icons.Rounded.QuestionAnswer
    "timer" -> Icons.Rounded.Bedtime
    "children" -> Icons.Rounded.AccountTree
    else -> Icons.Rounded.Sensors
}

internal fun parkedWaitKindLabel(item: AttentionItemUi): String = when (item.parkedWait?.waitKind) {
    "human" -> "Waiting for you"
    "timer" -> "Sleeping"
    "event" -> "Waiting for event"
    "children" -> "Waiting on sub-agents"
    else -> "Parked run"
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ParkedWaitMetadataChips(wait: AttentionParkedWaitUi) {
    val countdown = wait.wakeAtMs?.let { formatWakeCountdown(it, System.currentTimeMillis()) }
    if (wait.topic.isNullOrBlank() && countdown == null && !wait.hibernated) return
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        wait.topic?.takeIf { it.isNotBlank() }?.let { topic ->
            AttentionAgentChip(
                label = topic,
                contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        countdown?.let { cd ->
            AttentionAgentChip(
                label = cd,
                contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (wait.hibernated) {
            AttentionAgentChip(
                label = "hibernated",
                contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
internal fun ParkedWaitInlineButtons(
    wait: AttentionParkedWaitUi?,
    compact: Boolean,
    enabled: Boolean,
    btnPadding: PaddingValues,
    onResolve: (ParkedWaitActionRequest) -> Unit,
) {
    if (wait == null) return
    if (wait.waitKind == "human") {
        HumanParkedWaitButtons(
            wait = wait,
            compact = compact,
            enabled = enabled,
            btnPadding = btnPadding,
            onResolve = onResolve,
        )
        return
    }
    Button(
        onClick = { onResolve(ParkedWaitActionRequest(action = "wake")) },
        enabled = enabled,
        contentPadding = btnPadding,
    ) {
        Icon(Icons.Rounded.PlayArrow, contentDescription = null, modifier = Modifier.size(14.dp))
        Spacer(Modifier.width(4.dp))
        Text("Wake now", style = MaterialTheme.typography.labelMedium)
    }
    if (!compact) {
        OutlinedButton(
            onClick = { onResolve(ParkedWaitActionRequest(action = "cancel")) },
            enabled = enabled,
            contentPadding = btnPadding,
            colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.error),
        ) { Text("Cancel", style = MaterialTheme.typography.labelMedium) }
    }
}

@Composable
private fun HumanParkedWaitButtons(
    wait: AttentionParkedWaitUi,
    compact: Boolean,
    enabled: Boolean,
    btnPadding: PaddingValues,
    onResolve: (ParkedWaitActionRequest) -> Unit,
) {
    val mode = wait.inputKind ?: "confirm"
    when {
        mode == "choice" && wait.options.isNotEmpty() -> {
            wait.options.take(if (compact) 2 else 4).forEach { opt ->
                Button(
                    onClick = {
                        onResolve(
                            ParkedWaitActionRequest(
                                action = "respond",
                                approved = true,
                                selectedOption = opt,
                            ),
                        )
                    },
                    enabled = enabled,
                    contentPadding = btnPadding,
                ) { Text(opt, style = MaterialTheme.typography.labelMedium) }
            }
        }
        mode == "text" && !compact -> {
            var replyText by remember(wait.waitId) { mutableStateOf("") }
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                OutlinedTextField(
                    value = replyText,
                    onValueChange = { replyText = it },
                    placeholder = { Text("Type reply…", style = MaterialTheme.typography.bodySmall) },
                    singleLine = true,
                    enabled = enabled,
                    modifier = Modifier.weight(1f),
                )
                Button(
                    onClick = {
                        val trimmed = replyText.trim()
                        if (trimmed.isNotEmpty()) {
                            onResolve(
                                ParkedWaitActionRequest(
                                    action = "respond",
                                    approved = true,
                                    text = trimmed,
                                ),
                            )
                        }
                    },
                    enabled = enabled && replyText.isNotBlank(),
                    contentPadding = btnPadding,
                ) {
                    Icon(
                        Icons.AutoMirrored.Rounded.Send,
                        contentDescription = null,
                        modifier = Modifier.size(14.dp),
                    )
                    Spacer(Modifier.width(4.dp))
                    Text("Send", style = MaterialTheme.typography.labelMedium)
                }
            }
        }
        else -> {
            Button(
                onClick = { onResolve(ParkedWaitActionRequest(action = "respond", approved = true)) },
                enabled = enabled,
                contentPadding = btnPadding,
            ) { Text("Approve", style = MaterialTheme.typography.labelMedium) }
            OutlinedButton(
                onClick = { onResolve(ParkedWaitActionRequest(action = "respond", approved = false)) },
                enabled = enabled,
                contentPadding = btnPadding,
            ) { Text("Decline", style = MaterialTheme.typography.labelMedium) }
        }
    }
    if (!compact) {
        OutlinedButton(
            onClick = { onResolve(ParkedWaitActionRequest(action = "cancel")) },
            enabled = enabled,
            contentPadding = btnPadding,
            colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.error),
        ) { Text("Cancel", style = MaterialTheme.typography.labelMedium) }
    }
}

private fun formatWakeCountdown(targetMs: Long, nowMs: Long): String {
    val remSecs = ((targetMs - nowMs) / 1000L).coerceAtLeast(0L)
    return when {
        remSecs <= 0L -> "waking soon"
        remSecs < 60L -> "wakes in ${remSecs}s"
        remSecs < 3600L -> "wakes in ${remSecs / 60L}m"
        remSecs < 86_400L -> "wakes in ${remSecs / 3600L}h"
        else -> "wakes in ${remSecs / 86_400L}d"
    }
}
