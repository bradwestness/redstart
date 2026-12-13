package cc.westness.redstart

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AddCircleOutline
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusManager
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.SoftwareKeyboardController
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import cc.westness.redstart.ui.theme.LocalRedstartTokens

private data class ComposerPlanState(
    val showCard: Boolean,
    val badgeLabel: String?,
    val allDone: Boolean,
    val onToggle: () -> Unit,
)

@Composable
internal fun ComposerDock(
    state: RedstartUiState,
    vm: RedstartViewModel,
    modals: RedstartModalState,
    nudgeController: FeatureNudgeController,
    haptics: HapticFeedback,
    onRequestMicPermission: () -> Unit,
    onEnterHandsFreeMode: () -> Unit,
    onComposerFocusChanged: (Boolean) -> Unit = {},
) {
    val context = LocalContext.current
    val focusManager = LocalFocusManager.current
    val keyboardController = LocalSoftwareKeyboardController.current
    val promptInput = state.composerDraft
    val hardIncompatible = state.serverHandshake?.isHardIncompatible() == true
    val canSend = !hardIncompatible && ((state.sessionId != null && state.isConnected) || state.url.isNotBlank())
    val hasAttachments = state.pendingImages.isNotEmpty() || state.pendingResources.isNotEmpty()
    val pttScale by animateFloatAsState(
        targetValue = if (state.isListening) 1.14f else 1f,
        label = "pttScale",
    )

    ComposerAutocompletePopup(
        promptInput = promptInput,
        slashCommands = state.slashCommands,
        workspaceFiles = state.workspaceFiles,
        gitStatus = state.gitStatus,
        serverUrl = state.url,
        token = state.token,
        cwd = state.cwd,
        onUpdateDraft = vm::updateComposerDraft,
    )
    VoiceListeningBanner(
        visible = state.isListening || state.isRecordingAudioClip,
        isRecordingAudioClip = state.isRecordingAudioClip,
        isPttLatched = state.isPttLatched,
        voiceRmsDb = state.voiceRmsDb,
        partialTranscript = state.partialTranscript,
        onCancel = vm::cancelPushToTalk,
    )

    val planState = rememberComposerPlanState(state)
    val composerTokens = LocalRedstartTokens.current
    ComposerBannersAboveDock(
        state = state,
        vm = vm,
        showPlanCard = planState.showCard,
        hardIncompatible = hardIncompatible,
        readingMaxWidth = composerTokens.readingMaxWidth,
    )

    val sendCurrentDraft = {
        sendComposerDraft(
            context = context,
            state = state,
            vm = vm,
            modals = modals,
            nudgeController = nudgeController,
            focusManager = focusManager,
            keyboardController = keyboardController,
            hardIncompatible = hardIncompatible,
            canSend = canSend,
            hasAttachments = hasAttachments,
        )
    }

    ComposerSurfaceCard(
        state = state,
        vm = vm,
        modals = modals,
        nudgeController = nudgeController,
        haptics = haptics,
        planState = planState,
        canSend = canSend,
        hasAttachments = hasAttachments,
        pttScale = pttScale,
        onSend = sendCurrentDraft,
        onRequestMicPermission = onRequestMicPermission,
        onEnterHandsFreeMode = onEnterHandsFreeMode,
        onComposerFocusChanged = onComposerFocusChanged,
    )
}

@Composable
private fun rememberComposerPlanState(state: RedstartUiState): ComposerPlanState {
    val planSteps = state.planSteps
    val doneCount = remember(planSteps) { planSteps.count { it.status == "completed" || it.status == "done" } }
    val allDone = planSteps.isNotEmpty() && doneCount == planSteps.size
    val allResolved = remember(planSteps) {
        planSteps.isNotEmpty() && planSteps.all { SessionHistoryReconciler.isTerminalPlanStatus(it.status) }
    }
    var overrideVisible by remember(state.sessionId, allResolved, state.isGenerating) {
        mutableStateOf<Boolean?>(null)
    }
    val showCard = planSteps.isNotEmpty() && (overrideVisible ?: (state.isGenerating && !allResolved))
    val badge = if (planSteps.isNotEmpty()) "Plan $doneCount/${planSteps.size}" else null
    return ComposerPlanState(
        showCard = showCard,
        badgeLabel = badge,
        allDone = allDone,
        onToggle = { overrideVisible = !showCard },
    )
}

