package cc.westness.redstart

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.PrimaryTabRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp

private val WIZARD_STEPS = listOf("1. Task", "2. Schedule", "3. Target")

@Stable
internal class ScheduleWizardState(
    private var defaultCwd: String,
    private var defaultAgentId: String?,
) {
    var showWizard by mutableStateOf(false)
    var step by mutableIntStateOf(0)
    var validationError by mutableStateOf<String?>(null)
    var editingId by mutableStateOf<String?>(null)
    var editingEnabled by mutableStateOf(true)
    var isSaving by mutableStateOf(false)
    var nameInput by mutableStateOf("")
    var cronInput by mutableStateOf("0 8 * * 1-5")
    var promptInput by mutableStateOf("")
    var cwdInput by mutableStateOf(defaultCwd)
    var selectedAgentId by mutableStateOf(defaultAgentId)
    var reuseSession by mutableStateOf(false)
    private var nextSaveToken = 0L
    private var activeSaveToken: Long? = null

    fun updateDefaults(cwd: String, agentId: String?) {
        defaultCwd = cwd
        defaultAgentId = agentId
    }

    fun reset() {
        editingId = null
        editingEnabled = true
        activeSaveToken = null
        isSaving = false
        nameInput = ""
        cronInput = "0 8 * * 1-5"
        promptInput = ""
        cwdInput = defaultCwd
        selectedAgentId = defaultAgentId
        reuseSession = false
        step = 0
        validationError = null
    }

    fun startNew() {
        reset()
        showWizard = true
    }

    fun startEdit(task: ScheduledTaskUi) {
        editingId = task.id
        editingEnabled = task.enabled
        activeSaveToken = null
        isSaving = false
        nameInput = task.name
        cronInput = task.cronExpr
        promptInput = task.prompt
        cwdInput = task.cwd
        selectedAgentId = task.agentId
        reuseSession = task.reuseSession
        step = 0
        validationError = null
        showWizard = true
    }

    fun closeWizard() {
        reset()
        showWizard = false
    }

    fun buildSaveRequest(fallbackCwd: String = defaultCwd): SaveScheduleRequest = SaveScheduleRequest(
        id = editingId,
        name = nameInput.trim(),
        prompt = promptInput.trim(),
        cronExpr = cronInput.trim(),
        agentId = selectedAgentId,
        cwd = cwdInput.trim().ifBlank { fallbackCwd },
        reuseSession = reuseSession,
        enabled = editingEnabled,
    )

    fun submitSave(
        fallbackCwd: String = defaultCwd,
        onSave: (SaveScheduleRequest, (Boolean) -> Unit) -> Unit,
    ): Boolean {
        if (isSaving) return false
        for (stepIdx in 0..1) {
            if (!validateStep(stepIdx)) {
                step = stepIdx
                return false
            }
        }
        val token = ++nextSaveToken
        activeSaveToken = token
        isSaving = true
        validationError = null
        onSave(buildSaveRequest(fallbackCwd)) { succeeded ->
            completeSave(token, succeeded)
        }
        return true
    }

    fun completeSave(token: Long, succeeded: Boolean) {
        if (activeSaveToken != token) return
        activeSaveToken = null
        isSaving = false
        if (succeeded) closeWizard()
    }

    fun selectStep(target: Int) {
        if (editingId != null || target <= step) {
            validationError = null
            step = target
        } else if ((step until target).all(::validateStep)) {
            step = target
        }
    }

    fun nextStep() {
        if (step < 2 && validateStep(step)) step += 1
    }

    fun previousStep() {
        if (step > 0) {
            step -= 1
            validationError = null
        }
    }

    private fun validateStep(stepIdx: Int): Boolean {
        validationError = when {
            stepIdx == 0 && nameInput.isBlank() -> "Please enter a task name."
            stepIdx == 0 && promptInput.isBlank() -> "Please enter a prompt for this scheduled task."
            stepIdx == 1 && cronInput.isBlank() -> "Please enter a valid cron schedule."
            else -> null
        }
        return validationError == null
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Suppress("LongParameterList", "LongMethod")
@Composable
internal fun ScheduleWizardContent(
    isEditing: Boolean,
    isSaving: Boolean = false,
    step: Int,
    nameInput: String,
    promptInput: String,
    cronInput: String,
    cwdInput: String,
    defaultCwd: String,
    selectedAgentId: String?,
    reuseSession: Boolean,
    availableAgents: List<ServerAgentInfo>,
    knownCwds: List<String>,
    validationError: String?,
    onStepSelect: (Int) -> Unit,
    onNameChange: (String) -> Unit,
    onPromptChange: (String) -> Unit,
    onCronChange: (String) -> Unit,
    onAgentSelect: (String?) -> Unit,
    onCwdChange: (String) -> Unit,
    onReuseChange: (Boolean) -> Unit,
    onCancel: () -> Unit,
    onNext: () -> Unit,
    onBackStep: () -> Unit,
    onSave: () -> Unit,
) {
    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        PrimaryTabRow(
            selectedTabIndex = step.coerceIn(0, 2),
            containerColor = MaterialTheme.colorScheme.surface,
            contentColor = MaterialTheme.colorScheme.onSurface,
        ) {
            WIZARD_STEPS.forEachIndexed { idx, label ->
                Tab(
                    selected = step == idx,
                    onClick = { onStepSelect(idx) },
                    text = { Text(label, style = MaterialTheme.typography.labelMedium) },
                )
            }
        }

        if (!validationError.isNullOrBlank()) {
            Text(
                text = validationError,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
            )
        }

        when (step) {
            0 -> ScheduleStepTaskPrompt(
                nameInput = nameInput,
                promptInput = promptInput,
                onNameChange = onNameChange,
                onPromptChange = onPromptChange,
            )
            1 -> ScheduleBuilderCard(
                cronExpr = cronInput,
                onCronChange = onCronChange,
            )
            else -> ScheduleStepTargetReview(
                nameInput = nameInput,
                cronInput = cronInput,
                cwdInput = cwdInput,
                defaultCwd = defaultCwd,
                selectedAgentId = selectedAgentId,
                reuseSession = reuseSession,
                availableAgents = availableAgents,
                knownCwds = knownCwds,
                onAgentSelect = onAgentSelect,
                onCwdChange = onCwdChange,
                onReuseChange = onReuseChange,
            )
        }

        HorizontalDivider()
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (step > 0) {
                    OutlinedButton(onClick = onBackStep) { Text("Back") }
                }
                OutlinedButton(onClick = onCancel) { Text("Cancel") }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (step < 2) {
                    Button(onClick = onNext) { Text("Next") }
                }
                if (step == 2 || isEditing) {
                    Button(
                        enabled = !isSaving && nameInput.isNotBlank() && cronInput.isNotBlank() && promptInput.isNotBlank(),
                        onClick = onSave,
                    ) {
                        Text(
                            when {
                                isSaving -> "Saving…"
                                isEditing -> "Update"
                                else -> "Save"
                            },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun ScheduleStepTaskPrompt(
    nameInput: String,
    promptInput: String,
    onNameChange: (String) -> Unit,
    onPromptChange: (String) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        OutlinedTextField(
            value = nameInput,
            onValueChange = onNameChange,
            label = { Text("Task name") },
            placeholder = { Text("Morning CI check") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = promptInput,
            onValueChange = onPromptChange,
            label = { Text("Prompt") },
            placeholder = { Text("Check git status, summarize open changes, and alert me if tests fail…") },
            minLines = 4,
            maxLines = 8,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@Suppress("LongParameterList")
@Composable
private fun ScheduleStepTargetReview(
    nameInput: String,
    cronInput: String,
    cwdInput: String,
    defaultCwd: String,
    selectedAgentId: String?,
    reuseSession: Boolean,
    availableAgents: List<ServerAgentInfo>,
    knownCwds: List<String>,
    onAgentSelect: (String?) -> Unit,
    onCwdChange: (String) -> Unit,
    onReuseChange: (Boolean) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        if (availableAgents.isNotEmpty()) {
            Text(
                text = "Agent",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                FilterChip(
                    selected = selectedAgentId.isNullOrBlank(),
                    onClick = { onAgentSelect(null) },
                    label = { Text("Default agent") },
                )
                availableAgents.forEach { agent ->
                    FilterChip(
                        selected = selectedAgentId == agent.id,
                        onClick = { onAgentSelect(agent.id) },
                        label = { Text(agent.label) },
                    )
                }
            }
        }
        OutlinedTextField(
            value = cwdInput,
            onValueChange = onCwdChange,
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
                        onClick = { onCwdChange(dir) },
                        label = { Text(shortName) },
                    )
                }
            }
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = reuseSession, onCheckedChange = onReuseChange)
            Text("Reuse previous session", style = MaterialTheme.typography.bodySmall)
        }
        val agentLabel = availableAgents.firstOrNull { it.id == selectedAgentId }?.label ?: "Default agent"
        val whenLabel = describeCronHuman(cronInput)?.let { "$it ($cronInput)" } ?: cronInput
        val dirLabel = cwdInput.trim().ifBlank { defaultCwd }
        Surface(
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f),
            shape = RoundedCornerShape(6.dp),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(10.dp),
                verticalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                Text(
                    text = "Review",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Text(
                    text = nameInput.trim().ifBlank { "Untitled task" },
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = whenLabel,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.primary,
                )
                Text(
                    text = "$agentLabel · $dirLabel",
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}
