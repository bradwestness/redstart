package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.OpenInNew
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

private val CRON_PRESETS = listOf(
    "Every 30m" to "*/30 * * * *",
    "Hourly" to "0 * * * *",
    "Daily 8 AM" to "0 8 * * *",
    "Weekdays 9 AM" to "0 9 * * 1-5",
    "Weekly Mon" to "0 9 * * 1",
)

private fun formatScheduleEpoch(epochSecs: Long?): String {
    if (epochSecs == null || epochSecs <= 0L) return "—"
    return runCatching {
        SimpleDateFormat("MMM d, HH:mm", Locale.getDefault()).format(Date(epochSecs * 1000L))
    }.getOrDefault("—")
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SchedulesBottomSheet(
    schedules: List<ScheduledTaskUi>,
    availableAgents: List<ServerAgentInfo>,
    defaultAgentId: String?,
    defaultCwd: String,
    knownCwds: List<String>,
    errorMessage: String?,
    onRefresh: () -> Unit,
    onSave: (
        id: String?,
        name: String,
        prompt: String,
        cronExpr: String,
        agentId: String?,
        cwd: String,
        reuseSession: Boolean,
        enabled: Boolean,
    ) -> Unit,
    onToggleEnabled: (ScheduledTaskUi, Boolean) -> Unit,
    onRunNow: (String) -> Unit,
    onDelete: (String) -> Unit,
    onOpenSession: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    var editingId by remember { mutableStateOf<String?>(null) }
    var nameInput by remember { mutableStateOf("") }
    var cronInput by remember { mutableStateOf("0 8 * * 1-5") }
    var promptInput by remember { mutableStateOf("") }
    var cwdInput by remember(defaultCwd) { mutableStateOf(defaultCwd) }
    var selectedAgentId by remember(defaultAgentId) { mutableStateOf(defaultAgentId) }
    var reuseSession by remember { mutableStateOf(false) }

    fun resetForm() {
        editingId = null
        nameInput = ""
        cronInput = "0 8 * * 1-5"
        promptInput = ""
        cwdInput = defaultCwd
        selectedAgentId = defaultAgentId
        reuseSession = false
    }

    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 4.dp)
                .padding(bottom = 28.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = "Scheduled Tasks",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Text(
                        text = "Cron prompts that run on your server and alert your phone",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                IconButton(onClick = onRefresh) {
                    Icon(Icons.Default.Refresh, contentDescription = "Refresh schedules")
                }
            }

            if (!errorMessage.isNullOrBlank()) {
                Surface(
                    color = MaterialTheme.colorScheme.errorContainer,
                    shape = RoundedCornerShape(10.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = errorMessage,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onErrorContainer,
                        modifier = Modifier.padding(10.dp),
                    )
                }
            }

            if (schedules.isEmpty()) {
                Surface(
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f),
                    shape = RoundedCornerShape(12.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = "No scheduled tasks yet. Create one below—or just ask an agent to schedule a task for you.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(12.dp),
                    )
                }
            } else {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    schedules.forEach { task ->
                        Surface(
                            shape = RoundedCornerShape(12.dp),
                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f),
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Column(
                                modifier = Modifier.padding(10.dp),
                                verticalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    Column(modifier = Modifier.weight(1f)) {
                                        Row(
                                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                        ) {
                                            Text(
                                                text = task.name,
                                                style = MaterialTheme.typography.titleSmall,
                                                fontWeight = FontWeight.SemiBold,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                            task.lastStatus?.let { st ->
                                                val stColor = when (st) {
                                                    "ok" -> Color(0xFF4ADE80)
                                                    "error" -> MaterialTheme.colorScheme.error
                                                    "running" -> MaterialTheme.colorScheme.primary
                                                    else -> MaterialTheme.colorScheme.onSurfaceVariant
                                                }
                                                Text(
                                                    text = st,
                                                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                                    color = stColor,
                                                )
                                            }
                                        }
                                        Text(
                                            text = "${task.cronExpr} · ${task.agentId ?: "default"}",
                                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                            color = MaterialTheme.colorScheme.primary,
                                        )
                                    }
                                    Switch(
                                        checked = task.enabled,
                                        onCheckedChange = { onToggleEnabled(task, it) },
                                    )
                                }
                                Text(
                                    text = task.prompt,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 3,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                Text(
                                    text = "Next: ${if (task.enabled) formatScheduleEpoch(task.nextRunAt) else "Paused"} · Last: ${formatScheduleEpoch(task.lastRunAt)}",
                                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                    color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.8f),
                                )
                                if (!task.lastError.isNullOrBlank()) {
                                    Text(
                                        text = "Error: ${task.lastError}",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.error,
                                        maxLines = 2,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                } else if (!task.lastPreview.isNullOrBlank()) {
                                    Text(
                                        text = "Last reply: ${task.lastPreview}",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        maxLines = 2,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    TextButton(onClick = { onRunNow(task.id) }) {
                                        Icon(
                                            Icons.Default.PlayArrow,
                                            contentDescription = null,
                                            modifier = Modifier.size(16.dp),
                                        )
                                        Text("Run now")
                                    }
                                    task.lastSessionId?.let { sid ->
                                        TextButton(onClick = {
                                            onOpenSession(sid)
                                            onDismiss()
                                        }) {
                                            Icon(
                                                Icons.AutoMirrored.Filled.OpenInNew,
                                                contentDescription = null,
                                                modifier = Modifier.size(15.dp),
                                            )
                                            Text("Open")
                                        }
                                    }
                                    IconButton(
                                        onClick = {
                                            editingId = task.id
                                            nameInput = task.name
                                            cronInput = task.cronExpr
                                            promptInput = task.prompt
                                            cwdInput = task.cwd
                                            selectedAgentId = task.agentId
                                            reuseSession = task.reuseSession
                                        },
                                        modifier = Modifier.size(34.dp),
                                    ) {
                                        Icon(Icons.Default.Edit, contentDescription = "Edit", modifier = Modifier.size(17.dp))
                                    }
                                    IconButton(
                                        onClick = { onDelete(task.id) },
                                        modifier = Modifier.size(34.dp),
                                    ) {
                                        Icon(
                                            Icons.Default.Delete,
                                            contentDescription = "Delete",
                                            tint = MaterialTheme.colorScheme.error,
                                            modifier = Modifier.size(17.dp),
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }

            HorizontalDivider()

            Text(
                text = if (editingId != null) "Edit Scheduled Task" else "New Scheduled Task",
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.SemiBold,
            )
            OutlinedTextField(
                value = nameInput,
                onValueChange = { nameInput = it },
                label = { Text("Name") },
                placeholder = { Text("Morning CI check") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = cronInput,
                onValueChange = { cronInput = it },
                label = { Text("Cron schedule (local time)") },
                placeholder = { Text("0 8 * * 1-5") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                CRON_PRESETS.forEach { (label, expr) ->
                    FilterChip(
                        selected = cronInput.trim() == expr,
                        onClick = { cronInput = expr },
                        label = { Text(label) },
                    )
                }
            }
            if (availableAgents.isNotEmpty()) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    FilterChip(
                        selected = selectedAgentId.isNullOrBlank(),
                        onClick = { selectedAgentId = null },
                        label = { Text("Default agent") },
                    )
                    availableAgents.forEach { agent ->
                        FilterChip(
                            selected = selectedAgentId == agent.id,
                            onClick = { selectedAgentId = agent.id },
                            label = { Text(agent.label) },
                        )
                    }
                }
            }
            OutlinedTextField(
                value = cwdInput,
                onValueChange = { cwdInput = it },
                label = { Text("Working directory") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            if (knownCwds.isNotEmpty()) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    knownCwds.take(6).forEach { dir ->
                        val shortName = dir.trimEnd('/').substringAfterLast('/').ifBlank { dir }
                        FilterChip(
                            selected = cwdInput.trim() == dir,
                            onClick = { cwdInput = dir },
                            label = { Text(shortName) },
                        )
                    }
                }
            }
            OutlinedTextField(
                value = promptInput,
                onValueChange = { promptInput = it },
                label = { Text("Prompt") },
                placeholder = { Text("Check git status, summarize open changes, and alert me if tests fail…") },
                minLines = 3,
                maxLines = 6,
                modifier = Modifier.fillMaxWidth(),
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(checked = reuseSession, onCheckedChange = { reuseSession = it })
                    Text("Reuse previous session", style = MaterialTheme.typography.bodySmall)
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (editingId != null) {
                        OutlinedButton(onClick = { resetForm() }) {
                            Text("Cancel")
                        }
                    }
                    Button(
                        enabled = nameInput.isNotBlank() && cronInput.isNotBlank() && promptInput.isNotBlank(),
                        onClick = {
                            onSave(
                                editingId,
                                nameInput.trim(),
                                promptInput.trim(),
                                cronInput.trim(),
                                selectedAgentId,
                                cwdInput.trim().ifBlank { defaultCwd },
                                reuseSession,
                                true,
                            )
                            resetForm()
                        },
                    ) {
                        Text(if (editingId != null) "Update" else "Save")
                    }
                }
            }
        }
    }
}