@Composable
private fun ComposerBannersAboveDock(
    state: RedstartUiState,
    vm: RedstartViewModel,
    showPlanCard: Boolean,
    hardIncompatible: Boolean,
    readingMaxWidth: androidx.compose.ui.unit.Dp,
) {
    AnimatedVisibility(
        visible = showPlanCard,
        enter = RedstartMotion.panelEnter(),
        exit = RedstartMotion.panelExit(),
    ) {
        Box(modifier = Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
            Box(modifier = Modifier.widthIn(max = readingMaxWidth).fillMaxWidth()) {
                PlanTrackerBanner(state.planSteps)
            }
        }
    }
    if (state.queuedPrompts.isNotEmpty()) {
        Box(modifier = Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
            Box(modifier = Modifier.widthIn(max = readingMaxWidth).fillMaxWidth()) {
                PromptQueueBar(
                    queued = state.queuedPrompts,
                    onSendNow = { id -> if (!hardIncompatible) vm.sendQueuedPromptNow(id) },
                    onEdit = vm::editQueuedPrompt,
                    onRemove = vm::removeQueuedPrompt,
                )
            }
        }
    }
}

@Composable
private fun ComposerSurfaceCard(
    state: RedstartUiState,
    vm: RedstartViewModel,
    modals: RedstartModalState,
    nudgeController: FeatureNudgeController,
    haptics: HapticFeedback,
    planState: ComposerPlanState,
    canSend: Boolean,
    hasAttachments: Boolean,
    pttScale: Float,
    onSend: () -> Unit,
    onRequestMicPermission: () -> Unit,
    onEnterHandsFreeMode: () -> Unit,
    onComposerFocusChanged: (Boolean) -> Unit,
) {
    val context = LocalContext.current
    val composerTokens = LocalRedstartTokens.current
    val promptInput = state.composerDraft
    val statusActivity = state.activityLabel ?: if (state.isSpeaking) "Speaking…" else null
    val gitBranchChip = state.gitStatus?.takeIf { it.isRepo && !it.branch.isNullOrBlank() }?.let { g ->
        if (g.files.isNotEmpty()) "${g.branch}* ${g.files.size}" else g.branch
    }
    val activeDownloads by ActiveDownloadTracker.downloads.collectAsState()
    val changesPill = rememberMainChangesPillUi(state, vm) {
        vm.refreshWorkspace()
        nudgeController.markUsed(NudgeId.GIT_ACTIONS)
        modals.openWorkspace(0)
    }
    val hasStatusStrip = listOf(
        statusActivity != null,
        activeDownloads.isNotEmpty(),
        changesPill != null,
        planState.badgeLabel != null,
        state.configOptions.isNotEmpty(),
        gitBranchChip != null,
    ).any { it }

    Box(modifier = Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
        Surface(
            shape = RoundedCornerShape(18.dp),
            color = composerTokens.elevatedSurface,
            border = BorderStroke(
                composerTokens.hairlineWidth,
                MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.85f),
            ),
            modifier = Modifier.widthIn(max = composerTokens.readingMaxWidth).fillMaxWidth(),
        ) {
            Box(modifier = Modifier.fillMaxWidth()) {
                AnimatedVisibility(
                    visible = state.isGenerating,
                    enter = RedstartMotion.fadeEnter(),
                    exit = RedstartMotion.fadeExit(),
                    modifier = Modifier.fillMaxWidth().align(Alignment.TopCenter),
                ) {
                    LinearProgressIndicator(
                        modifier = Modifier.fillMaxWidth().height(2.5.dp),
                        color = MaterialTheme.colorScheme.primary,
                        trackColor = MaterialTheme.colorScheme.primary.copy(alpha = 0.14f),
                    )
                }
                Column(
                    modifier = Modifier.fillMaxWidth().padding(8.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (state.pendingImages.isNotEmpty()) {
                        PendingImagesRow(state.pendingImages, vm::removePendingImage)
                    }
                    if (state.pendingResources.isNotEmpty()) {
                        PendingResourcesRow(state.pendingResources, composerTokens.tonalFill, vm::removePendingResource)
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.Bottom,
                    ) {
                        Column(
                            modifier = Modifier.weight(1f),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            if (hasStatusStrip) {
                                TuiStatusStrip(
                                    activityLabel = statusActivity,
                                    configOptions = state.configOptions,
                                    usedTokens = null,
                                    maxTokens = null,
                                    hasRateLimitOnly = false,
                                    sessionCostAmount = null,
                                    sessionCostCurrency = null,
                                    onOpenUsage = null,
                                    onSelectConfig = { modals.activeConfigSheet = it },
                                    gitBranchLabel = gitBranchChip,
                                    onOpenWorkspace = {
                                        vm.refreshWorkspace()
                                        modals.openWorkspace(0)
                                    },
                                    planBadgeLabel = planState.badgeLabel,
                                    planVisible = planState.showCard,
                                    planAllDone = planState.allDone,
                                    onTogglePlan = planState.onToggle,
                                    activeDownloads = activeDownloads,
                                    onCancelDownload = { dlId ->
                                        WorkspaceDownloadCoordinator.cancelDownload(context, dlId)
                                    },
                                    changesPill = changesPill,
                                )
                                HorizontalDivider(
                                    color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.45f),
                                )
                            }
                            ComposerInputRow(
                                state = state,
                                promptInput = promptInput,
                                onOpenAttach = { modals.showAttachSheet = true },
                                onDraftChange = vm::updateComposerDraft,
                                onEditQueued = vm::editQueuedPrompt,
                                onSend = onSend,
                                onComposerFocusChanged = onComposerFocusChanged,
                            )
                        }
                        ComposerActionRail(
                            hasDraftContent = promptInput.isNotBlank() || hasAttachments,
                            isGenerating = state.isGenerating,
                            isListening = state.isListening || state.isRecordingAudioClip,
                            canSend = canSend,
                            busySendMode = state.busySendMode,
                            pttScale = pttScale,
                            sessionKey = state.sessionId,
                            onSend = onSend,
                            onStopTurn = vm::cancelActiveTurn,
                            onPttPress = {
                                startPttWithMicCheck(context, vm, haptics, promptInput, onRequestMicPermission)
                            },
                            onPttRelease = { completed ->
                                if (completed) vm.stopPushToTalk() else vm.cancelPushToTalk()
                            },
                            isPttLatched = state.isPttLatched,
                            onPttLatch = vm::latchPushToTalk,
                            onEnterHandsFreeMode = onEnterHandsFreeMode,
                        )
                    }
                }
            }
        }
    }
}

