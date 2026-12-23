package cc.westness.redstart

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
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.OpenInNew
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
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
import cc.westness.redstart.ui.theme.LocalRedstartTokens
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

private val SCHEDULE_MD_PUNCT = Regex("[`*|]+")
private val SCHEDULE_MULTI_WS = Regex("\\s+")

internal fun stripScheduleMarkdownPreview(raw: String): String =
    raw.lineSequence()
        .map { it.trim() }
        .filter { line ->
            line.isNotEmpty() &&
                !(line.contains('|') && line.all { c -> c == '|' || c == '-' || c == ':' || c == ' ' || c == '\t' })
        }
        .map { line ->
            line.trimStart('#').trimStart().trimStart('>').trimStart()
                .replace("**", "")
                .replace("__", "")
                .replace(SCHEDULE_MD_PUNCT, " ")
                .replace(SCHEDULE_MULTI_WS, " ")
                .trim()
        }
        .filter { it.isNotEmpty() }
        .joinToString(" · ")

private fun formatScheduleEpoch(epochSecs: Long?): String {
    if (epochSecs == null || epochSecs <= 0L) return "—"
    return runCatching {
        SimpleDateFormat("MMM d, HH:mm", Locale.getDefault()).format(Date(epochSecs * 1000L))
    }.getOrDefault("—")
}

