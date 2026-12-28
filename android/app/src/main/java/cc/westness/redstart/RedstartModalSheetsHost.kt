package cc.westness.redstart

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import kotlinx.coroutines.CoroutineScope
import cc.westness.redstart.ui.theme.AppearancePreferencesUi
import kotlinx.coroutines.launch

@Composable
internal fun RedstartModalSheetsHost(
    state: RedstartUiState,
    vm: RedstartViewModel,
    modals: RedstartModalState,
    knownCwds: List<String>,
    appVersion: String,
    birdRes: Int,
    captureActions: DeviceCaptureActions,
    nudgeController: FeatureNudgeController,
    nudgePrefs: NudgePrefsSnapshot,
    scope: CoroutineScope,
    onScanQr: () -> Unit,
    onCloseDrawer: () -> Unit,
    onTriggerHostFileDownload: (String) -> Unit,
) {
    HostAndFleetSheets(
        state = state,
        vm = vm,
        onScanQr = onScanQr,
        showMcpHub = modals.showMcpHubSheet,
        onShowMcpHubChange = { modals.showMcpHubSheet = it },
    )
    if (state.isHandsFreeMode) return

    ConnectionEditorSheetHost(state = state, vm = vm, onScanQr = onScanQr)
    WorkspaceAndUsageSheetsHost(
        state = state,
        vm = vm,
        modals = modals,
        onTriggerHostFileDownload = onTriggerHostFileDownload,
    )
    PreferencesAndAuxSheetsHost(
        state = state,
        vm = vm,
        modals = modals,
        knownCwds = knownCwds,
        appVersion = appVersion,
        birdRes = birdRes,
        captureActions = captureActions,
        nudgeController = nudgeController,
        nudgePrefs = nudgePrefs,
    )
    SessionLifecycleSheetsHost(
        state = state,
        vm = vm,
        modals = modals,
        knownCwds = knownCwds,
        scope = scope,
        onCloseDrawer = onCloseDrawer,
    )
}

@Composable
private fun ConnectionEditorSheetHost(
    state: RedstartUiState,
    vm: RedstartViewModel,
    onScanQr: () -> Unit,
) {
    if (!state.showConnectionEditor) return
    var urlInput by remember(state.activeHostId, state.url) { mutableStateOf(state.url) }
    var cwdInput by remember(state.activeHostId, state.cwd) { mutableStateOf(state.cwd) }
    var additionalDirsInput by remember(state.activeHostId, state.additionalDirs) { mutableStateOf(state.additionalDirs) }
    var mcpServersInput by remember(state.activeHostId, state.mcpServersRaw) { mutableStateOf(state.mcpServersRaw) }
    ConnectionSettingsBottomSheet(
        url = urlInput,
        cwd = cwdInput,
        additionalDirs = additionalDirsInput,
        mcpServers = mcpServersInput,
        discoveredHosts = state.discoveredHosts,
        onUrlChange = { urlInput = it },
        onCwdChange = { cwdInput = it },
        onAdditionalDirsChange = {
            additionalDirsInput = it
            vm.updateAdditionalDirs(it)
        },
        onMcpServersChange = {
            mcpServersInput = it
            vm.updateMcpServers(it)
        },
        onConnect = { vm.connectFromSettings(urlInput, cwdInput) },
        onScanQr = {
            vm.toggleConnectionEditor()
            onScanQr()
        },
        onSelectDiscoveredHost = vm::connectToDiscoveredHost,
        onDismiss = vm::toggleConnectionEditor,
    )
}

