package cc.westness.redstart

import android.Manifest
import android.app.Activity
import android.content.pm.PackageManager
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.IntentSenderRequest
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.hapticfeedback.HapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.core.content.ContextCompat
import com.google.mlkit.vision.documentscanner.GmsDocumentScannerOptions
import com.google.mlkit.vision.documentscanner.GmsDocumentScanning
import com.google.mlkit.vision.documentscanner.GmsDocumentScanningResult
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import uniffi.redstart_core.ConfigOptionInfo
import uniffi.redstart_core.SessionInfo

@Stable
internal class RedstartModalState(
    initialTab: UnifiedFilterTab,
    val remoteMetaCoordinator: RemoteSessionMetaCoordinator = RemoteSessionMetaCoordinator(),
    private val catalogRevTracker: CatalogRevTracker = CatalogRevTracker(),
) {
    var showAttachSheet by mutableStateOf(false)
    var showNewSessionRepoSheet by mutableStateOf(false)
    var newSessionWorktreeMode by mutableStateOf(false)
    var worktreeCleanupTarget by mutableStateOf<WorktreeCleanupTarget?>(null)
    var sessionActionsTarget by mutableStateOf<SessionInfo?>(null)
    var sessionActionsItem by mutableStateOf<UnifiedSessionUi?>(null)
    var activeConfigSheet by mutableStateOf<ConfigOptionInfo?>(null)
    var showSessionAudioSheet by mutableStateOf(false)
    var showWorkspaceSheet by mutableStateOf(false)
    var workspaceInitialTab by mutableIntStateOf(0)
    var workspaceFocusPanelId by mutableStateOf<String?>(null)
    var showVoiceSettingsSheet by mutableStateOf(false)
    var showSchedulesSheet by mutableStateOf(false)
    var showAboutSheet by mutableStateOf(false)
    var showAuthSheet by mutableStateOf(false)
    var showUsageSheet by mutableStateOf(false)
    var showAttentionSheet by mutableStateOf(false)
    var attentionInitialAllHosts by mutableStateOf(false)
    var showAgentHubSheet by mutableStateOf(false)
    var showMcpHubSheet by mutableStateOf(false)
    var teleportTarget by mutableStateOf<TeleportRequestTarget?>(null)
    var handoffTarget by mutableStateOf<HandoffRequestTarget?>(null)
    var showMatrixSheet by mutableStateOf(false)
    var showPrivateShell by mutableStateOf(false)
    var privateShellCwd by mutableStateOf<String?>(null)
    var privateShellSuggestion by mutableStateOf<PendingSuggestedTerminalCommand?>(null)
    var privateShellSessionId by mutableStateOf<String?>(null)
    var showVirtualBrowser by mutableStateOf(false)
    var virtualBrowserDisplayId by mutableStateOf<String?>(null)
    var unifiedFilters by mutableStateOf(UnifiedFilterState(tab = initialTab))
    var unifiedSnapshot by mutableStateOf<FleetSessionsSnapshotUi?>(null)
    var unifiedRefreshTick by mutableIntStateOf(0)
    private val unifiedFetchGenCounter = AtomicLong(0L)
    val unifiedFetchGen: Long get() = unifiedFetchGenCounter.get()
    var pendingChatDownloadPath by mutableStateOf<String?>(null)

    fun invalidatePendingUnifiedRefresh() {
        unifiedFetchGenCounter.incrementAndGet()
    }

    fun applyFetchedUnifiedSnapshot(
        fetchGen: Long,
        fetched: FleetSessionsSnapshotUi,
        expectedEpoch: Long? = null,
    ): Boolean {
        if (fetchGen != unifiedFetchGenCounter.get()) return false
        if (!catalogRevTracker.acceptFleetRev(fetched.catalogRev, expectedEpoch = expectedEpoch)) return false
        unifiedSnapshot = remoteMetaCoordinator.applyPendingOverrides(fetched)
        return true
    }

    suspend fun refreshUnifiedSnapshot(
        wsUrl: String,
        token: String?,
        expectedEpoch: Long = catalogRevTracker.currentEpoch(),
        fetcher: suspend (wsUrl: String, token: String?, includeArchived: Boolean) -> FleetSessionsSnapshotUi? =
            UnifiedMenuApi::fetchFleetSessions,
    ) {
        val fetchGen = unifiedFetchGenCounter.get()
        val fetched = fetcher(wsUrl, token, unifiedFilters.includeArchived)
        if (fetched != null) applyFetchedUnifiedSnapshot(fetchGen, fetched, expectedEpoch = expectedEpoch)
    }

    fun patchUnifiedSessionMeta(hostId: String, sessionId: String, pinned: Boolean?, archived: Boolean?) {
        unifiedSnapshot = unifiedSnapshot?.let { snap ->
            UnifiedMenuApi.patchSnapshotSessionMeta(snap, hostId, sessionId, pinned, archived)
        }
    }

    fun findRemoteSessionMeta(hostId: String, sessionId: String): Pair<Boolean, Boolean>? =
        unifiedSnapshot?.sessions
            ?.firstOrNull { !it.isSelf && it.hostId == hostId && it.sessionId == sessionId }
            ?.let { it.pinned to it.archived }

    fun openWorkspace(tab: Int, focusPanelId: String? = null) {
        workspaceInitialTab = tab
        workspaceFocusPanelId = focusPanelId
        showWorkspaceSheet = true
    }

    fun openPrivateShell(
        cwd: String? = null,
        suggestion: PendingSuggestedTerminalCommand? = null,
        sessionId: String? = null,
    ) {
        privateShellCwd = cwd ?: suggestion?.cwd
        privateShellSuggestion = suggestion
        privateShellSessionId = sessionId?.takeIf { it.isNotBlank() }
        showWorkspaceSheet = false
        showPrivateShell = true
    }

    fun openVirtualBrowser(displayId: String? = null) {
        virtualBrowserDisplayId = displayId?.takeIf { it.isNotBlank() }
        showWorkspaceSheet = false
        showVirtualBrowser = true
    }

    fun openAttention(allHosts: Boolean = false) {
        attentionInitialAllHosts = allHosts
        showAttentionSheet = true
    }

    fun dismissAllForHandsFreeMode() {
        showAttachSheet = false
        showNewSessionRepoSheet = false
        worktreeCleanupTarget = null
        sessionActionsTarget = null
        sessionActionsItem = null
        activeConfigSheet = null
        showSessionAudioSheet = false
        showWorkspaceSheet = false
        showVoiceSettingsSheet = false
        showSchedulesSheet = false
        showAboutSheet = false
        showAuthSheet = false
        showUsageSheet = false
        showAttentionSheet = false
        attentionInitialAllHosts = false
        showAgentHubSheet = false
        teleportTarget = null
        handoffTarget = null
        showMatrixSheet = false
        showPrivateShell = false
        privateShellSuggestion = null
        privateShellSessionId = null
        showVirtualBrowser = false
        virtualBrowserDisplayId = null
        showMcpHubSheet = false
    }

    fun resetForHostSwitch(tab: UnifiedFilterTab) {
        worktreeCleanupTarget = null
        showNewSessionRepoSheet = false
        showMcpHubSheet = false
        showAgentHubSheet = false
        attentionInitialAllHosts = false
        teleportTarget = null
        handoffTarget = null
        showMatrixSheet = false
        showPrivateShell = false
        privateShellSuggestion = null
        privateShellSessionId = null
        showVirtualBrowser = false
        virtualBrowserDisplayId = null
        invalidatePendingUnifiedRefresh()
        catalogRevTracker.resetFleetRev()
        remoteMetaCoordinator.reset()
        unifiedSnapshot = null
        unifiedFilters = UnifiedFilterState(tab = tab)
    }

    fun hasAnyOverlay(
        drawerOpen: Boolean,
        isConnected: Boolean = true,
        hasCwd: Boolean = true,
    ): Boolean = listOf(
        drawerOpen,
        showAttachSheet,
        showNewSessionRepoSheet,
        showMcpHubSheet,
        showMatrixSheet && isConnected && hasCwd,
        showPrivateShell,
        showVirtualBrowser,
        teleportTarget != null,
        handoffTarget != null,
        worktreeCleanupTarget != null,
        sessionActionsTarget != null,
        activeConfigSheet != null,
        showSessionAudioSheet,
        showWorkspaceSheet,
        showVoiceSettingsSheet,
        showSchedulesSheet,
        showAboutSheet,
        showAuthSheet,
        showUsageSheet,
        showAttentionSheet,
        showAgentHubSheet,
        pendingChatDownloadPath != null,
    ).any { it }
}

