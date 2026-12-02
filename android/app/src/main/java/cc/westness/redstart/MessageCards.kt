package cc.westness.redstart

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.PlanStep

@Composable
fun PlanTrackerBanner(steps: List<PlanStep>) {
    if (steps.isEmpty()) return
    var expanded by remember { mutableStateOf(false) }
    val completed = steps.count { it.status == "completed" }

    Surface(
        color = MaterialTheme.colorScheme.surfaceVariant,
        shape = MaterialTheme.shapes.medium,
        modifier = Modifier
            .fillMaxWidth()
            .clickable { expanded = !expanded },
    ) {
        Column(modifier = Modifier.padding(10.dp)) {
            Text(
                text = "Plan: $completed / ${steps.size} steps ${if (expanded) "▲" else "▼"}",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.primary,
            )
            if (expanded) {
                steps.forEach { step ->
                    val glyph = when (step.status) {
                        "completed" -> "✓"
                        "in_progress" -> "▸"
                        else -> "○"
                    }
                    Text(
                        text = "$glyph ${step.content}",
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.padding(top = 4.dp),
                    )
                }
            }
        }
    }
}

@Composable
fun ChatMessageCard(item: TimelineItem.Chat) {
    var showThought by remember { mutableStateOf(false) }
    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(
            containerColor = if (item.sender == "You") {
                MaterialTheme.colorScheme.primaryContainer
            } else {
                MaterialTheme.colorScheme.surface
            },
        ),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(item.sender, style = MaterialTheme.typography.labelSmall)
            if (item.thought.isNotBlank()) {
                Text(
                    text = if (showThought) "Hide thinking ▲" else "Thinking... ▼",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.secondary,
                    modifier = Modifier.clickable { showThought = !showThought },
                )
                if (showThought) {
                    Text(
                        text = item.thought,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (item.body.isNotBlank()) {
                Text(item.body, style = MaterialTheme.typography.bodyMedium)
            }
        }
    }
}

@Composable
fun ToolCallCard(item: TimelineItem.Tool) {
    Surface(
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.7f),
        shape = MaterialTheme.shapes.small,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 10.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = item.title,
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                modifier = Modifier.weight(1f),
            )
            Text(
                text = item.status,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.secondary,
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun PermissionRequestCard(
    item: TimelineItem.Permission,
    onRespond: (ULong, PermissionOption?) -> Unit,
) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(
            containerColor = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.35f),
        ),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = "Permission Requested",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.primary,
            )
            Text(item.title, style = MaterialTheme.typography.bodyMedium)
            if (item.resolvedLabel != null) {
                Text(
                    text = "Decision: ${item.resolvedLabel}",
                    style = MaterialTheme.typography.labelSmall,
                )
            } else {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    item.options.forEach { opt ->
                        Button(onClick = { onRespond(item.requestId, opt) }) {
                            Text(opt.name)
                        }
                    }
                    OutlinedButton(onClick = { onRespond(item.requestId, null) }) {
                        Text("Deny")
                    }
                }
            }
        }
    }
}