@Composable
private fun WorkspaceAndUsageSheetsHost(
    state: RedstartUiState,
    vm: RedstartViewModel,
    modals: RedstartModalState,
    onTriggerHostFileDownload: (String) -> Unit,
) {
    modals.activeConfigSheet?.let { opt ->
        ConfigOptionBottomSheet(
            option = opt,
            onDismiss = { modals.activeConfigSheet = null },
            onChoose = { value -> vm.setConfigOption(opt.id, value) },
        )
    }
    if (modals.showAttentionSheet) {
        RedstartAttentionSheetHost(state, vm, modals.attentionInitialAllHosts) {
            modals.showAttentionSheet = false; modals.attentionInitialAllHosts = false
        }
    }
    AgentHubSheetHost(state = state, vm = vm, modals = modals)
    if (modals.showUsageSheet) {
        UsageSheetHost(state = state, vm = vm, onDismiss = { modals.showUsageSheet = false })
    }
    if (modals.showWorkspaceSheet) {
        WorkspaceSheetHost(
            state = state,
            vm = vm,
            modals = modals,
            onTriggerHostFileDownload = onTriggerHostFileDownload,
        )
    }
    if (modals.showPrivateShell) {
        PrivateShellDialog(
            baseWsUrl = state.url,
            token = state.token,
            cwd = modals.privateShellCwd ?: state.cwd,
            initialSuggestion = modals.privateShellSuggestion,
            preferredSessionId = modals.privateShellSessionId,
            tabsChangedSeq = state.ptyTabsChangedSeq,
            onTabsUpdated = vm::syncPtyTabsAttention,
            onDismiss = {
                modals.showPrivateShell = false; modals.privateShellSuggestion = null; modals.privateShellSessionId = null
            },
        )
    }
    VirtualDisplaySheetHost(state = state, modals = modals)
}

@Composable
private fun UsageSheetHost(
    state: RedstartUiState,
    vm: RedstartViewModel,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val usageSnapshot = state.sessionUsage ?: SessionUsageUi(
        usedTokens = state.usedTokens,
        maxTokens = state.maxTokens,
        costAmount = state.sessionCostAmount,
        costCurrency = state.sessionCostCurrency,
    )
    val quotaUrl = state.url.trim()
    val quotaToken = state.token
    val onFetchQuota: (suspend (String?, Boolean, String?) -> AgentQuotaSnapshotUi?)? = remember(quotaUrl, quotaToken) {
        if (quotaUrl.isNotBlank()) {
            { agentId, forceRefresh, scope ->
                AgentQuotaClient.fetch(quotaUrl, quotaToken, agentId, forceRefresh, scope)
            }
        } else {
            null
        }
    }
    UsageInspectorBottomSheet(
        usage = usageSnapshot,
        activeAgentId = state.activeAgentId,
        hasMultipleAgents = state.availableAgents.size > 1,
        onFetchQuota = onFetchQuota,
        onExportTranscript = if (state.items.isNotEmpty()) { { shareSessionTranscript(context, state) } } else null,
        onCompactContext = if (state.sessionId != null && state.isConnected && !state.isGenerating) {
            vm::compactCurrentSession
        } else {
            null
        },
        onDismiss = onDismiss,
    )
}