internal class DeviceCaptureActions(
    val requestMicPermission: () -> Unit,
    val requestEnterHandsFreeMode: () -> Unit,
    val launchCamera: (forOcr: Boolean) -> Unit,
    val launchDocumentScanner: () -> Unit,
    val launchPhotoPicker: () -> Unit,
    val launchLocation: () -> Unit,
)

@Composable
internal fun rememberDeviceCaptureActions(
    vm: RedstartViewModel,
    hardIncompatible: Boolean,
    haptics: HapticFeedback,
    scope: CoroutineScope,
): DeviceCaptureActions {
    val context = LocalContext.current
    var pendingEnterHandsFreeMode by rememberSaveable { mutableStateOf(false) }
    val micPermissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission(),
    ) { granted ->
        val enterHandsFree = pendingEnterHandsFreeMode
        pendingEnterHandsFreeMode = false
        if (granted && enterHandsFree) {
            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
            vm.enterHandsFreeMode()
        } else if (!granted) {
            vm.dismissBanner()
        }
    }
    val photoPickerLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.PickVisualMedia(),
    ) { uri -> if (uri != null) vm.attachImageUri(uri) }

    var pendingCameraUriString by rememberSaveable { mutableStateOf<String?>(null) }
    var pendingCameraForOcr by rememberSaveable { mutableStateOf(false) }
    val cameraLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.TakePicture(),
    ) { success ->
        val uri = pendingCameraUriString?.let { Uri.parse(it) }
        val forOcr = pendingCameraForOcr
        pendingCameraUriString = null
        pendingCameraForOcr = false
        handleCameraResult(context, vm, scope, success, uri, forOcr)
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
            val pages = GmsDocumentScanningResult.fromActivityResultIntent(result.data)?.pages.orEmpty()
            for (page in pages) vm.attachImageUri(page.imageUri)
        }
    }
    val locationPermissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission(),
    ) { granted ->
        if (granted) {
            fetchCurrentLocationTag(context, vm, scope)
        } else {
            vm.showTransientBanner("Location permission denied")
        }
    }

    return DeviceCaptureActions(
        requestMicPermission = { micPermissionLauncher.launch(Manifest.permission.RECORD_AUDIO) },
        requestEnterHandsFreeMode = {
            if (!hardIncompatible) {
                tryEnterHandsFreeMode(context, vm, haptics) {
                    pendingEnterHandsFreeMode = true
                    micPermissionLauncher.launch(Manifest.permission.RECORD_AUDIO)
                }
            }
        },
        launchCamera = { forOcr ->
            pendingCameraForOcr = forOcr
            launchCameraWithPermission(
                context = context,
                onReady = { uri -> pendingCameraUriString = uri.toString(); cameraLauncher.launch(uri) },
                onRequestPermission = { cameraPermissionLauncher.launch(Manifest.permission.CAMERA) },
            )
        },
        launchDocumentScanner = {
            launchDocumentScannerIntent(context, vm) { docScannerLauncher.launch(it) }
        },
        launchPhotoPicker = {
            photoPickerLauncher.launch(
                PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly),
            )
        },
        launchLocation = {
            launchLocationWithPermission(
                context = context,
                onGranted = { fetchCurrentLocationTag(context, vm, scope) },
                onRequestPermission = { locationPermissionLauncher.launch(Manifest.permission.ACCESS_COARSE_LOCATION) },
            )
        },
    )
}