private fun startPttWithMicCheck(
    context: Context,
    vm: RedstartViewModel,
    haptics: HapticFeedback,
    promptInput: String,
    onRequestMicPermission: () -> Unit,
): Boolean {
    val hasMic = ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) ==
        PackageManager.PERMISSION_GRANTED
    if (!hasMic) {
        onRequestMicPermission()
        return false
    }
    haptics.performHapticFeedback(HapticFeedbackType.LongPress)
    vm.startPushToTalk(draftPrefix = promptInput, onSent = { vm.updateComposerDraft("") })
    return true
}

@Suppress("LongParameterList")
private fun sendComposerDraft(
    context: Context,
    state: RedstartUiState,
    vm: RedstartViewModel,
    modals: RedstartModalState,
    nudgeController: FeatureNudgeController,
    focusManager: FocusManager,
    keyboardController: SoftwareKeyboardController?,
    hardIncompatible: Boolean,
    canSend: Boolean,
    hasAttachments: Boolean,
) {
    if (hardIncompatible) return
    val promptInput = state.composerDraft
    val localAction = if (!hasAttachments) parseLocalSlashCommand(promptInput) else null
    if (localAction != null) {
        nudgeController.markUsed(NudgeId.SLASH_COMMANDS)
        vm.updateComposerDraft("")
        focusManager.clearFocus()
        keyboardController?.hide()
        dispatchLocalSlashAction(
            action = localAction,
            state = state,
            vm = vm,
            callbacks = LocalSlashCallbacks(
                onOpenUsage = { modals.showUsageSheet = true },
                onOpenWorkspaceTab = { tab -> vm.refreshWorkspace(); modals.openWorkspace(tab) },
                onOpenConfigOption = { opt -> modals.activeConfigSheet = opt },
                onOpenSchedules = { vm.refreshSchedules(); modals.showSchedulesSheet = true },
                onOpenHandoff = { openHandoffOrNotice(state, vm, modals) },
                onOpenPrivateShell = { cwd -> modals.openPrivateShell(cwd = cwd ?: state.cwd) },
                onExport = { shareSessionTranscript(context, state) },
            ),
        )
    } else if (canSend && (promptInput.isNotBlank() || hasAttachments)) {
        vm.sendPrompt(promptInput)
        vm.updateComposerDraft("")
        focusManager.clearFocus()
        keyboardController?.hide()
    }
}