@Composable
private fun WorkspaceSheetHost(
    state: RedstartUiState,
    vm: RedstartViewModel,
    modals: RedstartModalState,
    onTriggerHostFileDownload: (String) -> Unit,
) {
    WorkspaceInspectorBottomSheet(
        cwd = state.cwd,
        gitStatus = state.gitStatus,
        gitHistory = state.gitHistory,
        gitHistoryPath = state.gitHistoryPath,
        gitHistoryIncludeCheckpoints = state.gitHistoryIncludeCheckpoints,
        files = state.workspaceFiles,
        nestedFiles = state.workspaceNestedFiles,
        filesMeta = state.workspaceFilesMeta,
        fileQuery = state.workspaceFileQuery,
        hostStats = state.hostStats,
        workspaceDiagnostics = state.workspaceDiagnostics,
        activePreview = state.activeFilePreview,
        loadingPreviewTitle = state.loadingFilePreviewTitle,
        previewError = state.filePreviewError,
        isLoading = state.workspaceLoading,
        initialTab = modals.workspaceInitialTab,
        onRefresh = vm::refreshWorkspace,
        onSearchFiles = vm::searchWorkspaceFiles,
        onToggleIncludeExcluded = { vm.searchWorkspaceFiles(state.workspaceFileQuery, !state.workspaceFilesMeta.includeExcluded) },
        onOpenDiff = vm::openGitDiff,
        onOpenAllChanges = vm::openAllChangesDiff,
        onLoadDiffContext = vm::loadDiffContext,
        onOpenFile = vm::openWorkspaceFile,
        onOpenHistory = { path -> vm.openGitHistory(path) },
        onToggleHistoryCheckpoints = { inc -> vm.openGitHistory(null, inc) },
        onOpenCommit = vm::openCommitDiff,
        onClosePreview = vm::closeFilePreview,
        onAttachFile = vm::attachWorkspaceFileToPrompt,
        onDownloadFile = onTriggerHostFileDownload,
        onPollHostStats = { isDark, window ->
            WorkspaceClient.fetchHostStats(state.url.trim(), state.token, state.cwd, isDark, window)
        },
        reviewActions = vm.inlineReview.toActions(state) {
            vm.closeFilePreview()
            modals.showWorkspaceSheet = false
        },
        gitActionsHost = if (state.url.isNotBlank() && state.cwd.isNotBlank()) {
            GitActionsHost(state.url.trim(), state.token, state.cwd, vm::refreshWorkspace, coordinator = vm.gitActions)
        } else {
            null
        },
        onOpenHandoff = state.sessionId?.takeIf { state.isConnected && it.isNotBlank() }?.let { sid ->
            {
                modals.showWorkspaceSheet = false
                modals.handoffTarget = HandoffRequestTarget(sid, state.activeAgentId, state.cwd)
            }
        },
        onOpenTeleport = if (state.isConnected && state.cwd.isNotBlank()) {
            {
                modals.showWorkspaceSheet = false
                modals.teleportTarget = TeleportRequestTarget(state.cwd, state.sessionId, state.activeAgentId)
            }
        } else {
            null
        },
        onOpenMatrix = if (state.isConnected && state.cwd.isNotBlank()) {
            {
                modals.showWorkspaceSheet = false
                modals.showMatrixSheet = true
            }
        } else {
            null
        },
        onOpenPrivateShell = if (state.url.isNotBlank()) { { modals.openPrivateShell(cwd = state.cwd) } } else null,
        onOpenVirtualBrowser = if (state.url.isNotBlank()) { { modals.openVirtualBrowser() } } else null,
        panels = state.sessionPanels,
        focusPanelId = modals.workspaceFocusPanelId,
        onConsumeFocusPanel = { modals.workspaceFocusPanelId = null },
        onRefreshPanels = vm::refreshSessionPanels,
        onTogglePanelChecklist = vm::togglePanelChecklist,
        onInvokePanelAction = vm::invokePanelAction,
        onDismissPanel = vm::dismissSessionPanel,
        onDismiss = { modals.workspaceFocusPanelId = null; modals.showWorkspaceSheet = false },
    )
}

