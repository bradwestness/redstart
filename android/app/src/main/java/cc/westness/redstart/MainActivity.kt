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
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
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
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.automirrored.filled.VolumeOff
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.AddCircleOutline
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Link
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Stop
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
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
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.core.content.ContextCompat
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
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
import androidx.compose.runtime.LaunchedEffect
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
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.path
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
import uniffi.redstart_core.SlashCommandInfo

class MainActivity : ComponentActivity() {
    private val vm: RedstartViewModel by viewModels()
    private val notificationPermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { _ -> }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        RedstartNotifications.ensureChannels(this)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            !RedstartNotifications.hasNotificationPermission(this)
        ) {
            notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
        handleIncomingIntent(intent)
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
        TurnActionBridge.isAppInForeground = true
        RedstartNotifications.clearCompletionNotification(this)
    }

    override fun onPause() {
        if (volumeKeyPttActive) {
            volumeKeyPttActive = false
            vm.stopPushToTalk()
        }
        super.onPause()
    }

    override fun onStop() {
        if (volumeKeyPttActive) {
            volumeKeyPttActive = false
            vm.stopPushToTalk()
        }
        TurnActionBridge.isAppInForeground = false
        vm.onAppBackgrounded()
        super.onStop()
    }

    override fun onResume() {
        super.onResume()
        vm.onAppForegrounded()
    }

    private var volumeKeyPttActive = false

    override fun onKeyDown(keyCode: Int, event: KeyEvent?): Boolean {
        val isVolKey = keyCode == KeyEvent.KEYCODE_VOLUME_UP || keyCode == KeyEvent.KEYCODE_VOLUME_DOWN
        if (isVolKey && vm.state.value.volumeKeyPttEnabled) {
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
        handleIncomingIntent(intent)
    }

    private fun handleIncomingIntent(intent: Intent?) {
        if (intent == null) return
        val notifSessionId = intent.getStringExtra(RedstartNotifications.EXTRA_SESSION_ID)
        if (!notifSessionId.isNullOrBlank()) {
            intent.removeExtra(RedstartNotifications.EXTRA_SESSION_ID)
            vm.selectSessionById(notifSessionId)
            return
        }
        val data = intent.dataString
        if (data != null && data.startsWith("redstart://connect")) {
            vm.handleExternalPairingUri(data)
            return
        }
        if (data != null && data.startsWith("redstart://trigger")) {
            vm.handleTriggerUri(data)
            return
        }
        if (intent.action == ACTION_QUICK_VOICE) {
            vm.requestQuickVoice()
            return
        }
        if (intent.action == ACTION_NEW_SESSION) {
            vm.startNewSession()
            return
        }
        if (intent.action == Intent.ACTION_SEND) {
            val type = intent.type.orEmpty()
            if (type.startsWith("image/")) {
                val uri: Uri? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra(Intent.EXTRA_STREAM)
                }
                if (uri != null) {
                    vm.attachImageUri(uri)
                }
            }
            val sharedText = intent.getStringExtra(Intent.EXTRA_TEXT)
            if (!sharedText.isNullOrBlank()) {
                vm.applySharedText(sharedText)
            }
        }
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
    val micPermissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission(),
    ) { granted ->
        if (!granted) {
            vm.dismissBanner()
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
                vm.attachImageUri(uri)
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

    var urlInput by remember(state.url) { mutableStateOf(state.url) }
    var cwdInput by remember(state.cwd) { mutableStateOf(state.cwd) }
    var additionalDirsInput by remember(state.additionalDirs) { mutableStateOf(state.additionalDirs) }
    var mcpServersInput by remember(state.mcpServersRaw) { mutableStateOf(state.mcpServersRaw) }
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
    LaunchedEffect(state.pendingQuickVoice, state.isConnected, state.sessionId) {
        if (state.pendingQuickVoice && state.isConnected && state.sessionId != null) {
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
    var sessionActionsTarget by remember { mutableStateOf<uniffi.redstart_core.SessionInfo?>(null) }
    var activeConfigSheet by remember { mutableStateOf<ConfigOptionInfo?>(null) }
    var showSessionAudioSheet by remember { mutableStateOf(false) }
    var showWorkspaceSheet by remember { mutableStateOf(false) }
    var workspaceInitialTab by remember { mutableStateOf(0) }
    var showVoiceSettingsSheet by remember { mutableStateOf(false) }
    var showSchedulesSheet by remember { mutableStateOf(false) }
    var showAboutSheet by remember { mutableStateOf(false) }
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

    ModalNavigationDrawer(
        drawerState = drawerState,
        drawerContent = {
            ModalDrawerSheet {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 4.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    IconButton(onClick = { scope.launch { drawerState.close() } }) {
                        Icon(Icons.Default.Close, contentDescription = "Close menu")
                    }
                    Text(
                        text = "Sessions",
                        style = MaterialTheme.typography.titleMedium,
                        modifier = Modifier
                            .weight(1f)
                            .padding(start = 8.dp),
                    )
                    IconButton(
                        onClick = {
                            if (knownCwds.size > 1) {
                                showNewSessionRepoSheet = true
                            } else {
                                vm.startNewSession()
                                scope.launch { drawerState.close() }
                            }
                        },
                    ) {
                        Icon(Icons.Default.Add, contentDescription = "New session")
                    }
                }
                HorizontalDivider()
                if (state.savedHosts.size > 1) {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 16.dp, vertical = 8.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = "Workstations",
                            style = MaterialTheme.typography.labelLarge,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            items(state.savedHosts, key = { it.url }) { host ->
                                FilterChip(
                                    selected = host.url.equals(state.url, ignoreCase = true),
                                    onClick = {
                                        if (!host.url.equals(state.url, ignoreCase = true)) {
                                            vm.selectHostProfile(host)
                                        }
                                        scope.launch { drawerState.close() }
                                    },
                                    label = { Text(host.name) },
                                )
                            }
                        }
                    }
                    HorizontalDivider()
                }
                if (state.availableAgents.isNotEmpty()) {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 16.dp, vertical = 8.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = "Agents on ${state.hostName}",
                            style = MaterialTheme.typography.labelLarge,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        LazyRow(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            items(state.availableAgents, key = { it.id }) { agent ->
                                val agentBusy = state.activeTurns.values.any { it.agentId == agent.id }
                                FilterChip(
                                    selected = agent.id == state.activeAgentId,
                                    onClick = {
                                        if (agent.id != state.activeAgentId) {
                                            vm.selectAgent(agent)
                                        }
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
                                    } else {
                                        null
                                    },
                                )
                            }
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
                                onValueChange = vm::updateSessionSearch,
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
                                    onClick = { vm.updateSessionSearch("") },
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

                    if (state.sessionSearchQuery.isBlank() &&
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
                if (visibleSessions.isEmpty()) {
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
                    LazyColumn(modifier = Modifier.weight(1f, fill = false)) {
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
                                shape = RoundedCornerShape(24.dp),
                                color = if (isSelected) {
                                    MaterialTheme.colorScheme.secondaryContainer
                                } else {
                                    Color.Transparent
                                },
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 12.dp, vertical = 2.dp)
                                    .clip(RoundedCornerShape(24.dp))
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
                    }
                }
                HorizontalDivider(modifier = Modifier.padding(vertical = 8.dp))
                val activeScheduleCount = state.schedules.count { it.enabled }
                NavigationDrawerItem(
                    icon = { Icon(Icons.Default.Schedule, contentDescription = null) },
                    label = { Text("Scheduled Tasks") },
                    badge = if (activeScheduleCount > 0) {
                        { Text(activeScheduleCount.toString()) }
                    } else {
                        null
                    },
                    selected = showSchedulesSheet,
                    onClick = {
                        scope.launch { drawerState.close() }
                        vm.refreshSchedules()
                        showSchedulesSheet = true
                    },
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 2.dp),
                )
                NavigationDrawerItem(
                    icon = { Icon(Icons.AutoMirrored.Filled.VolumeUp, contentDescription = null) },
                    label = { Text("Voice & Composer") },
                    selected = showSessionAudioSheet || showVoiceSettingsSheet,
                    onClick = {
                        scope.launch { drawerState.close() }
                        showSessionAudioSheet = true
                    },
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 2.dp),
                )
                NavigationDrawerItem(
                    icon = { Icon(Icons.Default.QrCodeScanner, contentDescription = null) },
                    label = { Text("Scan Pairing QR") },
                    selected = false,
                    onClick = {
                        scope.launch { drawerState.close() }
                        onScanQr()
                    },
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 2.dp),
                )
                NavigationDrawerItem(
                    icon = { Icon(Icons.Default.Settings, contentDescription = null) },
                    label = { Text("Connection Settings") },
                    selected = state.showConnectionEditor,
                    onClick = {
                        scope.launch { drawerState.close() }
                        vm.toggleConnectionEditor()
                    },
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 2.dp),
                )
                NavigationDrawerItem(
                    icon = { Icon(Icons.Default.Info, contentDescription = null) },
                    label = { Text("About Redstart") },
                    selected = showAboutSheet,
                    onClick = {
                        scope.launch { drawerState.close() }
                        showAboutSheet = true
                    },
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 2.dp),
                )
                HorizontalDivider(modifier = Modifier.padding(vertical = 8.dp))
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 16.dp, vertical = 4.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text("Appearance", style = MaterialTheme.typography.titleSmall)
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        ThemePreference.entries.forEach { pref ->
                            FilterChip(
                                selected = state.themePreference == pref,
                                onClick = { vm.setThemePreference(pref) },
                                label = {
                                    Text(pref.name.lowercase().replaceFirstChar { it.uppercase() })
                                },
                            )
                        }
                    }
                }
            }
        },
    ) {
        state.errorDialogMessage?.let { errorText ->
            AlertDialog(
                onDismissRequest = vm::dismissErrorDialog,
                title = { Text("Connection Error") },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        if (!state.isVpnActive &&
                            (TailscaleDetector.isTailscaleUrl(state.url) || TailscaleDetector.isLikelyUnreachableError(errorText))
                        ) {
                            Text(
                                text = "Tailscale VPN appears disconnected. Connect to Tailscale first, then retry.",
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.primary,
                            )
                        }
                        SelectionContainer {
                            Text(errorText, style = MaterialTheme.typography.bodySmall)
                        }
                    }
                },
                confirmButton = {
                    Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        if (!state.isVpnActive) {
                            TextButton(
                                onClick = {
                                    vm.dismissErrorDialog()
                                    TailscaleVpnMonitor.openTailscaleOrVpnSettings(context)
                                },
                            ) {
                                Text("Open Tailscale")
                            }
                        }
                        TextButton(
                            onClick = {
                                vm.dismissErrorDialog()
                                if (state.url.isNotBlank()) {
                                    vm.connect(state.url, state.cwd, preferredSessionId = state.sessionId)
                                }
                            },
                        ) {
                            Text("Retry")
                        }
                    }
                },
                dismissButton = {
                    TextButton(onClick = vm::dismissErrorDialog) {
                        Text("Dismiss")
                    }
                },
            )
        }

        state.pendingPhoneUrl?.let { remoteUrl ->
            AlertDialog(
                onDismissRequest = vm::consumePhoneUrl,
                title = { Text("Open Link from Workstation?") },
                text = {
                    Text(
                        text = remoteUrl,
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    )
                },
                confirmButton = {
                    TextButton(
                        onClick = {
                            vm.consumePhoneUrl()
                            runCatching {
                                context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(remoteUrl)))
                            }
                        },
                    ) {
                        Text("Open")
                    }
                },
                dismissButton = {
                    TextButton(onClick = vm::consumePhoneUrl) {
                        Text("Dismiss")
                    }
                },
            )
        }

        state.pendingPairingConfirmation?.let { req ->
            AlertDialog(
                onDismissRequest = vm::dismissPendingPairing,
                title = { Text("Connect to Server?") },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text("Host: ${req.name}", style = MaterialTheme.typography.bodySmall)
                        Text(
                            text = req.url,
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        )
                        Text("Workspace: ${req.cwd}", style = MaterialTheme.typography.bodySmall)
                    }
                },
                confirmButton = {
                    TextButton(onClick = vm::confirmPendingPairing) {
                        Text("Connect")
                    }
                },
                dismissButton = {
                    TextButton(onClick = vm::dismissPendingPairing) {
                        Text("Cancel")
                    }
                },
            )
        }

        state.pendingTriggerConfirmation?.let { trigger ->
            AlertDialog(
                onDismissRequest = vm::dismissPendingTrigger,
                title = { Text(if (trigger.autoSend) "Run Trigger Prompt?" else "Apply Trigger?") },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        trigger.agent?.let { Text("Agent: $it", style = MaterialTheme.typography.bodySmall) }
                        trigger.cwd?.let { Text("Workspace: $it", style = MaterialTheme.typography.bodySmall) }
                        trigger.prompt?.let {
                            Text(
                                text = it.take(400),
                                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            )
                        }
                    }
                },
                confirmButton = {
                    TextButton(onClick = vm::confirmPendingTrigger) {
                        Text(if (trigger.autoSend) "Send" else "Apply")
                    }
                },
                dismissButton = {
                    TextButton(onClick = vm::dismissPendingTrigger) {
                        Text("Cancel")
                    }
                },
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
                                .size(52.dp),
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
                        val primaryTitle = if (state.sessionId != null) {
                            activeSessionTitle ?: "New session"
                        } else {
                            state.hostName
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
                                Modifier.clickable {
                                    workspaceInitialTab = 0
                                    vm.refreshWorkspace()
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
                        if (state.items.isNotEmpty()) {
                            IconButton(
                                onClick = {
                                    val title = state.sessions
                                        .firstOrNull { it.id == state.sessionId }
                                        ?.title
                                        ?.takeIf { it.isNotBlank() }
                                        ?: state.hostName
                                    val markdown = formatTranscriptMarkdown(
                                        title = title,
                                        hostName = state.hostName,
                                        cwd = state.cwd,
                                        items = state.items,
                                    )
                                    runCatching {
                                        val shareIntent = if (markdown.length > 100_000) {
                                            val exportDir = java.io.File(context.cacheDir, "exports").apply { mkdirs() }
                                            val exportFile = java.io.File(exportDir, "redstart-transcript-${System.currentTimeMillis()}.md")
                                            exportFile.writeText(markdown)
                                            val uri = androidx.core.content.FileProvider.getUriForFile(
                                                context,
                                                "${context.packageName}.fileprovider",
                                                exportFile,
                                            )
                                            Intent(Intent.ACTION_SEND).apply {
                                                type = "text/markdown"
                                                putExtra(Intent.EXTRA_SUBJECT, title)
                                                putExtra(Intent.EXTRA_STREAM, uri)
                                                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                                            }
                                        } else {
                                            Intent(Intent.ACTION_SEND).apply {
                                                type = "text/plain"
                                                putExtra(Intent.EXTRA_SUBJECT, title)
                                                putExtra(Intent.EXTRA_TEXT, markdown)
                                            }
                                        }
                                        context.startActivity(Intent.createChooser(shareIntent, "Export transcript"))
                                    }
                                },
                            ) {
                                Icon(
                                    imageVector = Icons.Default.Download,
                                    contentDescription = "Export transcript",
                                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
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

                if (!state.isConnected && state.url.isNotBlank() && !state.showConnectionEditor && !showTailscaleCard) {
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

                state.bannerMessage?.let { msg ->
                    Surface(
                        color = MaterialTheme.colorScheme.errorContainer,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 10.dp, vertical = 6.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(msg, style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(1f))
                            TextButton(onClick = vm::dismissBanner) { Text("Dismiss") }
                        }
                    }
                }

                if (state.showConnectionEditor) {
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
                var visibleWindow by remember(state.sessionId, state.sessionRenderRevision) {
                    mutableStateOf(40)
                }
                val hiddenCount = (state.items.size - visibleWindow).coerceAtLeast(0)
                val visibleItems = remember(state.items, visibleWindow) {
                    if (state.items.size > visibleWindow) {
                        state.items.takeLast(visibleWindow)
                    } else {
                        state.items
                    }
                }
                val totalRowCount = visibleItems.size +
                    (if (hiddenCount > 0) 1 else 0) +
                    (if (state.isGenerating) 1 else 0)

                val isNearBottom by remember(totalRowCount) {
                    derivedStateOf {
                        if (totalRowCount <= 0) {
                            true
                        } else {
                            val lastVisibleIdx = listState.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: -1
                            lastVisibleIdx < 0 || lastVisibleIdx >= totalRowCount - 2
                        }
                    }
                }
                var unseenUpdates by remember(state.sessionRenderRevision) { mutableIntStateOf(0) }
                var prevItemCount by remember(state.sessionRenderRevision) { mutableIntStateOf(visibleItems.size) }

                LaunchedEffect(isNearBottom) {
                    if (isNearBottom) unseenUpdates = 0
                }

                // Instant jump to bottom whenever a session finishes loading/restoring (no fast-scroll blur).
                LaunchedEffect(state.sessionRenderRevision) {
                    unseenUpdates = 0
                    prevItemCount = visibleItems.size
                    if (totalRowCount > 0) {
                        listState.scrollToItem(totalRowCount - 1)
                    }
                }

                // During live streaming, follow the bottom ONLY when the user is already near the bottom;
                // when scrolled up, preserve scroll position and count incoming updates for the jump chip.
                val lastItemTail = (visibleItems.lastOrNull() as? TimelineItem.Chat)?.body?.length ?: 0
                LaunchedEffect(visibleItems.size, lastItemTail, state.isGenerating) {
                    if (visibleItems.size > prevItemCount && !isNearBottom) {
                        unseenUpdates += (visibleItems.size - prevItemCount)
                    }
                    prevItemCount = visibleItems.size
                    if (totalRowCount > 0 && isNearBottom) {
                        listState.scrollToItem(totalRowCount - 1)
                    }
                }

                val canSend = (state.sessionId != null && state.isConnected) || state.url.isNotBlank()
                val pttScale by animateFloatAsState(
                    targetValue = if (state.isListening) 1.14f else 1f,
                    label = "pttScale",
                )

                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth(),
                ) {
                    if (state.items.isEmpty() && state.isConnected) {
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
                                        TextButton(onClick = { visibleWindow += 40 }) {
                                            Text("Load earlier ($hiddenCount hidden)")
                                        }
                                    }
                                }
                            }
                            val lastVisibleId = visibleItems.lastOrNull()?.id
                            val lastUserIdx = visibleItems.indexOfLast {
                                it is TimelineItem.Chat && it.sender == "You"
                            }
                            items(visibleItems.size, key = { idx -> visibleItems[idx].id }) { idx ->
                                val item = visibleItems[idx]
                                when (item) {
                                    is TimelineItem.Chat -> ChatMessageCard(
                                        item = item,
                                        isLive = state.isGenerating && item.id == lastVisibleId,
                                        isSpeakingThis = state.isSpeaking && state.speakingItemId == item.id,
                                        onToggleSpeak = if (item.sender == "Agent" && item.body.isNotBlank()) {
                                            { vm.toggleSpeakTurn(item.id, item.body) }
                                        } else {
                                            null
                                        },
                                    )
                                    is TimelineItem.Tool -> {
                                        val loadMedia: suspend (String, String) -> ByteArray? = remember(state.url, state.token) {
                                            { mediaCwd, mediaPath ->
                                                WorkspaceClient.fetchRawMedia(
                                                    wsUrl = state.url,
                                                    token = state.token?.ifBlank { null },
                                                    cwd = mediaCwd,
                                                    path = mediaPath,
                                                )
                                            }
                                        }
                                        ToolCallCard(
                                            item = item,
                                            sessionCwd = state.cwd,
                                            hasSubsequentUserMessage = idx < lastUserIdx,
                                            isAgentGenerating = state.isGenerating,
                                            onAnswerQuestion = { answer -> vm.sendPrompt(answer) },
                                            loadMediaBytes = loadMedia,
                                        )
                                    }
                                    is TimelineItem.Permission -> PermissionRequestCard(
                                        item = item,
                                        onRespond = { reqId, opt, answers ->
                                            vm.respondToPermission(reqId, opt, answers)
                                        },
                                    )
                                }
                            }
                            if (state.isGenerating) {
                                item(key = "live_working_indicator") {
                                    Surface(
                                        shape = RoundedCornerShape(999.dp),
                                        color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.55f),
                                        modifier = Modifier.padding(top = 4.dp, bottom = 4.dp),
                                    ) {
                                        Row(
                                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                        ) {
                                            CircularProgressIndicator(
                                                modifier = Modifier.size(14.dp),
                                                strokeWidth = 2.dp,
                                                color = MaterialTheme.colorScheme.primary,
                                            )
                                            Text(
                                                text = state.activityLabel ?: "Working…",
                                                style = MaterialTheme.typography.labelMedium,
                                                color = MaterialTheme.colorScheme.onPrimaryContainer,
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if (!isNearBottom && totalRowCount > 0) {
                        Surface(
                            shape = RoundedCornerShape(999.dp),
                            color = MaterialTheme.colorScheme.surface,
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.6f)),
                            shadowElevation = 6.dp,
                            modifier = Modifier
                                .align(Alignment.BottomCenter)
                                .padding(bottom = 10.dp)
                                .clip(RoundedCornerShape(999.dp))
                                .clickable {
                                    unseenUpdates = 0
                                    scope.launch {
                                        if (totalRowCount > 0) {
                                            listState.animateScrollToItem(totalRowCount - 1)
                                        }
                                    }
                                },
                        ) {
                            Text(
                                text = if (unseenUpdates > 0) {
                                    "↓ View latest ${if (unseenUpdates == 1) "update" else "$unseenUpdates updates"}"
                                } else {
                                    "↓ Jump to latest"
                                },
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.primary,
                                modifier = Modifier.padding(horizontal = 14.dp, vertical = 7.dp),
                            )
                        }
                    }
                }

                if (state.isGenerating) {
                    LinearProgressIndicator(
                        modifier = Modifier.fillMaxWidth(),
                        color = MaterialTheme.colorScheme.primary,
                    )
                }

                activeConfigSheet?.let { opt ->
                    ConfigOptionBottomSheet(
                        option = opt,
                        onDismiss = { activeConfigSheet = null },
                        onChoose = { value -> vm.setConfigOption(opt.id, value) },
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
                        activePreview = state.activeFilePreview,
                        isLoading = state.workspaceLoading,
                        initialTab = workspaceInitialTab,
                        onRefresh = vm::refreshWorkspace,
                        onSearchFiles = vm::searchWorkspaceFiles,
                        onOpenDiff = vm::openGitDiff,
                        onOpenFile = vm::openWorkspaceFile,
                        onOpenHistory = vm::openGitHistory,
                        onOpenCommit = vm::openCommitDiff,
                        onClosePreview = vm::closeFilePreview,
                        onAttachFile = vm::attachWorkspaceFileToPrompt,
                        onDismiss = { showWorkspaceSheet = false },
                    )
                }

                if (showSessionAudioSheet) {
                    SessionAudioBottomSheet(
                        voiceRepliesEnabled = state.voiceRepliesEnabled,
                        handsFreeEnabled = state.handsFreeEnabled,
                        rawAudioPromptsEnabled = state.rawAudioPromptsEnabled,
                        volumeKeyPttEnabled = state.volumeKeyPttEnabled,
                        mediaButtonEnabled = state.mediaButtonEnabled,
                        pttAutoSendEnabled = state.pttAutoSendEnabled,
                        enterToSendEnabled = state.enterToSendEnabled,
                        agentSupportsAudio = state.agentCapabilities?.audioPrompt == true,
                        isSpeaking = state.isSpeaking,
                        onToggleVoiceReplies = vm::toggleVoiceReplies,
                        onHandsFreeChange = vm::setHandsFreeEnabled,
                        onRawAudioChange = vm::setRawAudioPromptsEnabled,
                        onVolumeKeyPttChange = vm::setVolumeKeyPttEnabled,
                        onMediaButtonChange = vm::setMediaButtonEnabled,
                        onPttAutoSendChange = vm::setPttAutoSendEnabled,
                        onEnterToSendChange = vm::setEnterToSendEnabled,
                        onStopSpeaking = vm::stopSpeaking,
                        onOpenVoiceSettings = { showVoiceSettingsSheet = true },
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
                    SchedulesBottomSheet(
                        schedules = state.schedules,
                        availableAgents = state.availableAgents,
                        defaultAgentId = state.activeAgentId,
                        defaultCwd = state.cwd,
                        knownCwds = knownCwds,
                        errorMessage = state.scheduleError,
                        onRefresh = vm::refreshSchedules,
                        onSave = vm::saveSchedule,
                        onToggleEnabled = { task, enabled ->
                            vm.saveSchedule(
                                id = task.id,
                                name = task.name,
                                prompt = task.prompt,
                                cronExpr = task.cronExpr,
                                agentId = task.agentId,
                                cwd = task.cwd,
                                reuseSession = task.reuseSession,
                                enabled = enabled,
                            )
                        },
                        onRunNow = vm::runScheduleNow,
                        onDelete = vm::deleteSchedule,
                        onOpenSession = vm::selectSessionById,
                        onDismiss = { showSchedulesSheet = false },
                    )
                }

                if (showAboutSheet) {
                    AboutBottomSheet(
                        versionName = appVersion,
                        birdDrawableRes = birdRes,
                        onDismiss = { showAboutSheet = false },
                    )
                }

                sessionActionsTarget?.let { target ->
                    val isPinned = target.id in state.pinnedSessionIds
                    val isArchived = target.id in state.archivedSessionIds
                    SessionActionsBottomSheet(
                        session = target,
                        isPinned = isPinned,
                        isArchived = isArchived,
                        canFork = state.agentCapabilities?.forkSession == true,
                        canClose = state.agentCapabilities?.closeSession == true,
                        onTogglePin = { vm.togglePinSession(target) },
                        onToggleArchive = {
                            if (isArchived) {
                                vm.unarchiveSession(target)
                            } else {
                                vm.archiveSession(target)
                            }
                        },
                        onFork = {
                            vm.forkSession(target)
                            scope.launch { drawerState.close() }
                        },
                        onClose = { vm.closeSession(target) },
                        onDismiss = { sessionActionsTarget = null },
                    )
                }

                if (showNewSessionRepoSheet) {
                    NewSessionRepoBottomSheet(
                        currentCwd = state.cwd,
                        knownCwds = knownCwds,
                        onStartInCwd = { path ->
                            vm.startNewSessionInCwd(path)
                            scope.launch { drawerState.close() }
                        },
                        onDismiss = { showNewSessionRepoSheet = false },
                        onBrowseDirs = vm::browseDirectories,
                    )
                }

                val filteredCommands = remember(promptInput, state.slashCommands) {
                    filterSlashCommands(promptInput, state.slashCommands)
                }

                if (filteredCommands.isNotEmpty()) {
                    Surface(
                        color = MaterialTheme.colorScheme.surface,
                        shape = MaterialTheme.shapes.medium,
                        tonalElevation = 4.dp,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(modifier = Modifier.padding(vertical = 4.dp)) {
                            filteredCommands.take(8).forEach { cmd ->
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable { vm.updateComposerDraft("${cmd.name} ") }
                                        .padding(horizontal = 12.dp, vertical = 8.dp),
                                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Text(
                                        text = cmd.name,
                                        style = MaterialTheme.typography.bodySmall.copy(
                                            fontFamily = FontFamily.Monospace,
                                        ),
                                        color = MaterialTheme.colorScheme.primary,
                                    )
                                    if (cmd.description.isNotBlank()) {
                                        Text(
                                            text = cmd.description,
                                            style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                            modifier = Modifier.weight(1f),
                                        )
                                    }
                                }
                            }
                        }
                    }
                }

                AnimatedVisibility(visible = state.isListening || state.isRecordingAudioClip) {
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
                                    text = if (state.isRecordingAudioClip) {
                                        "Recording audio clip… release to send"
                                    } else {
                                        "Listening… release to send"
                                    },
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
                var planVisibleOverride by remember(state.sessionId, planAllDone) { mutableStateOf<Boolean?>(null) }
                val showPlanCard = planSteps.isNotEmpty() && (planVisibleOverride ?: !planAllDone)
                val planBadgeLabel = if (planSteps.isNotEmpty()) {
                    if (planAllDone) "✓ Plan $planDoneCount/${planSteps.size}" else "Plan $planDoneCount/${planSteps.size}"
                } else {
                    null
                }
                val hasStatusStrip = statusActivity != null ||
                    planBadgeLabel != null ||
                    state.configOptions.isNotEmpty() ||
                    state.usedTokens != null ||
                    gitBranchChip != null
                val hasAttachments = state.pendingImages.isNotEmpty() || state.pendingResources.isNotEmpty()

                if (showPlanCard) {
                    PlanTrackerBanner(planSteps)
                }

                Surface(
                    shape = RoundedCornerShape(22.dp),
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.36f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.65f)),
                    modifier = Modifier.fillMaxWidth(),
                ) {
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
                                        usedTokens = state.usedTokens,
                                        maxTokens = state.maxTokens,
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

                                    val sendCurrentDraft = {
                                        if (canSend && (promptInput.isNotBlank() || hasAttachments)) {
                                            vm.sendPrompt(promptInput)
                                            vm.updateComposerDraft("")
                                        }
                                    }
                                    TextField(
                                        value = promptInput,
                                        onValueChange = vm::updateComposerDraft,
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
                                                if (state.isGenerating) {
                                                    "Steer or interrupt…"
                                                } else {
                                                    "Message or /command…"
                                                },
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
                                            .onPreviewKeyEvent { ev ->
                                                if (state.enterToSendEnabled &&
                                                    ev.type == KeyEventType.KeyDown &&
                                                    (ev.key == Key.Enter || ev.key == Key.NumPadEnter) &&
                                                    !ev.isShiftPressed
                                                ) {
                                                    sendCurrentDraft()
                                                    true
                                                } else {
                                                    false
                                                }
                                            },
                                    )
                                }
                            }

                            // Fixed 86dp rounded-square primary action button anchored to bottom-right so attachments/multiline don't stretch it.
                            val actionShape = RoundedCornerShape(16.dp)
                            when {
                                promptInput.isNotBlank() || hasAttachments -> {
                                    Surface(
                                        shape = actionShape,
                                        color = if (canSend) {
                                            MaterialTheme.colorScheme.primary
                                        } else {
                                            MaterialTheme.colorScheme.surfaceVariant
                                        },
                                        modifier = Modifier
                                            .size(86.dp)
                                            .clickable(enabled = canSend) {
                                                vm.sendPrompt(promptInput)
                                                vm.updateComposerDraft("")
                                            },
                                    ) {
                                        Box(contentAlignment = Alignment.Center) {
                                            Icon(
                                                imageVector = Icons.AutoMirrored.Filled.Send,
                                                contentDescription = if (state.isGenerating) "Interrupt and steer" else "Send",
                                                tint = if (canSend) {
                                                    MaterialTheme.colorScheme.onPrimary
                                                } else {
                                                    MaterialTheme.colorScheme.onSurfaceVariant
                                                },
                                                modifier = Modifier.size(30.dp),
                                            )
                                        }
                                    }
                                }
                                state.isGenerating -> {
                                    Surface(
                                        shape = actionShape,
                                        color = MaterialTheme.colorScheme.errorContainer,
                                        modifier = Modifier
                                            .size(86.dp)
                                            .clickable { vm.cancelActiveTurn() },
                                    ) {
                                        Box(contentAlignment = Alignment.Center) {
                                            Icon(
                                                imageVector = Icons.Default.Stop,
                                                contentDescription = "Stop turn",
                                                tint = MaterialTheme.colorScheme.onErrorContainer,
                                                modifier = Modifier.size(32.dp),
                                            )
                                        }
                                    }
                                }
                                else -> {
                                    Surface(
                                        shape = actionShape,
                                        color = if (canSend) {
                                            MaterialTheme.colorScheme.primary
                                        } else {
                                            MaterialTheme.colorScheme.surfaceVariant
                                        },
                                        border = if (state.isListening) {
                                            BorderStroke(3.dp, MaterialTheme.colorScheme.primaryContainer)
                                        } else {
                                            null
                                        },
                                        modifier = Modifier
                                            .size(86.dp)
                                            .scale(pttScale)
                                            .pointerInput(canSend, state.sessionId) {
                                                awaitEachGesture {
                                                    awaitFirstDown(requireUnconsumed = false)
                                                    if (!canSend) return@awaitEachGesture
                                                    val hasMic = ContextCompat.checkSelfPermission(
                                                        context,
                                                        Manifest.permission.RECORD_AUDIO,
                                                    ) == PackageManager.PERMISSION_GRANTED
                                                    if (!hasMic) {
                                                        micPermissionLauncher.launch(Manifest.permission.RECORD_AUDIO)
                                                        waitForUpOrCancellation()
                                                        return@awaitEachGesture
                                                    }
                                                    haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                                                    vm.startPushToTalk(
                                                        draftPrefix = promptInput,
                                                        onSent = { vm.updateComposerDraft("") },
                                                    )
                                                    val up = waitForUpOrCancellation()
                                                    if (up != null) {
                                                        vm.stopPushToTalk()
                                                    } else {
                                                        vm.cancelPushToTalk()
                                                    }
                                                }
                                            },
                                    ) {
                                        Box(contentAlignment = Alignment.Center) {
                                            Icon(
                                                imageVector = Icons.Default.Mic,
                                                contentDescription = "Hold to talk",
                                                tint = if (canSend) {
                                                    MaterialTheme.colorScheme.onPrimary
                                                } else {
                                                    MaterialTheme.colorScheme.onSurfaceVariant
                                                },
                                                modifier = Modifier.size(32.dp),
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

private val PanelRightOpenIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "PanelRightOpen",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        val stroke = SolidColor(Color.Black)
        path(
            stroke = stroke,
            strokeLineWidth = 2f,
            strokeLineCap = StrokeCap.Round,
            strokeLineJoin = StrokeJoin.Round,
        ) {
            moveTo(5f, 3f)
            horizontalLineTo(19f)
            quadTo(21f, 3f, 21f, 5f)
            verticalLineTo(19f)
            quadTo(21f, 21f, 19f, 21f)
            horizontalLineTo(5f)
            quadTo(3f, 21f, 3f, 19f)
            verticalLineTo(5f)
            quadTo(3f, 3f, 5f, 3f)
            close()
            moveTo(15f, 3f)
            verticalLineTo(21f)
            moveTo(10f, 15f)
            lineTo(7f, 12f)
            lineTo(10f, 9f)
        }
    }.build()
}

private val PanelRightCloseIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "PanelRightClose",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        val stroke = SolidColor(Color.Black)
        path(
            stroke = stroke,
            strokeLineWidth = 2f,
            strokeLineCap = StrokeCap.Round,
            strokeLineJoin = StrokeJoin.Round,
        ) {
            moveTo(5f, 3f)
            horizontalLineTo(19f)
            quadTo(21f, 3f, 21f, 5f)
            verticalLineTo(19f)
            quadTo(21f, 21f, 19f, 21f)
            horizontalLineTo(5f)
            quadTo(3f, 21f, 3f, 19f)
            verticalLineTo(5f)
            quadTo(3f, 3f, 5f, 3f)
            close()
            moveTo(15f, 3f)
            verticalLineTo(21f)
            moveTo(8f, 9f)
            lineTo(11f, 12f)
            lineTo(8f, 15f)
        }
    }.build()
}

internal fun filterSlashCommands(
    promptInput: String,
    commands: List<SlashCommandInfo>,
): List<SlashCommandInfo> {
    if (!promptInput.startsWith("/") || promptInput.contains(' ') || promptInput.contains('\n')) {
        return emptyList()
    }
    val query = promptInput.trim().lowercase()
    val normalized = commands.mapNotNull { cmd ->
        val trimmed = cmd.name.trim()
        if (trimmed.isEmpty()) {
            null
        } else {
            val withSlash = if (trimmed.startsWith("/")) trimmed else "/$trimmed"
            cmd.copy(name = withSlash)
        }
    }
    val prefixMatches = normalized.filter { it.name.lowercase().startsWith(query) }
    val substringMatches = normalized.filter {
        val low = it.name.lowercase()
        !low.startsWith(query) && low.contains(query.removePrefix("/"))
    }
    return prefixMatches + substringMatches
}
