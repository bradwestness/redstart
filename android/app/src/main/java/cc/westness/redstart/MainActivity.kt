package cc.westness.redstart

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.view.KeyEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.Scaffold
import androidx.compose.material3.rememberDrawerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import cc.westness.redstart.ui.theme.RedstartTheme
import cc.westness.redstart.ui.theme.ThemePreference
import com.google.mlkit.vision.barcode.common.Barcode
import com.google.mlkit.vision.codescanner.GmsBarcodeScannerOptions
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val vm: RedstartViewModel by viewModels()
    private val foregroundToken = Any()
    private val notificationPermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { _ -> }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        RedstartNotifications.ensureChannels(this)
        IntentSecurityHelper.publishDynamicShortcuts(this)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            !RedstartNotifications.hasNotificationPermission(this)
        ) {
            notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
        if (IntentSecurityHelper.shouldConsumeLaunchIntent(savedInstanceState, intent)) {
            IntentSecurityHelper.dispatchIncomingIntent(this, intent, vm)
        }
        DebugDemoVoiceHook.attach(this, vm)
        enableEdgeToEdge()
        setContent {
            val state by vm.state.collectAsState()
            RedstartTheme(
                state.themePreference, state.activeAgentId, state.chatFontPreference, state.chatTextSizePreference,
            ) {
                RedstartApp(vm = vm, onScanQr = ::launchQrScanner)
            }
        }
    }

    override fun onStart() {
        super.onStart()
        TurnActionBridge.onActivityStarted(foregroundToken)
        RedstartNotifications.clearCompletionNotification(this)
    }

    override fun onPause() {
        if (!isChangingConfigurations) {
            if (volumeKeyPttActive) {
                volumeKeyPttActive = false
                vm.stopPushToTalk()
            }
            vm.onAppPausing()
        }
        super.onPause()
    }

    override fun onStop() {
        val wentToBackground = TurnActionBridge.onActivityStopped(foregroundToken, isChangingConfigurations)
        if (!isChangingConfigurations) {
            if (volumeKeyPttActive || vm.state.value.isPttLatched) {
                volumeKeyPttActive = false
                vm.stopPushToTalk()
            }
            if (wentToBackground) vm.onAppBackgrounded()
        }
        super.onStop()
    }

    override fun onResume() {
        super.onResume()
        vm.onAppForegrounded()
    }

    private var volumeKeyPttActive = false

    override fun onKeyDown(keyCode: Int, event: KeyEvent?): Boolean {
        val isVolKey = keyCode == KeyEvent.KEYCODE_VOLUME_UP || keyCode == KeyEvent.KEYCODE_VOLUME_DOWN
        val st = vm.state.value
        if (isVolKey && st.volumeKeyPttEnabled && st.serverHandshake?.isHardIncompatible() != true) {
            if (event?.repeatCount == 0 && !volumeKeyPttActive) {
                val hasMic = ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) ==
                    PackageManager.PERMISSION_GRANTED
                if (hasMic) {
                    volumeKeyPttActive = true
                    vm.startPushToTalk()
                }
            }
            return true
        }
        return super.onKeyDown(keyCode, event)
    }

    override fun onKeyUp(keyCode: Int, event: KeyEvent?): Boolean {
        val isVolKey = keyCode == KeyEvent.KEYCODE_VOLUME_UP || keyCode == KeyEvent.KEYCODE_VOLUME_DOWN
        if (isVolKey && volumeKeyPttActive) {
            volumeKeyPttActive = false
            vm.stopPushToTalk()
            return true
        }
        return super.onKeyUp(keyCode, event)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        IntentSecurityHelper.dispatchIncomingIntent(this, intent, vm)
    }

    private fun launchQrScanner() {
        val options = GmsBarcodeScannerOptions.Builder()
            .setBarcodeFormats(Barcode.FORMAT_QR_CODE)
            .enableAutoZoom()
            .build()
        GmsBarcodeScanning.getClient(this, options)
            .startScan()
            .addOnSuccessListener { barcode ->
                barcode.rawValue?.let { vm.applyPairingPayload(it) }
            }
    }

    companion object {
        const val ACTION_QUICK_VOICE = "cc.westness.redstart.ACTION_QUICK_VOICE"
        const val ACTION_NEW_SESSION = "cc.westness.redstart.ACTION_NEW_SESSION"
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun RedstartApp(
    vm: RedstartViewModel,
    onScanQr: () -> Unit,
) {
    val state by vm.state.collectAsState()
    val context = LocalContext.current
    val drawerState = rememberDrawerState(DrawerValue.Closed)
    val scope = rememberCoroutineScope()
    val haptics = LocalHapticFeedback.current
    val modals = remember(vm) {
        RedstartModalState(
            initialTab = state.unifiedMenuTab,
            remoteMetaCoordinator = RemoteSessionMetaCoordinator(core = vm.coreActor.remoteMeta()),
            catalogRevTracker = vm.rt.catalogRevTracker,
        )
    }
    val captureActions = rememberDeviceCaptureActions(
        vm = vm,
        hardIncompatible = state.serverHandshake?.isHardIncompatible() == true,
        haptics = haptics,
        scope = scope,
    )

    RedstartAppEffects(
        state = state,
        vm = vm,
        modals = modals,
        drawerState = drawerState,
        captureActions = captureActions,
    )

    val appVersion = remember(context) {
        runCatching {
            @Suppress("DEPRECATION")
            context.packageManager.getPackageInfo(context.packageName, 0).versionName
        }.getOrNull() ?: "0.1.0"
    }
    val showTailscaleCard = !state.isConnected &&
        state.url.isNotBlank() &&
        !state.isVpnActive &&
        (state.needsTailscaleReminder || TailscaleDetector.isTailscaleUrl(state.url))
    val isDark = when (state.themePreference) {
        ThemePreference.SYSTEM -> isSystemInDarkTheme()
        ThemePreference.LIGHT -> false
        ThemePreference.DARK -> true
    }
    val birdRes = if (isDark) R.drawable.ic_redstart_bird_dark else R.drawable.ic_redstart_bird_light
    val knownCwds = remember(state.cwd, state.recentCwds, state.sessions) {
        (listOf(state.cwd) + state.recentCwds + state.sessions.mapNotNull { it.cwd })
            .map { it.trim() }
            .filter { it.isNotEmpty() }
            .distinct()
            .take(12)
    }

    val latestCwd by rememberUpdatedState(state.cwd)
    val triggerHostFileDownload: (String) -> Unit = remember(vm) {
        { targetPath -> WorkspaceDownloadCoordinator.enqueue(vm, targetPath) }
    }
    val hostSvgProvider = rememberHostSvgProvider(state.url, state.token)
    val hostHighlightProvider = rememberHostHighlightProvider(state.url, state.token)
    val handleWorkspaceFileHref: (String) -> Unit = remember(vm) {
        { href ->
            val resolved = resolveWorkspaceFileHref(href, latestCwd)
            if (resolved != null) {
                if (resolved.isArtifact) {
                    modals.pendingChatDownloadPath = resolved.path
                } else {
                    vm.openWorkspaceFile(resolved.path)
                    modals.openWorkspace(1)
                }
            }
        }
    }
    val workspaceMediaContext = remember(state.url, state.token, latestCwd, vm) {
        WorkspaceMediaContext(
            wsUrl = state.url,
            token = state.token?.ifBlank { null },
            cwd = latestCwd,
            onDownload = { path, cwd -> WorkspaceDownloadCoordinator.enqueue(vm, path, cwd) },
        )
    }
    val nudgeAnchors = remember { NudgeAnchorRegistry() }
    val nudgeController = rememberFeatureNudgeController(state.url, state.token, state.isConnected)
    val nudgePrefs by nudgeController.prefs.collectAsState()
    val hasAnyOverlay = modals.hasAnyOverlay(drawerState.isOpen, state.isConnected, state.cwd.isNotBlank())
    val drawerOpeningOrOpen = drawerState.isOpen || drawerState.targetValue == DrawerValue.Open
    val keyboardDismissState = rememberComposerKeyboardDismissState(
        hasComposerKeyboardBlockingOverlay(state, modals, drawerOpeningOrOpen),
    )

    CompositionLocalProvider(
        LocalWorkspaceFileHandler provides handleWorkspaceFileHref,
        LocalHostSvgFetcher provides hostSvgProvider,
        LocalHostHighlightFetcher provides hostHighlightProvider,
        LocalWorkspaceMediaContext provides workspaceMediaContext,
        LocalNudgeAnchors provides nudgeAnchors,
        LocalNudgeController provides nudgeController,
    ) {
        Box(modifier = Modifier.fillMaxSize()) {
            ModalNavigationDrawer(
                drawerState = drawerState,
                gesturesEnabled = !state.isHandsFreeMode,
                modifier = Modifier.fillMaxSize().suppressBehindHandsFreeMode(state.isHandsFreeMode),
                drawerContent = {
                    MainDrawerContent(
                        state = state,
                        vm = vm,
                        modals = modals,
                        drawerState = drawerState,
                        scope = scope,
                        haptics = haptics,
                    )
                },
            ) {
                if (!state.isHandsFreeMode) {
                    RedstartAlertDialogs(
                        state = state,
                        vm = vm,
                        pendingChatDownloadPath = modals.pendingChatDownloadPath,
                        onDismissChatDownload = { modals.pendingChatDownloadPath = null },
                        onConfirmChatDownload = triggerHostFileDownload,
                        onOpenPrivateShell = { cwd, suggestion ->
                            modals.openPrivateShell(cwd = cwd, suggestion = suggestion)
                        },
                    )
                }
                Scaffold(
                    modifier = Modifier.dismissKeyboardOnOutsidePointer(keyboardDismissState),
                    topBar = {
                        RedstartTopBar(
                            state = state,
                            birdRes = birdRes,
                            showWorkspaceSheet = modals.showWorkspaceSheet,
                            showUsageSheet = modals.showUsageSheet,
                            onOpenDrawer = { scope.launch { drawerState.open() } },
                            onOpenWorkspaceFromTitle = {
                                vm.refreshWorkspace()
                                nudgeController.markUsed(NudgeId.GIT_ACTIONS)
                                modals.openWorkspace(0)
                            },
                            onOpenAttention = { openTopBarAttentionInbox(state, vm, modals) },
                            onToggleUsage = { modals.showUsageSheet = !modals.showUsageSheet },
                            onToggleVoiceReplies = vm::toggleVoiceReplies,
                            onOpenAgentHub = {
                                modals.showAgentHubSheet = true
                            },
                            onOpenPrivateShellTab = { modals.openPrivateShell(cwd = state.cwd, sessionId = it) },
                            onToggleWorkspace = {
                                if (modals.showWorkspaceSheet) {
                                    modals.showWorkspaceSheet = false
                                } else {
                                    vm.refreshWorkspace()
                                    modals.openWorkspace(0)
                                }
                            },
                        )
                    },
                ) { padding ->
                    Column(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(padding)
                            .imePadding()
                            .padding(12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        RedstartStatusBanners(
                            state = state,
                            vm = vm,
                            showTailscaleCard = showTailscaleCard,
                            unifiedSnapshot = modals.unifiedSnapshot,
                            onOpenAttention = { openTopBarAttentionInbox(state, vm, modals) },
                            onOpenPrivateShellTab = { modals.openPrivateShell(cwd = state.cwd, sessionId = it) },
                            onOpenVirtualBrowser = modals::openVirtualBrowser,
                        )
                        RedstartModalSheetsHost(
                            state = state,
                            vm = vm,
                            modals = modals,
                            knownCwds = knownCwds,
                            appVersion = appVersion,
                            birdRes = birdRes,
                            captureActions = captureActions,
                            nudgeController = nudgeController,
                            nudgePrefs = nudgePrefs,
                            scope = scope,
                            onScanQr = onScanQr,
                            onCloseDrawer = { scope.launch { drawerState.close() } },
                            onTriggerHostFileDownload = triggerHostFileDownload,
                        )
                        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                            ChatTimelinePane(state = state, vm = vm, scope = scope, modifier = Modifier.fillMaxSize())
                            ReconnectStatusBanner(
                                visibleCandidate = shouldShowReconnectCandidate(state, showTailscaleCard),
                                connectionState = state.connectionState,
                                onReconnect = vm::reconnectNow,
                                modifier = Modifier.align(Alignment.TopCenter).padding(top = 6.dp),
                            )
                        }
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .trackComposerKeyboardBounds(keyboardDismissState),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            DynamicPanelsStrip(
                                panels = state.sessionPanels,
                                onOpenPanel = { pid -> vm.refreshSessionPanels(); modals.openWorkspace(4, pid) },
                            )
                            ComposerDock(
                                state = state,
                                vm = vm,
                                modals = modals,
                                nudgeController = nudgeController,
                                haptics = haptics,
                                onRequestMicPermission = captureActions.requestMicPermission,
                                onEnterHandsFreeMode = captureActions.requestEnterHandsFreeMode,
                                onComposerFocusChanged = { keyboardDismissState.isComposerFocused = it },
                            )
                        }
                    }
                }
            }
            RedstartNudgeOverlayHost(
                state = state,
                controller = nudgeController,
                anchorRegistry = nudgeAnchors,
                hasActiveOverlay = hasAnyOverlay,
                onTriggerServerUpdate = { ver ->
                    vm.showTransientBanner("Updating server to v$ver…")
                    vm.serverSelfUpdate.triggerUpdate()
                },
                onTipsDisabledNotice = { vm.showTransientBanner("Feature tips turned off") },
            )
            HandsFreeModeHost(
                state = state,
                onCanvasTap = { vm.onHandsFreeModeTap(allowCancelTurn = false) },
                onPrimaryTap = { vm.onHandsFreeModeTap(allowCancelTurn = true) },
                onTogglePause = vm::toggleHandsFreeModePause,
                onExit = vm::exitHandsFreeMode,
            )
        }
    }
}