@Composable
private fun PreferencesAndAuxSheetsHost(
    state: RedstartUiState,
    vm: RedstartViewModel,
    modals: RedstartModalState,
    knownCwds: List<String>,
    appVersion: String,
    birdRes: Int,
    captureActions: DeviceCaptureActions,
    nudgeController: FeatureNudgeController,
    nudgePrefs: NudgePrefsSnapshot,
) {
    if (modals.showSessionAudioSheet) {
        SessionAudioBottomSheet(
            voiceRepliesEnabled = state.voiceRepliesEnabled,
            conciseModeEnabled = state.conciseModeEnabled,
            handsFreeEnabled = state.handsFreeEnabled,
            rawAudioPromptsEnabled = state.rawAudioPromptsEnabled,
            volumeKeyPttEnabled = state.volumeKeyPttEnabled,
            mediaButtonEnabled = state.mediaButtonEnabled,
            pttAutoSendEnabled = state.pttAutoSendEnabled,
            enterToSendEnabled = state.enterToSendEnabled,
            busySendMode = state.busySendMode,
            autoArchiveDays = state.autoArchiveDays,
            appearance = AppearancePreferencesUi(
                state.themePreference, state.chatFontPreference, state.chatTextSizePreference,
                vm::setThemePreference, vm::setChatFontPreference, vm::setChatTextSizePreference,
            ),
            agentSupportsAudio = state.agentCapabilities?.audioPrompt == true,
            authSupportsLogout = state.authSupportsLogout,
            authMethodsCount = state.authMethods.size,
            isSpeaking = state.isSpeaking,
            onToggleVoiceReplies = vm::toggleVoiceReplies,
            onConciseModeChange = vm::setConciseModeEnabled,
            onHandsFreeChange = vm::setHandsFreeEnabled,
            onRawAudioChange = vm::setRawAudioPromptsEnabled,
            onVolumeKeyPttChange = vm::setVolumeKeyPttEnabled,
            onMediaButtonChange = vm::setMediaButtonEnabled,
            onPttAutoSendChange = vm::setPttAutoSendEnabled,
            onEnterToSendChange = vm::setEnterToSendEnabled,
            onBusySendModeChange = vm::setBusySendMode,
            onAutoArchiveDaysChange = { days ->
                vm.setAutoArchiveDays(days)
                modals.unifiedRefreshTick += 1
            },
            onOpenAbout = { modals.showAboutSheet = true },
            onOpenAuth = { modals.showAuthSheet = true },
            onStopSpeaking = vm::stopSpeaking,
            onOpenVoiceSettings = { modals.showVoiceSettingsSheet = true },
            onEnterHandsFreeMode = captureActions.requestEnterHandsFreeMode,
            featureTipsEnabled = nudgePrefs.enabled,
            onFeatureTipsEnabledChange = nudgeController::setTipsEnabled,
            onResetFeatureTips = {
                nudgeController.resetAll()
                vm.showTransientBanner("Feature tips reset")
            },
            pushHost = PushHostContext(state.activeHostId, state.hostName, state.url, state.token),
            onDismiss = { modals.showSessionAudioSheet = false },
        )
    }
    if (modals.showAttachSheet) {
        AttachActionBottomSheet(
            canAttachImages = state.agentCapabilities?.imagePrompt != false,
            onTakePhoto = { captureActions.launchCamera(false) },
            onScanDocument = captureActions.launchDocumentScanner,
            onScanTextOcr = { captureActions.launchCamera(true) },
            onPickPhoto = captureActions.launchPhotoPicker,
            onAttachLocation = captureActions.launchLocation,
            onDismiss = { modals.showAttachSheet = false },
        )
    }
    if (modals.showVoiceSettingsSheet) {
        VoiceSettingsBottomSheet(
            voices = state.availableVoices,
            selectedVoiceName = state.selectedVoiceName,
            speechRate = state.speechRate,
            speechPitch = state.speechPitch,
            onSelectVoice = vm::selectVoice,
            onSpeechRateChange = vm::setSpeechRate,
            onSpeechPitchChange = vm::setSpeechPitch,
            onPreview = vm::previewVoice,
            onDismiss = { modals.showVoiceSettingsSheet = false },
        )
    }
    if (modals.showSchedulesSheet) {
        RedstartSchedulesSheetHost(
            state = state,
            vm = vm,
            knownCwds = knownCwds,
            onDismiss = { modals.showSchedulesSheet = false },
        )
    }
    if (modals.showAboutSheet) {
        AboutBottomSheet(
            versionName = appVersion,
            birdDrawableRes = birdRes,
            onDismiss = { modals.showAboutSheet = false },
            serverSection = {
                ConnectedHostVersionCard(
                    handshake = state.serverHandshake,
                    onManageInHosts = {
                        modals.showAboutSheet = false
                        vm.openHostManager()
                    },
                )
            },
        )
    }
    val activeAuthPrompt = state.pendingAuthPrompt
    if (activeAuthPrompt != null || modals.showAuthSheet) {
        AuthLifecycleDialog(
            title = if (activeAuthPrompt != null) "Authentication Required" else "Agent Authentication",
            message = activeAuthPrompt?.message ?: "Choose an authentication method or sign out of the current agent.",
            supportsLogout = state.authSupportsLogout,
            methods = activeAuthPrompt?.methods?.ifEmpty { state.authMethods } ?: state.authMethods,
            onAuthenticate = vm::authenticateAgent,
            onLogout = vm::logoutAgent,
            onDismiss = {
                modals.showAuthSheet = false
                vm.dismissAuthPrompt()
            },
        )
    }
}