private fun openHandoffOrNotice(
    state: RedstartUiState,
    vm: RedstartViewModel,
    modals: RedstartModalState,
) {
    val sid = state.sessionId
    if (sid.isNullOrBlank()) {
        vm.showBannerNotice("Open a session first before handing it off.")
    } else {
        modals.handoffTarget = HandoffRequestTarget(sid, state.activeAgentId, state.cwd)
    }
}

@Composable
private fun ComposerInputRow(
    state: RedstartUiState,
    promptInput: String,
    onOpenAttach: () -> Unit,
    onDraftChange: (String) -> Unit,
    onEditQueued: (String) -> Unit,
    onSend: () -> Unit,
    onComposerFocusChanged: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(onClick = onOpenAttach, modifier = Modifier.size(38.dp)) {
            Icon(
                imageVector = Icons.Default.AddCircleOutline,
                contentDescription = "Attach or capture",
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        val historyNav = remember { ComposerHistoryNavigator() }
        TextField(
            value = promptInput,
            onValueChange = { next ->
                historyNav.reset()
                onDraftChange(next)
            },
            maxLines = 4,
            keyboardOptions = KeyboardOptions(
                capitalization = KeyboardCapitalization.Sentences,
                imeAction = if (state.enterToSendEnabled) ImeAction.Send else ImeAction.Default,
            ),
            keyboardActions = KeyboardActions(onSend = { onSend() }),
            placeholder = {
                Text(
                    ElicitationReplyHelper.composerPlaceholder(state),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.75f),
                )
            },
            colors = TextFieldDefaults.colors(
                focusedContainerColor = Color.Transparent,
                unfocusedContainerColor = Color.Transparent,
                disabledContainerColor = Color.Transparent,
                focusedIndicatorColor = Color.Transparent,
                unfocusedIndicatorColor = Color.Transparent,
                disabledIndicatorColor = Color.Transparent,
            ),
            modifier = Modifier
                .weight(1f)
                .onFocusChanged { onComposerFocusChanged(it.hasFocus) }
                .nudgeAnchor(NudgeId.FILE_MENTIONS)
                .nudgeAnchor(NudgeId.SLASH_COMMANDS)
                .onPreviewKeyEvent { ev ->
                    handleComposerKeyEvent(
                        ev = ev,
                        state = state,
                        promptInput = promptInput,
                        historyNav = historyNav,
                        onSend = onSend,
                        onEditQueued = onEditQueued,
                        onReplaceDraft = onDraftChange,
                    )
                },
        )
    }
}