@OptIn(ExperimentalMaterial3Api::class)
@Suppress("LongParameterList")
@Composable
fun SchedulesBottomSheet(
    schedules: List<ScheduledTaskUi>,
    availableAgents: List<ServerAgentInfo>,
    defaultAgentId: String?,
    defaultCwd: String,
    knownCwds: List<String>,
    errorMessage: String?,
    onRefresh: () -> Unit,
    onSave: (SaveScheduleRequest, (Boolean) -> Unit) -> Unit,
    onToggleEnabled: (ScheduledTaskUi, Boolean) -> Unit,
    onRunNow: (String) -> Unit,
    onDelete: (String) -> Unit,
    onOpenSession: (String) -> Unit,
    onDismiss: () -> Unit,
    onAllHostsSelected: (() -> Unit)? = null,
    onRefreshAllHosts: (() -> Unit)? = null,
    allHostsContent: (@Composable () -> Unit)? = null,
) {
    val wizard = remember {
        ScheduleWizardState(defaultCwd = defaultCwd, defaultAgentId = defaultAgentId)
    }
    var allHostsScope by remember { mutableStateOf(false) }
    SideEffect {
        wizard.updateDefaults(defaultCwd, defaultAgentId)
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
            SchedulesSheetHeader(
                showWizard = wizard.showWizard,
                isEditing = wizard.editingId != null,
                step = wizard.step,
                onBackToList = wizard::closeWizard,
                onRefresh = {
                    if (allHostsScope && onRefreshAllHosts != null) onRefreshAllHosts()
                    else onRefresh()
                },
                onNewTask = {
                    allHostsScope = false
                    wizard.startNew()
                },
            )

            if (!wizard.showWizard && allHostsContent != null) {
                HostScopeToggleRow(
                    allHosts = allHostsScope,
                    onSelectScope = { all ->
                        allHostsScope = all
                        if (all) onAllHostsSelected?.invoke()
                    },
                )
            }

            if (!errorMessage.isNullOrBlank()) {
                Surface(
                    color = MaterialTheme.colorScheme.errorContainer,
                    shape = RoundedCornerShape(6.dp),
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

            if (wizard.showWizard) {
                ScheduleWizardContent(
                    isEditing = wizard.editingId != null,
                    isSaving = wizard.isSaving,
                    step = wizard.step,
                    nameInput = wizard.nameInput,
                    promptInput = wizard.promptInput,
                    cronInput = wizard.cronInput,
                    cwdInput = wizard.cwdInput,
                    defaultCwd = defaultCwd,
                    selectedAgentId = wizard.selectedAgentId,
                    reuseSession = wizard.reuseSession,
                    availableAgents = availableAgents,
                    knownCwds = knownCwds,
                    validationError = wizard.validationError,
                    onStepSelect = wizard::selectStep,
                    onNameChange = { wizard.nameInput = it; wizard.validationError = null },
                    onPromptChange = { wizard.promptInput = it; wizard.validationError = null },
                    onCronChange = { wizard.cronInput = it; wizard.validationError = null },
                    onAgentSelect = { wizard.selectedAgentId = it },
                    onCwdChange = { wizard.cwdInput = it },
                    onReuseChange = { wizard.reuseSession = it },
                    onCancel = wizard::closeWizard,
                    onBackStep = wizard::previousStep,
                    onNext = wizard::nextStep,
                    onSave = { wizard.submitSave(defaultCwd, onSave) },
                )
            } else if (allHostsScope && allHostsContent != null) {
                allHostsContent()
            } else if (schedules.isEmpty()) {
                SchedulesEmptyState(onCreateFirst = wizard::startNew)
            } else {
                Column(modifier = Modifier.fillMaxWidth()) {
                    schedules.forEachIndexed { idx, task ->
                        if (idx > 0) HorizontalDivider()
                        ScheduleTaskListRow(
                            task = task,
                            onToggleEnabled = { onToggleEnabled(task, it) },
                            onRunNow = { onRunNow(task.id) },
                            onOpenSession = { sid ->
                                onOpenSession(sid)
                                onDismiss()
                            },
                            onEdit = { wizard.startEdit(task) },
                            onDelete = { onDelete(task.id) },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun SchedulesSheetHeader(
    showWizard: Boolean,
    isEditing: Boolean,
    step: Int,
    onBackToList: () -> Unit,
    onRefresh: () -> Unit,
    onNewTask: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            modifier = Modifier.weight(1f),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (showWizard) {
                IconButton(onClick = onBackToList, modifier = Modifier.size(34.dp)) {
                    Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back to tasks")
                }
            }
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = when {
                        !showWizard -> "Scheduled Tasks"
                        isEditing -> "Edit Scheduled Task"
                        else -> "New Scheduled Task"
                    },
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = if (showWizard) {
                        if (isEditing) "Jump to any step to update" else "Step ${step + 1} of 3"
                    } else {
                        "Cron prompts that run on your server and alert your phone"
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        if (!showWizard) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconButton(onClick = onRefresh) {
                    Icon(Icons.Default.Refresh, contentDescription = "Refresh schedules")
                }
                Button(onClick = onNewTask) {
                    Icon(Icons.Default.Add, contentDescription = null, modifier = Modifier.size(16.dp))
                    Text("New")
                }
            }
        }
    }
}

@Composable
private fun SchedulesEmptyState(onCreateFirst: () -> Unit) {
    Column(
        modifier = Modifier.fillMaxWidth().padding(vertical = 20.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(
            text = "No scheduled tasks yet. Create one or ask any agent to schedule a task for you.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Button(onClick = onCreateFirst) {
            Icon(Icons.Default.Add, contentDescription = null, modifier = Modifier.size(16.dp))
            Text("Create your first task")
        }
    }
}

@Composable
private fun ScheduleTaskListRow(
    task: ScheduledTaskUi,
    onToggleEnabled: (Boolean) -> Unit,
    onRunNow: () -> Unit,
    onOpenSession: (String) -> Unit,
    onEdit: () -> Unit,
    onDelete: () -> Unit,
) {
    Column(
        modifier = Modifier.fillMaxWidth().padding(vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(5.dp),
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
                            "ok" -> LocalRedstartTokens.current.okText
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
                val humanDesc = describeCronHuman(task.cronExpr)
                Text(
                    text = if (humanDesc != null) {
                        "$humanDesc · ${task.agentId ?: "default"}"
                    } else {
                        "${task.cronExpr} · ${task.agentId ?: "default"}"
                    },
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.primary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Switch(checked = task.enabled, onCheckedChange = onToggleEnabled)
        }
        Text(
            text = stripScheduleMarkdownPreview(task.prompt),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 2,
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
                text = "Last reply: ${stripScheduleMarkdownPreview(task.lastPreview)}",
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
            TextButton(onClick = onRunNow) {
                Icon(Icons.Default.PlayArrow, contentDescription = null, modifier = Modifier.size(16.dp))
                Text("Run now")
            }
            task.lastSessionId?.let { sid ->
                TextButton(onClick = { onOpenSession(sid) }) {
                    Icon(
                        Icons.AutoMirrored.Filled.OpenInNew,
                        contentDescription = null,
                        modifier = Modifier.size(15.dp),
                    )
                    Text("Open")
                }
            }
            IconButton(onClick = onEdit, modifier = Modifier.size(34.dp)) {
                Icon(Icons.Default.Edit, contentDescription = "Edit", modifier = Modifier.size(17.dp))
            }
            IconButton(onClick = onDelete, modifier = Modifier.size(34.dp)) {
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