@Composable
private fun SessionLifecycleSheetsHost(
    state: RedstartUiState,
    vm: RedstartViewModel,
    modals: RedstartModalState,
    knownCwds: List<String>,
    scope: CoroutineScope,
    onCloseDrawer: () -> Unit,
) {
    SessionDrawerSheetsHost(
        state = state,
        vm = vm,
        knownCwds = knownCwds,
        sessionActionsTarget = modals.sessionActionsTarget,
        showNewSessionSheet = modals.showNewSessionRepoSheet,
        startInWorktreeMode = modals.newSessionWorktreeMode,
        cleanupTarget = modals.worktreeCleanupTarget,
        onDismissSessionActions = {
            modals.sessionActionsTarget = null
            modals.sessionActionsItem = null
        },
        onDismissNewSession = { modals.showNewSessionRepoSheet = false },
        onDismissCleanup = { modals.worktreeCleanupTarget = null },
        onCloseDrawer = onCloseDrawer,
        sessionActionsItem = modals.sessionActionsItem,
        onSessionMetaMutated = { modals.unifiedRefreshTick += 1 },
        onDispatchRemoteMeta = { remote, pinned, archived ->
            dispatchRemoteSessionMeta(remote, state, vm, modals, scope, pinned, archived)
        },
        onRequestTeleport = { target -> modals.teleportTarget = target },
        onRequestHandoff = { target -> modals.handoffTarget = target },
    )
    modals.handoffTarget?.let { target ->
        SessionHandoffBottomSheet(
            wsUrl = state.url,
            token = state.token,
            target = target,
            initialAgents = state.availableAgents,
            onHandoffSuccess = { res ->
                modals.handoffTarget = null
                val via = res.remoteHostName?.let { " (via $it)" }.orEmpty()
                val fallbackDraft = if (!res.seeded) res.seedPrompt.takeIf { it.isNotBlank() } else null
                vm.selectAgentAndSession(res.agentId, res.sessionId, res.cwd, prefillDraft = fallbackDraft)
                val notice = when {
                    res.seeded -> "Handed off session to ${res.agentLabel}$via"
                    fallbackDraft != null -> "Handed off to ${res.agentLabel}$via — auto-send failed; handoff prompt placed in composer"
                    else -> "Handed off to ${res.agentLabel}$via — auto-send failed"
                }
                vm.showBannerNotice(notice)
            },
            onDismiss = { modals.handoffTarget = null },
        )
    }
    modals.teleportTarget?.let { target ->
        WorktreeTeleportBottomSheet(
            wsUrl = state.url,
            token = state.token,
            target = target,
            activeAgentId = state.activeAgentId,
            onTeleportSuccess = { res ->
                modals.teleportTarget = null
                handleTeleportSuccess(vm, res)
            },
            onDismiss = { modals.teleportTarget = null },
        )
    }
    if (modals.showMatrixSheet && state.isConnected && state.cwd.isNotBlank()) {
        FleetMatrixBottomSheet(
            wsUrl = state.url,
            token = state.token,
            cwd = state.cwd,
            onOpenWorktreeSession = { leg ->
                modals.showMatrixSheet = false
                scope.launch { openMatrixWorktreeSession(state, vm, leg) }
            },
            onDismiss = { modals.showMatrixSheet = false },
        )
    }
}

private fun handleTeleportSuccess(vm: RedstartViewModel, res: TeleportResultUi) {
    val sid = res.sessionId
    if (sid.isNullOrBlank()) {
        vm.showBannerNotice("Teleported worktree to ${res.hostName}: ${res.worktreePath}")
        return
    }
    val ok = vm.fleet.jumpToHostSession(
        hostId = res.hostId,
        hostWsUrl = "",
        hostWebUrl = res.hostWebUrl,
        isSelf = res.isSelf,
        sessionId = sid,
        agentId = res.agentId,
        prefillDraft = res.handoffPrompt,
        fallbackCwd = res.worktreePath,
    )
    if (ok) {
        vm.showBannerNotice("Teleported to ${res.hostName} (${res.branch})")
    } else {
        vm.openHostManager()
    }
}