@Composable
private fun RedstartAppEffects(
    state: RedstartUiState,
    vm: RedstartViewModel,
    modals: RedstartModalState,
    drawerState: androidx.compose.material3.DrawerState,
    captureActions: DeviceCaptureActions,
) {
    val context = LocalContext.current
    val haptics = LocalHapticFeedback.current
    val promptInput = state.composerDraft

    LaunchedEffect(state.sharedDraftText) {
        val incoming = state.sharedDraftText
        if (!incoming.isNullOrBlank()) {
            val next = if (promptInput.isBlank()) incoming else "$promptInput\n$incoming"
            vm.updateComposerDraft(next)
            vm.consumeSharedDraftText()
        }
    }
    LaunchedEffect(state.hapticEventSeq) {
        if (state.hapticEventSeq > 0) haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
    }
    LaunchedEffect(state.pendingQuickVoice, state.isConnected, state.sessionId, state.serverHandshake) {
        val ready = state.pendingQuickVoice &&
            state.isConnected &&
            state.sessionId != null &&
            state.serverHandshake?.isHardIncompatible() != true
        if (ready) {
            vm.consumeQuickVoice()
            val hasMic = ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) ==
                PackageManager.PERMISSION_GRANTED
            if (hasMic) {
                haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                vm.startPushToTalk(
                    draftPrefix = promptInput,
                    allowRawAudio = false,
                    onSent = { vm.updateComposerDraft("") },
                )
            } else {
                captureActions.requestMicPermission()
            }
        }
    }
    LaunchedEffect(state.isHandsFreeMode) {
        if (state.isHandsFreeMode) {
            modals.dismissAllForHandsFreeMode()
            vm.fleet.dismiss()
            if (drawerState.isOpen) drawerState.close()
        }
    }
    val canonicalHostUrl = remember(state.url) { ServerUrlResolver.canonicalHostBaseUrl(state.url) }
    LaunchedEffect(state.activeHostId, canonicalHostUrl) {
        modals.resetForHostSwitch(state.unifiedMenuTab)
    }
    UnifiedDrawerCatalogSyncEffect(state = state, vm = vm, modals = modals, drawerState = drawerState)
}

@Composable
private fun rememberHostSvgProvider(url: String, token: String?): HostSvgProvider = remember(url, token) {
    HostSvgProvider(
        hostKey = ServerUrlResolver.canonicalHostBaseUrl(url),
        export = { kind, source, isDark, maxWidthDp, format, backdrop ->
            HostSvgExportClient.exportDiagram(
                url,
                token,
                DiagramExportRequest(kind, source, isDark, maxWidthDp, format, backdrop),
            )
        },
        fetch = { kind, source, isDark, maxWidthDp ->
            HostSvgClient.fetchRenderedSvg(url, token, kind, source, isDark, maxWidthDp)
        },
    )
}

@Composable
private fun rememberHostHighlightProvider(url: String, token: String?): HostHighlightProvider = remember(url, token) {
    val cleanToken = token?.ifBlank { null }
    HostHighlightProvider(
        hostKey = "${ServerUrlResolver.canonicalHostBaseUrl(url)}|${cleanToken.orEmpty().hashCode()}",
        fetch = { code, lang, path, isDiff ->
            HostHighlightClient.fetchHighlight(url, cleanToken, code, lang, path, isDiff)
        },
    )
}
