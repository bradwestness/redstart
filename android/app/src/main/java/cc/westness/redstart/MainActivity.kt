package cc.westness.redstart

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.KeyEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.IntentSenderRequest
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.VolumeOff
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.AddCircleOutline
import androidx.compose.material.icons.filled.ArrowDownward
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Link
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Settings
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.core.content.ContextCompat
import androidx.compose.material3.Button
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.NavigationDrawerItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.rememberDrawerState
import cc.westness.redstart.ui.theme.RedstartTheme
import cc.westness.redstart.ui.theme.ThemePreference
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.google.mlkit.vision.barcode.common.Barcode
import com.google.mlkit.vision.codescanner.GmsBarcodeScannerOptions
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning
import com.google.mlkit.vision.documentscanner.GmsDocumentScannerOptions
import com.google.mlkit.vision.documentscanner.GmsDocumentScanning
import com.google.mlkit.vision.documentscanner.GmsDocumentScanningResult
import kotlinx.coroutines.launch
import uniffi.redstart_core.ConfigOptionInfo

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
        enableEdgeToEdge()
        setContent {
            val state by vm.state.collectAsState()
            RedstartTheme(
                preference = state.themePreference,
                agentId = state.activeAgentId,
            ) {
                RedstartApp(
                    vm = vm,
                    onScanQr = ::launchQrScanner,
                )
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
            if (wentToBackground) {
                vm.onAppBackgrounded()
            }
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
                val hasMic = ContextCompat.checkSelfPermission(
                    this,
                    Manifest.permission.RECORD_AUDIO,
                ) == PackageManager.PERMISSION_GRANTED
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
        val scanner = GmsBarcodeScanning.getClient(this, options)
        scanner.startScan()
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
    var pendingEnterDrivingMode by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf(false) }
    val micPermissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission(),
    ) { granted ->
        val enterDriving = pendingEnterDrivingMode
        pendingEnterDrivingMode = false
        if (granted && enterDriving) {
            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
            vm.enterDrivingMode()
        } else if (!granted) {
            vm.dismissBanner()
        }
    }
    val requestEnterDrivingMode: () -> Unit = {
        if (state.serverHandshake?.isHardIncompatible() != true) {
            val hasMic = ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) ==
                PackageManager.PERMISSION_GRANTED
            if (hasMic) {
                haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                vm.enterDrivingMode()
            } else {
                pendingEnterDrivingMode = true
                micPermissionLauncher.launch(Manifest.permission.RECORD_AUDIO)
            }
        }
    }
    val photoPickerLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.PickVisualMedia(),
    ) { uri ->
        if (uri != null) {
            vm.attachImageUri(uri)
        }
    }
    var pendingCameraUriString by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf<String?>(null) }
    var pendingCameraForOcr by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf(false) }
    val cameraLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.TakePicture(),
    ) { success ->
        val uri = pendingCameraUriString?.let { Uri.parse(it) }
        val forOcr = pendingCameraForOcr
        pendingCameraUriString = null
        pendingCameraForOcr = false
        if (success && uri != null) {
            if (forOcr) {
                scope.launch {
                    try {
                        DeviceCaptureHelpers.recognizeTextFromUri(context, uri)
                            .onSuccess { extracted ->
                                if (extracted.isNotBlank()) {
                                    vm.appendDraftText(extracted)
                                } else {
                                    vm.showTransientBanner("No text detected in photo")
                                }
                            }
                            .onFailure { err ->
                                vm.showTransientBanner("OCR failed: ${err.message ?: "unknown error"}")
                            }
                    } finally {
                        DeviceCaptureHelpers.deleteCaptureUri(context, uri)
                    }
                }
            } else {
                vm.attachImageUri(uri, deleteCaptureAfterEncode = true)
            }
        } else if (uri != null) {
            DeviceCaptureHelpers.deleteCaptureUri(context, uri)
        }
    }
    val cameraPermissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission(),
    ) { granted ->
        if (granted) {
            val uri = DeviceCaptureHelpers.createCameraCaptureUri(context)
            pendingCameraUriString = uri.toString()
            cameraLauncher.launch(uri)
        } else {
            pendingCameraForOcr = false
            vm.showTransientBanner("Camera permission required")
        }
    }
    val docScannerLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.StartIntentSenderForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            val scanResult = GmsDocumentScanningResult.fromActivityResultIntent(result.data)
            val pages = scanResult?.pages.orEmpty()
            for (page in pages) {
                vm.attachImageUri(page.imageUri)
            }
        }
    }
    val locationPermissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission(),
    ) { granted ->
        if (granted) {
            scope.launch {
                DeviceCaptureHelpers.resolveCurrentLocationTag(context)
                    .onSuccess { tag -> vm.appendDraftText(tag) }
                    .onFailure { err ->
                        vm.showTransientBanner(err.message ?: "Could not fetch location")
                    }
            }
        } else {
            vm.showTransientBanner("Location permission denied")
        }
    }
    fun launchCameraCapture(forOcr: Boolean) {
        pendingCameraForOcr = forOcr
        val hasCamera = ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.CAMERA,
        ) == PackageManager.PERMISSION_GRANTED
        if (hasCamera) {
            val uri = DeviceCaptureHelpers.createCameraCaptureUri(context)
            pendingCameraUriString = uri.toString()
            cameraLauncher.launch(uri)
        } else {
            cameraPermissionLauncher.launch(Manifest.permission.CAMERA)
        }
    }
    fun launchDocumentScanner() {
        val activity = context as? Activity ?: return
        val options = GmsDocumentScannerOptions.Builder()
            .setGalleryImportAllowed(true)
            .setPageLimit(5)
            .setResultFormats(GmsDocumentScannerOptions.RESULT_FORMAT_JPEG)
            .setScannerMode(GmsDocumentScannerOptions.SCANNER_MODE_FULL)
            .build()
        GmsDocumentScanning.getClient(options)
            .getStartScanIntent(activity)
            .addOnSuccessListener { intentSender ->
                docScannerLauncher.launch(IntentSenderRequest.Builder(intentSender).build())
            }
            .addOnFailureListener { err ->
                vm.showTransientBanner("Document scanner unavailable: ${err.message ?: "error"}")
            }
    }
    fun launchLocationContext() {
        val hasLocation = ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.ACCESS_COARSE_LOCATION,
        ) == PackageManager.PERMISSION_GRANTED
        if (hasLocation) {
            scope.launch {
                DeviceCaptureHelpers.resolveCurrentLocationTag(context)
                    .onSuccess { tag -> vm.appendDraftText(tag) }
                    .onFailure { err ->
                        vm.showTransientBanner(err.message ?: "Could not fetch location")
                    }
            }
        } else {
            locationPermissionLauncher.launch(Manifest.permission.ACCESS_COARSE_LOCATION)
        }
    }
    var showAttachSheet by remember { mutableStateOf(false) }

    var urlInput by remember(state.activeHostId, state.url) { mutableStateOf(state.url) }
    var cwdInput by remember(state.activeHostId, state.cwd) { mutableStateOf(state.cwd) }
    var additionalDirsInput by remember(state.activeHostId, state.additionalDirs) { mutableStateOf(state.additionalDirs) }
    var mcpServersInput by remember(state.activeHostId, state.mcpServersRaw) { mutableStateOf(state.mcpServersRaw) }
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
        if (state.hapticEventSeq > 0) {
            haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
        }
    }
    LaunchedEffect(state.pendingQuickVoice, state.isConnected, state.sessionId, state.serverHandshake) {
        if (state.pendingQuickVoice && state.isConnected && state.sessionId != null && state.serverHandshake?.isHardIncompatible() != true) {
            vm.consumeQuickVoice()
            val hasMic = ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.RECORD_AUDIO,
            ) == PackageManager.PERMISSION_GRANTED
            if (hasMic) {
                haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                vm.startPushToTalk(
                    draftPrefix = promptInput,
                    allowRawAudio = false,
                    onSent = { vm.updateComposerDraft("") },
                )
            } else {
                micPermissionLauncher.launch(Manifest.permission.RECORD_AUDIO)
            }
        }
    }
    var showNewSessionRepoSheet by remember { mutableStateOf(false) }
    var newSessionWorktreeMode by remember { mutableStateOf(false) }
    var worktreeCleanupTarget by remember { mutableStateOf<WorktreeCleanupTarget?>(null) }
    var sessionActionsTarget by remember { mutableStateOf<uniffi.redstart_core.SessionInfo?>(null) }
    var activeConfigSheet by remember { mutableStateOf<ConfigOptionInfo?>(null) }
    var showSessionAudioSheet by remember { mutableStateOf(false) }
    var showWorkspaceSheet by remember { mutableStateOf(false) }
    var workspaceInitialTab by remember { mutableStateOf(0) }
    var showVoiceSettingsSheet by remember { mutableStateOf(false) }
    var showSchedulesSheet by remember { mutableStateOf(false) }
    var showAboutSheet by remember { mutableStateOf(false) }
    var showAuthSheet by remember { mutableStateOf(false) }
    var showUsageSheet by remember { mutableStateOf(false) }
    var showAttentionSheet by remember { mutableStateOf(false) }
    var searchAllHosts by remember { mutableStateOf(false) }
    LaunchedEffect(state.isDrivingMode) {
        if (state.isDrivingMode) {
            showAttachSheet = false
            showNewSessionRepoSheet = false
            worktreeCleanupTarget = null
            sessionActionsTarget = null
            activeConfigSheet = null
            showSessionAudioSheet = false
            showWorkspaceSheet = false
            showVoiceSettingsSheet = false
            showSchedulesSheet = false
            showAboutSheet = false
            showAuthSheet = false
            showUsageSheet = false
            showAttentionSheet = false
            vm.fleet.dismiss()
            if (drawerState.isOpen) drawerState.close()
        }
    }
    LaunchedEffect(state.activeHostId, state.url) {
        worktreeCleanupTarget = null
        showNewSessionRepoSheet = false
        searchAllHosts = false
    }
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
    val pinnedCount = remember(state.sessions, state.pinnedSessionIds, state.archivedSessionIds) {
        state.sessions.count { it.id in state.pinnedSessionIds && it.id !in state.archivedSessionIds }
    }
    val archivedCount = remember(state.sessions, state.archivedSessionIds) {
        state.sessions.count { it.id in state.archivedSessionIds }
    }
    val filteredSessions = remember(
        state.sessions,
        state.sessionId,
        state.pinnedSessionIds,
        state.archivedSessionIds,
        state.sessionFilter,
        state.sessionSearchQuery,
        state.searchSnippets,
    ) {
        val q = state.sessionSearchQuery.trim()
        val base = if (q.isNotEmpty()) {
            state.sessions.filter { s ->
                s.title?.contains(q, ignoreCase = true) == true ||
                    s.cwd?.contains(q, ignoreCase = true) == true ||
                    s.id.contains(q, ignoreCase = true) ||
                    s.id in state.searchSnippets
            }
        } else {
            when (state.sessionFilter) {
                SessionFilter.RECENT -> state.sessions.filterNot { it.id in state.archivedSessionIds }
                SessionFilter.PINNED -> state.sessions.filter {
                    it.id in state.pinnedSessionIds && it.id !in state.archivedSessionIds
                }
                SessionFilter.ARCHIVED -> state.sessions.filter { it.id in state.archivedSessionIds }
                SessionFilter.ALL -> state.sessions
            }
        }
        val pinned = base.filter { it.id in state.pinnedSessionIds }
        val rest = base.filterNot { it.id in state.pinnedSessionIds }
        pinned + rest
    }
    val recentLimit = 5
    val isCappedRecent = state.sessionSearchQuery.isBlank() &&
        state.sessionFilter == SessionFilter.RECENT &&
        filteredSessions.size > recentLimit
    val visibleSessions = remember(filteredSessions, isCappedRecent, state.sessionId) {
        if (!isCappedRecent) {
            filteredSessions
        } else {
            val top = filteredSessions.take(recentLimit)
            val current = state.sessionId?.let { sid ->
                if (top.any { it.id == sid }) null else filteredSessions.firstOrNull { it.id == sid }
            }
            if (current != null) top + current else top
        }
    }

    var pendingChatDownloadPath by remember { mutableStateOf<String?>(null) }
    val latestCwd by rememberUpdatedState(state.cwd)
    val triggerHostFileDownload: (String) -> Unit = remember(vm) {
        { targetPath -> WorkspaceDownloadCoordinator.enqueue(vm, targetPath) }
    }
    val hostSvgProvider = remember(state.url, state.token) {
        val url = state.url
        val tok = state.token
        HostSvgProvider(
            hostKey = ServerUrlResolver.canonicalHostBaseUrl(url),
            export = { kind, source, isDark, maxWidthDp, format, backdrop ->
                HostSvgExportClient.exportDiagram(
                    url,
                    tok,
                    DiagramExportRequest(kind, source, isDark, maxWidthDp, format, backdrop),
                )
            },
            fetch = { kind, source, isDark, maxWidthDp ->
                HostSvgClient.fetchRenderedSvg(url, tok, kind, source, isDark, maxWidthDp)
            },
        )
    }

    val hostHighlightProvider = remember(state.url, state.token) {
        val url = state.url
        val tok = state.token?.ifBlank { null }
        HostHighlightProvider(
            hostKey = "${ServerUrlResolver.canonicalHostBaseUrl(url)}|${tok.orEmpty().hashCode()}",
            fetch = { code, lang, path, isDiff ->
                HostHighlightClient.fetchHighlight(url, tok, code, lang, path, isDiff)
            },
        )
    }

    val handleWorkspaceFileHref: (String) -> Unit = remember(vm) {
        { href ->
            val resolved = resolveWorkspaceFileHref(href, latestCwd)
            if (resolved != null) {
                if (resolved.isArtifact || !resolved.isRelative) {
                    pendingChatDownloadPath = resolved.path
                } else {
                    workspaceInitialTab = 1
                    vm.openWorkspaceFile(resolved.path)
                    showWorkspaceSheet = true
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
        gesturesEnabled = !state.isDrivingMode,
        modifier = Modifier
            .fillMaxSize()
            .suppressBehindDrivingMode(state.isDrivingMode),
        drawerContent = {
            ModalDrawerSheet {
                DrawerHeaderBar(
                    hostName = state.hostName,
                    activeHostId = state.activeHostId,
                    activeUrl = state.url,
                    savedHosts = state.savedHosts,
                    onClose = { scope.launch { drawerState.close() } },
                    onSelectHost = { host ->
                        if (host.id != state.activeHostId) { nudgeController.markUsed(NudgeId.HOST_SWITCHER); vm.selectHostProfile(host) }
                        scope.launch { drawerState.close() }
                    },
                    onManageHosts = {
                        scope.launch { drawerState.close() }
                        vm.openHostManager()
                    },
                    onScanQr = {
                        scope.launch { drawerState.close() }
                        onScanQr()
                    },
                    onNewSession = {
                        newSessionWorktreeMode = false
                        showNewSessionRepoSheet = true
                    },
                )
                HorizontalDivider()
                if (state.availableAgents.isNotEmpty()) {
                    LazyRow(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 12.dp, vertical = 6.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        items(state.availableAgents, key = { it.id }) { agent ->
                            val agentBusy = state.activeTurns.values.any { it.agentId == agent.id }
                            FilterChip(
                                selected = agent.id == state.activeAgentId,
                                onClick = {
                                    if (agent.id != state.activeAgentId) vm.selectAgent(agent)
                                    scope.launch { drawerState.close() }
                                },
                                label = { Text(agent.label) },
                                trailingIcon = if (agentBusy) {
                                    {
                                        Surface(
                                            shape = CircleShape,
                                            color = MaterialTheme.colorScheme.primary,
                                            modifier = Modifier.size(7.dp),
                                        ) {}
                                    }
                                } else null,
                            )
                        }
                    }
                    HorizontalDivider()
                }
                // Compact search + Active / Pinned / Archived / All filter bar.
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Surface(
                        shape = RoundedCornerShape(14.dp),
                        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(
                                imageVector = Icons.Default.Search,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(18.dp),
                            )
                            TextField(
                                value = state.sessionSearchQuery,
                                onValueChange = { q ->
                                    vm.updateSessionSearch(q)
                                    if (searchAllHosts) vm.fleet.updateSearchQuery(q)
                                },
                                singleLine = true,
                                placeholder = {
                                    Text(
                                        "Search sessions & messages…",
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.75f),
                                    )
                                },
                                textStyle = MaterialTheme.typography.bodySmall,
                                colors = TextFieldDefaults.colors(
                                    focusedContainerColor = Color.Transparent,
                                    unfocusedContainerColor = Color.Transparent,
                                    disabledContainerColor = Color.Transparent,
                                    focusedIndicatorColor = Color.Transparent,
                                    unfocusedIndicatorColor = Color.Transparent,
                                    disabledIndicatorColor = Color.Transparent,
                                ),
                                modifier = Modifier.weight(1f),
                            )
                            if (state.sessionSearchQuery.isNotEmpty()) {
                                IconButton(
                                    onClick = {
                                        vm.updateSessionSearch("")
                                        if (searchAllHosts) vm.fleet.updateSearchQuery("")
                                    },
                                    modifier = Modifier.size(28.dp),
                                ) {
                                    Icon(
                                        imageVector = Icons.Default.Close,
                                        contentDescription = "Clear search",
                                        modifier = Modifier.size(16.dp),
                                    )
                                }
                            }
                        }
                    }

                    if (state.isConnected && state.sessionSearchQuery.isNotBlank()) {
                        FilterChip(
                            selected = searchAllHosts,
                            onClick = {
                                searchAllHosts = !searchAllHosts
                                vm.fleet.updateSearchQuery(if (searchAllHosts) state.sessionSearchQuery else "")
                            },
                            label = { Text("All hosts") },
                        )
                    } else if (state.sessionSearchQuery.isBlank() &&
                        (state.sessions.size > recentLimit || pinnedCount > 0 || archivedCount > 0)
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .horizontalScroll(rememberScrollState()),
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            FilterChip(
                                selected = state.sessionFilter == SessionFilter.RECENT,
                                onClick = { vm.setSessionFilter(SessionFilter.RECENT) },
                                label = { Text("Recent") },
                            )
                            if (pinnedCount > 0) {
                                FilterChip(
                                    selected = state.sessionFilter == SessionFilter.PINNED,
                                    onClick = { vm.setSessionFilter(SessionFilter.PINNED) },
                                    label = { Text("Pinned ($pinnedCount)") },
                                )
                            }
                            if (archivedCount > 0) {
                                FilterChip(
                                    selected = state.sessionFilter == SessionFilter.ARCHIVED,
                                    onClick = { vm.setSessionFilter(SessionFilter.ARCHIVED) },
                                    label = { Text("Archived ($archivedCount)") },
                                )
                            }
                            FilterChip(
                                selected = state.sessionFilter == SessionFilter.ALL,
                                onClick = { vm.setSessionFilter(SessionFilter.ALL) },
                                label = { Text("All (${state.sessions.size})") },
                            )
                        }
                    }
                }
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth(),
                ) {
                    val showRemoteSearch = searchAllHosts && state.isConnected && state.sessionSearchQuery.isNotBlank()
                    if (visibleSessions.isEmpty() && !showRemoteSearch) {
                        Text(
                            text = when {
                                state.sessionSearchQuery.isNotBlank() -> "No matching sessions or messages."
                                state.sessionFilter == SessionFilter.ARCHIVED -> "No archived sessions."
                                state.sessionFilter == SessionFilter.PINNED -> "No pinned sessions."
                                else -> "No recent sessions yet."
                            },
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                        )
                    } else {
                        @OptIn(ExperimentalFoundationApi::class)
                        LazyColumn(modifier = Modifier.fillMaxSize()) {
                        items(visibleSessions, key = { it.id }) { session ->
                            val isSelected = session.id == state.sessionId
                            val isPinned = session.id in state.pinnedSessionIds
                            val isAwaitingAttention = session.id in state.sessionsAwaitingAttention
                            val activeTurn = state.activeTurns[session.id]
                            val snippet = if (state.sessionSearchQuery.isNotBlank()) {
                                state.searchSnippets[session.id]
                            } else {
                                null
                            }
                            Surface(
                                shape = RoundedCornerShape(6.dp),
                                color = if (isSelected) {
                                    MaterialTheme.colorScheme.secondaryContainer
                                } else {
                                    Color.Transparent
                                },
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 10.dp, vertical = 2.dp)
                                    .clip(RoundedCornerShape(6.dp))
                                    .combinedClickable(
                                        onClick = {
                                            vm.selectSession(session)
                                            scope.launch { drawerState.close() }
                                        },
                                        onLongClick = {
                                            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                                            sessionActionsTarget = session
                                        },
                                    ),
                            ) {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(start = 16.dp, end = 6.dp, top = 8.dp, bottom = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                ) {
                                    if (isPinned) {
                                        Icon(
                                            imageVector = Icons.Default.PushPin,
                                            contentDescription = "Pinned",
                                            tint = MaterialTheme.colorScheme.primary,
                                            modifier = Modifier.size(14.dp),
                                        )
                                    }
                                    if (isAwaitingAttention && !isSelected) {
                                        Surface(
                                            shape = CircleShape,
                                            color = MaterialTheme.colorScheme.primary,
                                            modifier = Modifier.size(8.dp),
                                        ) {}
                                    }
                                    Column(
                                        modifier = Modifier.weight(1f),
                                        verticalArrangement = Arrangement.spacedBy(2.dp),
                                    ) {
                                        Text(
                                            text = session.title?.takeIf { it.isNotBlank() }
                                                ?: if (isSelected) "New session" else session.id.take(12),
                                            style = MaterialTheme.typography.labelLarge,
                                            color = if (isSelected) {
                                                MaterialTheme.colorScheme.onSecondaryContainer
                                            } else {
                                                MaterialTheme.colorScheme.onSurfaceVariant
                                            },
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                        SessionCwdBadgeRow(cwd = session.cwd, isSelected = isSelected)
                                        val sessionWt = remember(state.worktrees, session.cwd) { WorktreeLogic.findWorktreeForCwd(state.worktrees, session.cwd) }
                                        if (sessionWt != null) {
                                            WorktreeSessionBadgeRow(sessionWt) { worktreeCleanupTarget = WorktreeCleanupTarget(sessionWt, session.id) }
                                        }
                                        if (activeTurn != null) {
                                            Row(
                                                verticalAlignment = Alignment.CenterVertically,
                                                horizontalArrangement = Arrangement.spacedBy(5.dp),
                                            ) {
                                                Surface(
                                                    shape = CircleShape,
                                                    color = MaterialTheme.colorScheme.primary,
                                                    modifier = Modifier.size(6.dp),
                                                ) {}
                                                Text(
                                                    text = activeTurn.label.ifBlank { "Working…" },
                                                    style = MaterialTheme.typography.labelSmall,
                                                    color = MaterialTheme.colorScheme.primary,
                                                    maxLines = 1,
                                                    overflow = TextOverflow.Ellipsis,
                                                )
                                            }
                                        }
                                        if (snippet != null) {
                                            Text(
                                                text = snippet,
                                                style = MaterialTheme.typography.bodySmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.75f),
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                        }
                                    }
                                    IconButton(
                                        onClick = { sessionActionsTarget = session },
                                        modifier = Modifier.size(30.dp),
                                    ) {
                                        Icon(
                                            imageVector = Icons.Default.MoreVert,
                                            contentDescription = "Session options",
                                            tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.7f),
                                            modifier = Modifier.size(18.dp),
                                        )
                                    }
                                }
                            }
                        }

                        if (isCappedRecent) {
                            item(key = "toggle_all_sessions") {
                                TextButton(
                                    onClick = { vm.setSessionFilter(SessionFilter.ALL) },
                                    modifier = Modifier.padding(horizontal = 12.dp),
                                ) {
                                    Text("Show all (${filteredSessions.size})…")
                                }
                            }
                        }
                        if (showRemoteSearch) {
                            item(key = "remote_search_hits") {
                                DrawerRemoteSearchSection(
                                    query = state.sessionSearchQuery,
                                    fleet = state.fleet,
                                    onJumpHit = { hit ->
                                        scope.launch { drawerState.close() }
                                        if (!vm.fleet.jumpToHostSession(hit.hostId, hit.hostWsUrl, hit.hostWebUrl, hit.isSelf, hit.sessionId)) {
                                            vm.openHostManager()
                                        }
                                    },
                                )
                            }
                        }
                    }
                    }
                }
                DrawerFooterDock(
                    activeScheduleCount = state.schedules.count { it.enabled },
                    schedulesSelected = showSchedulesSheet,
                    prefsSelected = showSessionAudioSheet || showVoiceSettingsSheet,
                    settingsSelected = state.showConnectionEditor,
                    onOpenSchedules = {
                        scope.launch { drawerState.close() }
                        vm.refreshSchedules()
                        showSchedulesSheet = true
                    },
                    onOpenPrefs = {
                        scope.launch { drawerState.close() }
                        showSessionAudioSheet = true
                    },
                    onScanQr = {
                        scope.launch { drawerState.close() }
                        onScanQr()
                    },
                    onOpenConnectionSettings = {
                        scope.launch { drawerState.close() }
                        if (state.savedHosts.isNotEmpty()) vm.openHostManager() else vm.toggleConnectionEditor()
                    },
                )
            }
        },
    ) {
        if (!state.isDrivingMode) {
            RedstartAlertDialogs(
                state = state,
                vm = vm,
                pendingChatDownloadPath = pendingChatDownloadPath,
                onDismissChatDownload = { pendingChatDownloadPath = null },
                onConfirmChatDownload = triggerHostFileDownload,
            )
        }

        Scaffold(
            topBar = {
                TopAppBar(
                    navigationIcon = {
                        IconButton(
                            onClick = {
                                vm.refreshSessions()
                                vm.syncActiveTurns()
                                scope.launch { drawerState.open() }
                            },
                            modifier = Modifier
                                .padding(start = 6.dp)
                                .size(52.dp)
                                .nudgeAnchor(NudgeId.HOST_SWITCHER),
                        ) {
                            Box(contentAlignment = Alignment.Center) {
                                Image(
                                    painter = painterResource(birdRes),
                                    contentDescription = "Open Redstart menu",
                                    modifier = Modifier
                                        .size(48.dp)
                                        .clip(CircleShape),
                                )
                                if (state.sessionsAwaitingAttention.isNotEmpty()) {
                                    Surface(
                                        shape = CircleShape,
                                        color = MaterialTheme.colorScheme.primary,
                                        border = BorderStroke(2.dp, MaterialTheme.colorScheme.surface),
                                        modifier = Modifier
                                            .align(Alignment.TopEnd)
                                            .size(12.dp),
                                    ) {}
                                }
                            }
                        }
                    },
                    title = {
                        val activeSessionTitle = state.sessions
                            .firstOrNull { it.id == state.sessionId }
                            ?.title
                            ?.takeIf { it.isNotBlank() }
                        val primaryTitle = when {
                            state.sessionId != null -> activeSessionTitle
                                ?: if (state.isLoadingSession || !state.isConnected) "Loading…" else "New session"
                            state.isLoadingSession || (!state.isConnected && state.url.isNotBlank()) -> "Loading…"
                            else -> state.hostName
                        }
                        val displayCwd = state.cwd
                            .trim()
                            .replace(Regex("^/(?:var/)?home/[^/]+(?=/|$)"), "~")
                            .replace(Regex("^/Users/[^/]+(?=/|$)"), "~")
                        val subtitle = if (state.isConnected) {
                            listOfNotNull(
                                displayCwd.takeIf { it.isNotBlank() },
                                state.hostName.takeIf { it.isNotBlank() },
                            ).joinToString(" · ").ifBlank { state.connectionState }
                        } else {
                            state.connectionState
                        }
                        Column(
                            modifier = if (state.isConnected) {
                                Modifier.nudgeAnchor(NudgeId.GIT_ACTIONS).clickable {
                                    workspaceInitialTab = 0
                                    vm.refreshWorkspace()
                                    nudgeController.markUsed(NudgeId.GIT_ACTIONS)
                                    showWorkspaceSheet = true
                                }
                            } else {
                                Modifier
                            },
                        ) {
                            Text(
                                text = primaryTitle,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                text = subtitle,
                                style = MaterialTheme.typography.labelSmall.copy(
                                    fontFamily = if (state.isConnected && displayCwd.isNotBlank()) {
                                        FontFamily.Monospace
                                    } else {
                                        FontFamily.Default
                                    },
                                ),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    },
                    actions = {
                        if (state.isConnected || state.attentionInbox.counts.total > 0 || state.fleet.inboxTotalCount > 0) {
                            TopBarAttentionButton(
                                counts = state.attentionInbox.counts,
                                onClick = { vm.refreshAttentionInbox(); showAttentionSheet = true },
                            )
                        }
                        if (state.isConnected || state.usedTokens != null || state.sessionUsage != null) {
                            TopBarContextRingButton(
                                usedTokens = state.usedTokens,
                                maxTokens = state.maxTokens,
                                rateLimitUtilization = state.sessionUsage?.rateLimitUtilization,
                                isActive = showUsageSheet,
                                onClick = { showUsageSheet = !showUsageSheet },
                            )
                        }
                        IconButton(onClick = vm::toggleVoiceReplies) {
                            Icon(
                                imageVector = if (state.voiceRepliesEnabled) {
                                    Icons.AutoMirrored.Filled.VolumeUp
                                } else {
                                    Icons.AutoMirrored.Filled.VolumeOff
                                },
                                contentDescription = if (state.voiceRepliesEnabled) {
                                    "Mute spoken replies"
                                } else {
                                    "Enable spoken replies"
                                },
                                tint = if (state.voiceRepliesEnabled) {
                                    MaterialTheme.colorScheme.primary
                                } else {
                                    MaterialTheme.colorScheme.onSurfaceVariant
                                },
                            )
                        }
                        if (state.isConnected) {
                            IconButton(
                                onClick = {
                                    if (showWorkspaceSheet) {
                                        showWorkspaceSheet = false
                                    } else {
                                        workspaceInitialTab = 0
                                        vm.refreshWorkspace()
                                        showWorkspaceSheet = true
                                    }
                                },
                            ) {
                                Icon(
                                    imageVector = if (showWorkspaceSheet) PanelRightCloseIcon else PanelRightOpenIcon,
                                    contentDescription = if (showWorkspaceSheet) "Hide workspace panel" else "Show workspace panel",
                                    tint = if (showWorkspaceSheet) {
                                        MaterialTheme.colorScheme.primary
                                    } else {
                                        MaterialTheme.colorScheme.onSurfaceVariant
                                    },
                                )
                            }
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
                if (showTailscaleCard) {
                    Surface(
                        color = MaterialTheme.colorScheme.secondaryContainer,
                        shape = MaterialTheme.shapes.medium,
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.45f)),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(
                            modifier = Modifier.padding(12.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Text(
                                text = "Connect to Tailscale first",
                                style = MaterialTheme.typography.titleSmall,
                                color = MaterialTheme.colorScheme.onSecondaryContainer,
                            )
                            Text(
                                text = "Tailscale VPN doesn't appear connected on this device. Turn on Tailscale to reach ${state.hostName} — Redstart will reconnect automatically.",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSecondaryContainer.copy(alpha = 0.9f),
                            )
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Button(
                                    onClick = { TailscaleVpnMonitor.openTailscaleOrVpnSettings(context) },
                                ) {
                                    Text("Open Tailscale")
                                }
                                OutlinedButton(
                                    onClick = {
                                        vm.connect(
                                            url = state.url,
                                            cwd = state.cwd,
                                            token = state.token,
                                            hostName = state.hostName,
                                            preferredSessionId = state.sessionId,
                                        )
                                    },
                                ) {
                                    Text("Retry")
                                }
                            }
                        }
                    }
                }

                if (!state.isDrivingMode) {
                    ServerCompatibilityNotice(
                        handshake = state.serverHandshake,
                        dismissedKey = state.dismissedCompatibilityKey,
                        onDismissSoftBanner = vm::dismissCompatibilityBanner,
                        onRetryConnect = {
                            vm.connect(
                                url = state.url,
                                cwd = state.cwd,
                                token = state.token,
                                hostName = state.hostName,
                                preferredSessionId = state.sessionId,
                            )
                        },
                        onOpenHostSettings = { vm.openHostManager() },
                        suppressDialogs = state.isDrivingMode,
                        isUpdatingServer = state.isUpdatingServer,
                        serverUpdateNotice = state.serverUpdateNotice,
                        onTriggerSelfUpdate = vm.serverSelfUpdate::triggerUpdate,
                    )
                }

                if (!state.isConnected && state.url.isNotBlank() && !state.showConnectionEditor && !showTailscaleCard && state.serverHandshake?.isHardIncompatible() != true) {
                    Surface(
                        color = MaterialTheme.colorScheme.surfaceVariant,
                        shape = MaterialTheme.shapes.small,
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 12.dp, vertical = 4.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                text = state.connectionState,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.weight(1f),
                            )
                            TextButton(onClick = vm::reconnectNow) {
                                Text("Continue here")
                            }
                        }
                    }
                }

                if (!state.isDrivingMode && state.attentionInbox.items.isNotEmpty()) {
                    AttentionStripBanner(
                        inbox = state.attentionInbox, activeSessionId = state.sessionId, busyIds = state.attentionBusyIds,
                        onJump = vm::jumpToAttentionItem, onRespondPermission = vm::respondAttentionPermission,
                        onRespondElicitation = vm::respondAttentionElicitation, onDismissUnread = vm::markAttentionSessionRead, onResolveInterruptedRun = vm.attentionCoordinator::resolveInterruptedRun, onResolveParkedWait = vm.attentionCoordinator::resolveParkedWait,
                        onOpenInbox = { vm.refreshAttentionInbox(); showAttentionSheet = true },
                    )
                }

                state.bannerMessage?.let { msg ->
                    val targetSid = state.bannerSessionId?.takeIf { it.isNotBlank() && (it != state.sessionId || (!state.bannerAgentId.isNullOrBlank() && !state.bannerAgentId.equals(state.activeAgentId, ignoreCase = true))) }
                    ErrorBannerCard(msg, targetSid, { sid -> vm.selectAgentAndSession(state.bannerAgentId, sid) }, vm::dismissBanner)
                }

                HostAndFleetSheets(state = state, vm = vm, onScanQr = onScanQr)

                if (!state.isDrivingMode && state.showConnectionEditor) {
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

                val listState = rememberLazyListState()
                var isPinnedToBottom by remember(state.sessionId, state.sessionRenderRevision) {
                    mutableStateOf(true)
                }
                val isAtBottom by remember {
                    derivedStateOf {
                        val info = listState.layoutInfo
                        val total = info.totalItemsCount
                        if (total <= 0 || !listState.canScrollForward) {
                            true
                        } else {
                            val lastVisible = info.visibleItemsInfo.lastOrNull()
                            if (lastVisible == null) {
                                true
                            } else if (lastVisible.index < total - 1) {
                                false
                            } else {
                                (lastVisible.offset + lastVisible.size) <= info.viewportEndOffset + 96
                            }
                        }
                    }
                }
                val currentIsGenerating = rememberUpdatedState(state.isGenerating)
                val currentIsAtBottom = rememberUpdatedState(isAtBottom)
                val expansionState = remember(state.sessionId) {
                    TimelineExpansionState(
                        onUserExpand = {
                            if (currentIsGenerating.value || !currentIsAtBottom.value) {
                                isPinnedToBottom = false
                            }
                        },
                    )
                }
                // Anchor the visible slice by start index so appending new streaming items never drops
                // items from the top of the list and jerks the user's scroll position.
                var windowStartIndex by remember(state.sessionId, state.sessionRenderRevision) {
                    mutableIntStateOf((state.items.size - 40).coerceAtLeast(0))
                }
                val clampedStart = windowStartIndex.coerceIn(0, state.items.size)
                val hiddenCount = clampedStart
                val visibleItems = remember(state.items, clampedStart) {
                    if (clampedStart > 0) state.items.subList(clampedStart, state.items.size) else state.items
                }
                val lastUserIdx = remember(visibleItems) {
                    visibleItems.indexOfLast { it is TimelineItem.Chat && it.sender == "You" }
                }
                val displayEntries = remember(visibleItems, state.isGenerating, lastUserIdx) {
                    groupTimelineItems(visibleItems, state.isGenerating, lastUserIdx)
                }
                val totalRowCount = displayEntries.size + (if (hiddenCount > 0) 1 else 0)

                var unseenUpdates by remember(state.sessionRenderRevision) { mutableIntStateOf(0) }
                var prevItemCount by remember(state.sessionRenderRevision) { mutableIntStateOf(state.items.size) }
                var prevLastUserId by remember(state.sessionRenderRevision) {
                    mutableStateOf(visibleItems.getOrNull(lastUserIdx)?.id)
                }
                var wasUserScrolling by remember(state.sessionId) { mutableStateOf(false) }

                LaunchedEffect(listState.isScrollInProgress, isAtBottom) {
                    if (listState.isScrollInProgress) {
                        wasUserScrolling = true
                        isPinnedToBottom = isAtBottom
                        if (isAtBottom) unseenUpdates = 0
                    } else if (wasUserScrolling) {
                        wasUserScrolling = false
                        isPinnedToBottom = isAtBottom
                        if (isAtBottom) unseenUpdates = 0
                    }
                }

                // Instant jump to bottom whenever a session finishes loading/restoring (no fast-scroll blur).
                LaunchedEffect(state.sessionRenderRevision) {
                    isPinnedToBottom = true
                    unseenUpdates = 0
                    prevItemCount = state.items.size
                    prevLastUserId = visibleItems.getOrNull(lastUserIdx)?.id
                    if (totalRowCount > 0) {
                        listState.scrollToItem(totalRowCount - 1, Int.MAX_VALUE)
                    }
                }

                // During live streaming, follow the bottom ONLY when pinned and not actively scrolled/paused;
                // when reading scrolled up or inside an expanded card, keep viewport calm and count updates.
                val lastItemTail = when (val last = visibleItems.lastOrNull()) {
                    is TimelineItem.Chat -> last.body.length + last.thought.length
                    is TimelineItem.Tool -> (last.detail?.length ?: 0) + last.status.length
                    is TimelineItem.Subagent -> (last.summary?.length ?: 0) + last.toolCount * 31 + last.status.hashCode()
                    is TimelineItem.Elicitation -> (last.resolvedLabel?.length ?: 0) + last.fields.size
                    is TimelineItem.Permission -> last.resolvedLabel?.length ?: 0
                    is TimelineItem.SystemDivider -> last.label.length
                    null -> 0
                }
                val currentLastUserId = visibleItems.getOrNull(lastUserIdx)?.id
                LaunchedEffect(displayEntries.size, state.items.size, lastItemTail, state.isGenerating, currentLastUserId) {
                    if (currentLastUserId != null && currentLastUserId != prevLastUserId) {
                        prevLastUserId = currentLastUserId
                        isPinnedToBottom = true
                        unseenUpdates = 0
                    }
                    if (state.items.size > prevItemCount && (!isPinnedToBottom || !isAtBottom)) {
                        unseenUpdates += (state.items.size - prevItemCount)
                    }
                    prevItemCount = state.items.size
                    if (totalRowCount > 0 && isPinnedToBottom && !listState.isScrollInProgress) {
                        listState.scrollToItem(totalRowCount - 1, Int.MAX_VALUE)
                    }
                }

                val hardIncompatible = state.serverHandshake?.isHardIncompatible() == true
                val canSend = !hardIncompatible && ((state.sessionId != null && state.isConnected) || state.url.isNotBlank())
                val pttScale by animateFloatAsState(
                    targetValue = if (state.isListening) 1.14f else 1f,
                    label = "pttScale",
                )

                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth(),
                ) {
                    if (state.items.isEmpty() && state.isLoadingSession) {
                        ConversationLoadingShimmer()
                    } else if (state.items.isEmpty() && state.isConnected) {
                        Column(
                            modifier = Modifier
                                .fillMaxSize()
                                .padding(24.dp),
                            verticalArrangement = Arrangement.Center,
                            horizontalAlignment = Alignment.CenterHorizontally,
                        ) {
                            Text(
                                text = "Connected to ${state.hostName}",
                                style = MaterialTheme.typography.titleMedium,
                            )
                            Text(
                                text = state.cwd,
                                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(top = 4.dp),
                            )
                            Text(
                                text = "Hold the mic button to talk, or type below.",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(top = 12.dp),
                            )
                        }
                    } else {
                        val seenEntryKeys = remember(state.sessionRenderRevision) {
                            displayEntries.map { it.stableKey }.toMutableSet()
                        }
                        CompositionLocalProvider(LocalTimelineExpansionState provides expansionState) {
                            LazyColumn(
                                state = listState,
                                modifier = Modifier.fillMaxSize(),
                                contentPadding = PaddingValues(top = 6.dp, bottom = 12.dp),
                                verticalArrangement = Arrangement.spacedBy(10.dp, Alignment.Bottom),
                            ) {
                                if (hiddenCount > 0) {
                                    item(key = "load_earlier") {
                                        Box(
                                            modifier = Modifier.fillMaxWidth(),
                                            contentAlignment = Alignment.Center,
                                        ) {
                                            TextButton(onClick = { windowStartIndex = (clampedStart - 40).coerceAtLeast(0) }) {
                                                Text("Load earlier ($hiddenCount hidden)")
                                            }
                                        }
                                    }
                                }
                                val lastVisibleId = visibleItems.lastOrNull()?.id
                                val loadMedia: suspend (String, String) -> ByteArray? = { mediaCwd, mediaPath ->
                                    WorkspaceClient.fetchRawMedia(state.url, state.token?.ifBlank { null }, mediaCwd, mediaPath)
                                }
                                items(displayEntries.size, key = { idx -> displayEntries[idx].stableKey }) { dIdx ->
                                    val entry = displayEntries[dIdx]
                                    val isFreshLiveEntry = remember(entry.stableKey, state.sessionRenderRevision) {
                                        val fresh = !state.isLoadingSession && seenEntryKeys.add(entry.stableKey)
                                        fresh
                                    }
                                    Box(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .animateItem(
                                                fadeInSpec = if (state.isLoadingSession) null else RedstartMotion.itemFadeInSpec(),
                                                placementSpec = RedstartMotion.itemPlacementSpec(),
                                                fadeOutSpec = RedstartMotion.itemFadeOutSpec(),
                                            ),
                                    ) {
                                        TimelineItemReveal(animateEntrance = isFreshLiveEntry) {
                                            when (entry) {
                                                is TimelineDisplayEntry.ActivityGroup -> ToolGroupCard(
                                                    group = entry,
                                                    sessionCwd = state.cwd,
                                                    lastUserIdx = lastUserIdx,
                                                    isAgentGenerating = state.isGenerating,
                                                    onAnswerQuestion = { answer -> vm.sendPrompt(answer) },
                                                    loadMediaBytes = loadMedia,
                                                )
                                                is TimelineDisplayEntry.Single -> {
                                                    val idx = entry.entry.index
                                                    when (val item = entry.entry.item) {
                                                        is TimelineItem.Chat -> ChatMessageCard(
                                                            item = item,
                                                            isLive = state.isGenerating && item.id == lastVisibleId,
                                                            isSpeakingThis = state.isSpeaking && state.speakingItemId == item.id,
                                                            onToggleSpeak = if (item.sender == "Agent" && item.body.isNotBlank()) {
                                                                { vm.toggleSpeakTurn(item.id, item.body) }
                                                            } else null,
                                                        )
                                                        is TimelineItem.Tool -> ToolCallCard(
                                                            item = item,
                                                            sessionCwd = state.cwd,
                                                            hasSubsequentUserMessage = idx < lastUserIdx || ElicitationReplyHelper.hasPendingElicitation(state.items),
                                                            isAgentGenerating = state.isGenerating,
                                                            onAnswerQuestion = { answer -> vm.sendPrompt(answer) },
                                                            loadMediaBytes = loadMedia,
                                                        )
                                                        is TimelineItem.Permission -> PermissionRequestCard(
                                                            item = item,
                                                            onRespond = { reqId, opt, answers -> vm.respondToPermission(reqId, opt, answers) },
                                                        )
                                                        is TimelineItem.Elicitation -> ElicitationRequestCard(
                                                            item = item,
                                                            onRespond = { reqIdJson, action, contentJson ->
                                                                vm.respondToElicitation(reqIdJson, action, contentJson)
                                                            },
                                                        )
                                                        is TimelineItem.SystemDivider -> SystemDividerRow(label = item.label)
                                                        is TimelineItem.Subagent -> SubagentActivityCard(item = item)
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    androidx.compose.animation.AnimatedVisibility(
                        visible = (!isPinnedToBottom || !isAtBottom) && totalRowCount > 0,
                        enter = RedstartMotion.pillEnter(),
                        exit = RedstartMotion.pillExit(),
                        modifier = Modifier
                            .align(Alignment.BottomCenter)
                            .padding(bottom = 10.dp),
                    ) {
                        Surface(
                            shape = RoundedCornerShape(999.dp),
                            color = MaterialTheme.colorScheme.surface,
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.6f)),
                            shadowElevation = 6.dp,
                            modifier = Modifier
                                .clip(RoundedCornerShape(999.dp))
                                .clickable {
                                    isPinnedToBottom = true
                                    unseenUpdates = 0
                                    scope.launch {
                                        if (totalRowCount > 0) {
                                            listState.animateScrollToItem(totalRowCount - 1, Int.MAX_VALUE)
                                        }
                                    }
                                },
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 14.dp, vertical = 7.dp),
                                horizontalArrangement = Arrangement.spacedBy(5.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Icon(
                                    imageVector = Icons.Default.ArrowDownward,
                                    contentDescription = null,
                                    tint = MaterialTheme.colorScheme.primary,
                                    modifier = Modifier.size(14.dp),
                                )
                                Text(
                                    text = if (unseenUpdates > 0) {
                                        "View latest ${if (unseenUpdates == 1) "update" else "$unseenUpdates updates"}"
                                    } else {
                                        "Jump to latest"
                                    },
                                    style = MaterialTheme.typography.labelMedium,
                                    color = MaterialTheme.colorScheme.primary,
                                )
                            }
                        }
                    }
                }

                if (!state.isDrivingMode) {
                activeConfigSheet?.let { opt ->
                    ConfigOptionBottomSheet(
                        option = opt,
                        onDismiss = { activeConfigSheet = null },
                        onChoose = { value -> vm.setConfigOption(opt.id, value) },
                    )
                }

                if (showAttentionSheet) {
                    RedstartAttentionSheetHost(state = state, vm = vm, onDismiss = { showAttentionSheet = false })
                }

                if (showUsageSheet) {
                    val usageSnapshot = state.sessionUsage ?: SessionUsageUi(
                        usedTokens = state.usedTokens,
                        maxTokens = state.maxTokens,
                        costAmount = state.sessionCostAmount,
                        costCurrency = state.sessionCostCurrency,
                    )
                    val quotaUrl = state.url.trim()
                    val quotaToken = state.token
                    val onFetchQuota: (suspend (String?, Boolean) -> AgentQuotaSnapshotUi?)? =
                        remember(quotaUrl, quotaToken) {
                            if (quotaUrl.isNotBlank()) {
                                { agentId, forceRefresh ->
                                    AgentQuotaClient.fetch(
                                        wsUrl = quotaUrl,
                                        token = quotaToken,
                                        agentId = agentId,
                                        forceRefresh = forceRefresh,
                                    )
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
                        onExportTranscript = if (state.items.isNotEmpty()) {
                            { shareSessionTranscript(context, state) }
                        } else {
                            null
                        },
                        onCompactContext = if (state.sessionId != null && state.isConnected && !state.isGenerating) vm::compactCurrentSession else null,
                        onDismiss = { showUsageSheet = false },
                    )
                }

                if (showWorkspaceSheet) {
                    WorkspaceInspectorBottomSheet(
                        cwd = state.cwd,
                        gitStatus = state.gitStatus,
                        gitHistory = state.gitHistory,
                        gitHistoryPath = state.gitHistoryPath,
                        files = state.workspaceFiles,
                        fileQuery = state.workspaceFileQuery,
                        hostStats = state.hostStats,
                        activePreview = state.activeFilePreview, loadingPreviewTitle = state.loadingFilePreviewTitle, previewError = state.filePreviewError,
                        isLoading = state.workspaceLoading,
                        initialTab = workspaceInitialTab,
                        onRefresh = vm::refreshWorkspace,
                        onSearchFiles = vm::searchWorkspaceFiles,
                        onOpenDiff = vm::openGitDiff,
                        onOpenAllChanges = vm::openAllChangesDiff,
                        onLoadDiffContext = vm::loadDiffContext,
                        onOpenFile = vm::openWorkspaceFile,
                        onOpenHistory = vm::openGitHistory,
                        onOpenCommit = vm::openCommitDiff,
                        onClosePreview = vm::closeFilePreview,
                        onAttachFile = vm::attachWorkspaceFileToPrompt,
                        onDownloadFile = triggerHostFileDownload,
                        onPollHostStats = { isDark, window -> WorkspaceClient.fetchHostStats(state.url.trim(), state.token, state.cwd, isDark, window) },
                        reviewActions = vm.inlineReview.toActions(state) { vm.closeFilePreview(); showWorkspaceSheet = false },
                        gitActionsHost = if (state.url.isNotBlank() && state.cwd.isNotBlank()) GitActionsHost(state.url.trim(), state.token, state.cwd, vm::refreshWorkspace, coordinator = vm.gitActions) else null,
                        onDismiss = { showWorkspaceSheet = false },
                    )
                }

                if (showSessionAudioSheet) {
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
                        themePreference = state.themePreference,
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
                        onThemePreferenceChange = vm::setThemePreference,
                        onOpenAbout = { showAboutSheet = true },
                        onOpenAuth = { showAuthSheet = true },
                        onStopSpeaking = vm::stopSpeaking,
                        onOpenVoiceSettings = { showVoiceSettingsSheet = true },
                        onEnterDrivingMode = requestEnterDrivingMode,
                        featureTipsEnabled = nudgePrefs.enabled,
                        onFeatureTipsEnabledChange = nudgeController::setTipsEnabled,
                        onResetFeatureTips = { nudgeController.resetAll(); vm.showTransientBanner("Feature tips reset") }, pushHost = PushHostContext(state.activeHostId, state.hostName, state.url, state.token),
                        onDismiss = { showSessionAudioSheet = false },
                    )
                }

                if (showAttachSheet) {
                    AttachActionBottomSheet(
                        canAttachImages = state.agentCapabilities?.imagePrompt != false,
                        onTakePhoto = { launchCameraCapture(forOcr = false) },
                        onScanDocument = { launchDocumentScanner() },
                        onScanTextOcr = { launchCameraCapture(forOcr = true) },
                        onPickPhoto = {
                            photoPickerLauncher.launch(
                                PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly),
                            )
                        },
                        onAttachLocation = { launchLocationContext() },
                        onDismiss = { showAttachSheet = false },
                    )
                }

                if (showVoiceSettingsSheet) {
                    VoiceSettingsBottomSheet(
                        voices = state.availableVoices,
                        selectedVoiceName = state.selectedVoiceName,
                        speechRate = state.speechRate,
                        speechPitch = state.speechPitch,
                        onSelectVoice = vm::selectVoice,
                        onSpeechRateChange = vm::setSpeechRate,
                        onSpeechPitchChange = vm::setSpeechPitch,
                        onPreview = vm::previewVoice,
                        onDismiss = { showVoiceSettingsSheet = false },
                    )
                }

                if (showSchedulesSheet) {
                    RedstartSchedulesSheetHost(
                        state = state,
                        vm = vm,
                        knownCwds = knownCwds,
                        onDismiss = { showSchedulesSheet = false },
                    )
                }

                if (showAboutSheet) {
                    AboutBottomSheet(
                        versionName = appVersion,
                        birdDrawableRes = birdRes,
                        onDismiss = { showAboutSheet = false },
                        serverSection = {
                            ServerSelfUpdateCard(
                                handshake = state.serverHandshake,
                                isUpdatingServer = state.isUpdatingServer,
                                serverUpdateAvailable = state.serverUpdateAvailable,
                                serverUpdateNotice = state.serverUpdateNotice,
                                onCheckForUpdate = vm.serverSelfUpdate::checkForUpdate,
                                onTriggerSelfUpdate = vm.serverSelfUpdate::triggerUpdate,
                            )
                        },
                    )
                }

                val activeAuthPrompt = state.pendingAuthPrompt
                if (activeAuthPrompt != null || showAuthSheet) {
                    AuthLifecycleDialog(
                        title = if (activeAuthPrompt != null) "Authentication Required" else "Agent Authentication",
                        message = activeAuthPrompt?.message ?: "Choose an authentication method or sign out of the current agent.",
                        supportsLogout = state.authSupportsLogout,
                        methods = activeAuthPrompt?.methods?.ifEmpty { state.authMethods } ?: state.authMethods,
                        onAuthenticate = vm::authenticateAgent,
                        onLogout = vm::logoutAgent,
                        onDismiss = {
                            showAuthSheet = false
                            vm.dismissAuthPrompt()
                        },
                    )
                }

                SessionDrawerSheetsHost(
                    state = state,
                    vm = vm,
                    knownCwds = knownCwds,
                    sessionActionsTarget = sessionActionsTarget,
                    showNewSessionSheet = showNewSessionRepoSheet,
                    startInWorktreeMode = newSessionWorktreeMode,
                    cleanupTarget = worktreeCleanupTarget,
                    onDismissSessionActions = { sessionActionsTarget = null },
                    onDismissNewSession = { showNewSessionRepoSheet = false },
                    onDismissCleanup = { worktreeCleanupTarget = null },
                    onCloseDrawer = { scope.launch { drawerState.close() } },
                )
                }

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

                AnimatedVisibility(
                    visible = state.isListening || state.isRecordingAudioClip,
                    enter = RedstartMotion.panelEnter(),
                    exit = RedstartMotion.panelExit(),
                ) {
                    Surface(
                        color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.7f),
                        shape = MaterialTheme.shapes.medium,
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Icon(
                                    imageVector = Icons.Default.Mic,
                                    contentDescription = null,
                                    tint = MaterialTheme.colorScheme.primary,
                                    modifier = Modifier.size(16.dp),
                                )
                                Text(
                                    text = voiceBannerLabel(state.isRecordingAudioClip, state.isPttLatched),
                                    style = MaterialTheme.typography.labelMedium.copy(
                                        fontFamily = FontFamily.Monospace,
                                    ),
                                    color = MaterialTheme.colorScheme.onPrimaryContainer,
                                    modifier = Modifier.weight(1f),
                                )
                                LinearProgressIndicator(
                                    progress = { (state.voiceRmsDb / 10f).coerceIn(0.08f, 1f) },
                                    color = MaterialTheme.colorScheme.primary,
                                    modifier = Modifier.size(width = 48.dp, height = 4.dp),
                                )
                                if (state.isPttLatched) {
                                    IconButton(onClick = vm::cancelPushToTalk, modifier = Modifier.size(28.dp)) {
                                        Icon(Icons.Default.Close, contentDescription = "Cancel recording", tint = MaterialTheme.colorScheme.onPrimaryContainer, modifier = Modifier.size(16.dp))
                                    }
                                }
                            }
                            if (state.partialTranscript.isNotBlank()) {
                                Text(
                                    text = state.partialTranscript,
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = MaterialTheme.colorScheme.onPrimaryContainer,
                                )
                            }
                        }
                    }
                }

                val statusActivity = state.activityLabel ?: if (state.isSpeaking) "Speaking…" else null
                val gitBranchChip = state.gitStatus?.takeIf { it.isRepo && !it.branch.isNullOrBlank() }?.let { g ->
                    if (g.files.isNotEmpty()) "${g.branch}* ${g.files.size}" else g.branch
                }
                val planSteps = state.planSteps
                val planDoneCount = remember(planSteps) {
                    planSteps.count { it.status == "completed" || it.status == "done" }
                }
                val planAllDone = planSteps.isNotEmpty() && planDoneCount == planSteps.size
                val planAllResolved = remember(planSteps) {
                    planSteps.isNotEmpty() && planSteps.all { SessionHistoryReconciler.isTerminalPlanStatus(it.status) }
                }
                var planVisibleOverride by remember(state.sessionId, planAllResolved, state.isGenerating) {
                    mutableStateOf<Boolean?>(null)
                }
                val showPlanCard = planSteps.isNotEmpty() &&
                    (planVisibleOverride ?: (state.isGenerating && !planAllResolved))
                val planBadgeLabel = if (planSteps.isNotEmpty()) {
                    "Plan $planDoneCount/${planSteps.size}"
                } else {
                    null
                }
                val activeDownloads by ActiveDownloadTracker.downloads.collectAsState()
                val changesPill = rememberMainChangesPillUi(state, vm) { workspaceInitialTab = 0; vm.refreshWorkspace(); nudgeController.markUsed(NudgeId.GIT_ACTIONS); showWorkspaceSheet = true }
                val hasStatusStrip = statusActivity != null ||
                    activeDownloads.isNotEmpty() ||
                    changesPill != null ||
                    planBadgeLabel != null ||
                    state.configOptions.isNotEmpty() ||
                    gitBranchChip != null
                val hasAttachments = state.pendingImages.isNotEmpty() || state.pendingResources.isNotEmpty()

                AnimatedVisibility(
                    visible = showPlanCard,
                    enter = RedstartMotion.panelEnter(),
                    exit = RedstartMotion.panelExit(),
                ) {
                    PlanTrackerBanner(planSteps)
                }

                PromptQueueBar(
                    queued = state.queuedPrompts,
                    onSendNow = { id -> if (!hardIncompatible) vm.sendQueuedPromptNow(id) },
                    onEdit = vm::editQueuedPrompt,
                    onRemove = vm::removeQueuedPrompt,
                )

                Surface(
                    shape = RoundedCornerShape(22.dp),
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.36f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.65f)),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Box(modifier = Modifier.fillMaxWidth()) {
                        androidx.compose.animation.AnimatedVisibility(
                            visible = state.isGenerating,
                            enter = RedstartMotion.fadeEnter(),
                            exit = RedstartMotion.fadeExit(),
                            modifier = Modifier
                                .fillMaxWidth()
                                .align(Alignment.TopCenter),
                        ) {
                            LinearProgressIndicator(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .height(2.5.dp),
                                color = MaterialTheme.colorScheme.primary,
                                trackColor = MaterialTheme.colorScheme.primary.copy(alpha = 0.14f),
                            )
                        }
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(8.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                        if (state.pendingImages.isNotEmpty()) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .horizontalScroll(rememberScrollState()),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                state.pendingImages.forEach { img ->
                                    val bmp = remember(img.id) {
                                        BitmapFactory.decodeByteArray(img.previewBytes, 0, img.previewBytes.size)
                                    }
                                    Box(modifier = Modifier.size(62.dp)) {
                                        if (bmp != null) {
                                            Image(
                                                bitmap = bmp.asImageBitmap(),
                                                contentDescription = img.label,
                                                contentScale = ContentScale.Crop,
                                                modifier = Modifier
                                                    .fillMaxSize()
                                                    .clip(MaterialTheme.shapes.small),
                                            )
                                        }
                                        Surface(
                                            shape = CircleShape,
                                            color = MaterialTheme.colorScheme.surface.copy(alpha = 0.85f),
                                            modifier = Modifier
                                                .align(Alignment.TopEnd)
                                                .padding(2.dp)
                                                .size(20.dp)
                                                .clickable { vm.removePendingImage(img.id) },
                                        ) {
                                            Box(contentAlignment = Alignment.Center) {
                                                Icon(
                                                    imageVector = Icons.Default.Close,
                                                    contentDescription = "Remove image",
                                                    modifier = Modifier.size(13.dp),
                                                )
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        if (state.pendingResources.isNotEmpty()) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .horizontalScroll(rememberScrollState()),
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                state.pendingResources.forEach { res ->
                                    Surface(
                                        color = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.7f),
                                        shape = MaterialTheme.shapes.small,
                                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                                    ) {
                                        Row(
                                            modifier = Modifier.padding(start = 8.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                                            horizontalArrangement = Arrangement.spacedBy(5.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                        ) {
                                            Icon(
                                                imageVector = Icons.Default.Link,
                                                contentDescription = null,
                                                tint = MaterialTheme.colorScheme.onSecondaryContainer,
                                                modifier = Modifier.size(13.dp),
                                            )
                                            Text(
                                                text = res.name ?: res.uri,
                                                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                            Icon(
                                                imageVector = Icons.Default.Close,
                                                contentDescription = "Remove link",
                                                modifier = Modifier
                                                    .size(14.dp)
                                                    .clickable { vm.removePendingResource(res.uri) },
                                            )
                                        }
                                    }
                                }
                            }
                        }

                        val focusManager = LocalFocusManager.current
                        val keyboardController = LocalSoftwareKeyboardController.current
                        val sendCurrentDraft = {
                            if (!hardIncompatible) {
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
                                            onOpenUsage = { showUsageSheet = true },
                                            onOpenWorkspaceTab = { tab ->
                                                workspaceInitialTab = tab
                                                vm.refreshWorkspace()
                                                showWorkspaceSheet = true
                                            },
                                            onOpenConfigOption = { opt -> activeConfigSheet = opt },
                                            onOpenSchedules = {
                                                vm.refreshSchedules()
                                                showSchedulesSheet = true
                                            },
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
                                        onSelectConfig = { activeConfigSheet = it },
                                        gitBranchLabel = gitBranchChip,
                                        onOpenWorkspace = {
                                            workspaceInitialTab = 0
                                            vm.refreshWorkspace()
                                            showWorkspaceSheet = true
                                        },
                                        planBadgeLabel = planBadgeLabel,
                                        planVisible = showPlanCard,
                                        planAllDone = planAllDone,
                                        onTogglePlan = { planVisibleOverride = !showPlanCard },
                                        activeDownloads = activeDownloads,
                                        onCancelDownload = { dlId -> WorkspaceDownloadCoordinator.cancelDownload(context, dlId) },
                                        changesPill = changesPill,
                                    )
                                    HorizontalDivider(
                                        color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.45f),
                                    )
                                }

                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.spacedBy(2.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    IconButton(
                                        onClick = { showAttachSheet = true },
                                        modifier = Modifier.size(38.dp),
                                    ) {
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
                                            vm.updateComposerDraft(next)
                                        },
                                        maxLines = 4,
                                        keyboardOptions = KeyboardOptions(
                                            capitalization = KeyboardCapitalization.Sentences,
                                            imeAction = if (state.enterToSendEnabled) ImeAction.Send else ImeAction.Default,
                                        ),
                                        keyboardActions = KeyboardActions(
                                            onSend = { sendCurrentDraft() },
                                        ),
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
                                            .nudgeAnchor(NudgeId.FILE_MENTIONS)
                                            .nudgeAnchor(NudgeId.SLASH_COMMANDS)
                                            .onPreviewKeyEvent { ev ->
                                                handleComposerKeyEvent(
                                                    ev = ev,
                                                    state = state,
                                                    promptInput = promptInput,
                                                    historyNav = historyNav,
                                                    onSend = sendCurrentDraft,
                                                    onEditQueued = vm::editQueuedPrompt,
                                                    onReplaceDraft = vm::updateComposerDraft,
                                                )
                                            },
                                    )
                                }
                            }

                            ComposerActionRail(
                                hasDraftContent = promptInput.isNotBlank() || hasAttachments,
                                isGenerating = state.isGenerating,
                                isListening = state.isListening || state.isRecordingAudioClip,
                                canSend = canSend,
                                busySendMode = state.busySendMode,
                                pttScale = pttScale,
                                sessionKey = state.sessionId,
                                onSend = sendCurrentDraft,
                                onStopTurn = { vm.cancelActiveTurn() },
                                onPttPress = {
                                    val hasMic = ContextCompat.checkSelfPermission(
                                        context,
                                        Manifest.permission.RECORD_AUDIO,
                                    ) == PackageManager.PERMISSION_GRANTED
                                    if (!hasMic) {
                                        micPermissionLauncher.launch(Manifest.permission.RECORD_AUDIO)
                                        false
                                    } else {
                                        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                                        vm.startPushToTalk(
                                            draftPrefix = promptInput,
                                            onSent = { vm.updateComposerDraft("") },
                                        )
                                        true
                                    }
                                },
                                onPttRelease = { completed ->
                                    if (completed) vm.stopPushToTalk() else vm.cancelPushToTalk()
                                },
                                isPttLatched = state.isPttLatched,
                                onPttLatch = vm::latchPushToTalk,
                                onEnterDrivingMode = requestEnterDrivingMode,
                            )
                        }
                    }
                    }
                }
            }
        }
    }
    val hasAnyOverlay = drawerState.isOpen || showAttachSheet || showNewSessionRepoSheet || worktreeCleanupTarget != null || sessionActionsTarget != null || activeConfigSheet != null || showSessionAudioSheet || showWorkspaceSheet || showVoiceSettingsSheet || showSchedulesSheet || showAboutSheet || showAuthSheet || showUsageSheet || showAttentionSheet || pendingChatDownloadPath != null
    RedstartNudgeOverlayHost(state, nudgeController, nudgeAnchors, hasAnyOverlay, { ver -> vm.showTransientBanner("Updating server to v$ver…"); vm.serverSelfUpdate.triggerUpdate() }) { vm.showTransientBanner("Feature tips turned off") }
    DrivingModeHost(
        state = state,
        onCanvasTap = { vm.onDrivingModeTap(allowCancelTurn = false) },
        onPrimaryTap = { vm.onDrivingModeTap(allowCancelTurn = true) },
        onTogglePause = vm::toggleDrivingModePause,
        onExit = vm::exitDrivingMode,
    )
    }
    }
}