private fun tryEnterHandsFreeMode(
    context: android.content.Context,
    vm: RedstartViewModel,
    haptics: HapticFeedback,
    onRequestMic: () -> Unit,
) {
    val hasMic = ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) ==
        PackageManager.PERMISSION_GRANTED
    if (hasMic) {
        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
        vm.enterHandsFreeMode()
    } else {
        onRequestMic()
    }
}

private fun launchCameraWithPermission(
    context: android.content.Context,
    onReady: (Uri) -> Unit,
    onRequestPermission: () -> Unit,
) {
    val hasCamera = ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) ==
        PackageManager.PERMISSION_GRANTED
    if (hasCamera) onReady(DeviceCaptureHelpers.createCameraCaptureUri(context)) else onRequestPermission()
}

private fun launchLocationWithPermission(
    context: android.content.Context,
    onGranted: () -> Unit,
    onRequestPermission: () -> Unit,
) {
    val hasLocation = ContextCompat.checkSelfPermission(context, Manifest.permission.ACCESS_COARSE_LOCATION) ==
        PackageManager.PERMISSION_GRANTED
    if (hasLocation) onGranted() else onRequestPermission()
}

private fun launchDocumentScannerIntent(
    context: android.content.Context,
    vm: RedstartViewModel,
    onLaunch: (IntentSenderRequest) -> Unit,
) {
    val activity = context as? Activity ?: return
    val options = GmsDocumentScannerOptions.Builder()
        .setGalleryImportAllowed(true)
        .setPageLimit(5)
        .setResultFormats(GmsDocumentScannerOptions.RESULT_FORMAT_JPEG)
        .setScannerMode(GmsDocumentScannerOptions.SCANNER_MODE_FULL)
        .build()
    GmsDocumentScanning.getClient(options)
        .getStartScanIntent(activity)
        .addOnSuccessListener { onLaunch(IntentSenderRequest.Builder(it).build()) }
        .addOnFailureListener { err ->
            vm.showTransientBanner("Document scanner unavailable: ${err.message ?: "error"}")
        }
}

private fun handleCameraResult(
    context: android.content.Context,
    vm: RedstartViewModel,
    scope: CoroutineScope,
    success: Boolean,
    uri: Uri?,
    forOcr: Boolean,
) {
    if (uri == null) return
    if (!success) {
        DeviceCaptureHelpers.deleteCaptureUri(context, uri)
        return
    }
    if (!forOcr) {
        vm.attachImageUri(uri, deleteCaptureAfterEncode = true)
        return
    }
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
}

private fun fetchCurrentLocationTag(
    context: android.content.Context,
    vm: RedstartViewModel,
    scope: CoroutineScope,
) {
    scope.launch {
        DeviceCaptureHelpers.resolveCurrentLocationTag(context)
            .onSuccess { tag -> vm.appendDraftText(tag) }
            .onFailure { err ->
                vm.showTransientBanner(err.message ?: "Could not fetch location")
            }
    }
}
