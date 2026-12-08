package cc.westness.redstart

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.IntentSenderRequest
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CameraAlt
import androidx.compose.material.icons.filled.DocumentScanner
import androidx.compose.material.icons.filled.PhotoLibrary
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SuggestionChip
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import com.google.mlkit.vision.documentscanner.GmsDocumentScannerOptions
import com.google.mlkit.vision.documentscanner.GmsDocumentScanning
import com.google.mlkit.vision.documentscanner.GmsDocumentScanningResult
import java.io.ByteArrayOutputStream
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private const val MAX_CAPTURED_UPLOAD_BYTES = 12 * 1024 * 1024

@Composable
internal fun FleetOpsActionDialog(
    state: RedstartUiState,
    vm: RedstartViewModel,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()

    LaunchedEffect(state.isConnected, state.url, state.token) {
        val targetUrl = state.url
        if (state.isConnected && targetUrl.isNotBlank()) {
            val beforeIds = vm.state.value.pendingHumanOps.mapTo(mutableSetOf()) { it.id }
            val fetched = FleetOpsApiClient.fetchPendingOps(targetUrl, state.token)
            if (fetched != null) {
                vm.reconcilePendingHumanOps(targetUrl, fetched, beforeIds)
            }
        }
    }

    val activeOp = state.pendingHumanOps.firstOrNull() ?: return

    var replyText by remember(activeOp.id) { mutableStateOf("") }
    var submitting by remember(activeOp.id) { mutableStateOf(false) }
    var errorMsg by remember(activeOp.id) { mutableStateOf<String?>(null) }

    fun submitReply(payload: HumanOpReplyPayload) {
        if (submitting) return
        val opId = activeOp.id
        val targetUrl = state.url
        val targetToken = state.token
        submitting = true
        errorMsg = null
        scope.launch {
            val result = FleetOpsApiClient.respondPendingOp(targetUrl, targetToken, opId, payload)
            submitting = false
            applyRespondResult(
                result = result,
                opId = opId,
                deliveredNotice = if (payload.approved) "Response sent to agent" else "Request declined",
                failedMessage = "Could not deliver response — check connection and retry.",
                vm = vm,
                onError = { errorMsg = it },
            )
        }
    }

    fun uploadAndSubmitUri(uri: Uri, deleteAfter: Boolean) {
        if (submitting) return
        val opId = activeOp.id
        val targetUrl = state.url
        val targetToken = state.token
        val note = replyText.trim().ifBlank { null }
        submitting = true
        errorMsg = null
        scope.launch {
            val uploaded = uploadUriToHost(context, targetUrl, targetToken, uri, deleteAfter)
            if (uploaded == null) {
                submitting = false
                errorMsg = "Image upload failed."
                return@launch
            }
            val result = FleetOpsApiClient.respondPendingOp(
                wsUrl = targetUrl,
                token = targetToken,
                opId = opId,
                payload = HumanOpReplyPayload(
                    approved = true,
                    text = note,
                    attachmentPath = uploaded.path,
                    mimeType = uploaded.mimeType,
                ),
            )
            submitting = false
            applyRespondResult(
                result = result,
                opId = opId,
                deliveredNotice = "Image sent to agent",
                failedMessage = "Upload succeeded but response could not be delivered — retry.",
                vm = vm,
                onError = { errorMsg = it },
            )
        }
    }

    val mediaLaunchers = rememberFleetOpMediaLaunchers(
        opId = activeOp.id,
        onCapturedUri = ::uploadAndSubmitUri,
        onError = { errorMsg = it },
    )

    FleetOpAlertDialogContent(
        op = activeOp,
        ui = FleetOpDialogUiState(
            replyText = replyText,
            submitting = submitting,
            errorMsg = errorMsg,
        ),
        callbacks = FleetOpDialogCallbacks(
            onReplyTextChange = { replyText = it },
            onSubmit = ::submitReply,
            onLaunchCamera = mediaLaunchers.launchCamera,
            onLaunchDocScan = mediaLaunchers.launchDocScan,
            onLaunchGallery = mediaLaunchers.launchGallery,
        ),
    )
}

private fun applyRespondResult(
    result: HumanOpRespondResult,
    opId: String,
    deliveredNotice: String,
    failedMessage: String,
    vm: RedstartViewModel,
    onError: (String) -> Unit,
) {
    when (result) {
        HumanOpRespondResult.DELIVERED -> {
            vm.dismissPendingHumanOp(opId)
            vm.showBannerNotice(deliveredNotice)
        }
        HumanOpRespondResult.NOT_FOUND -> {
            vm.dismissPendingHumanOp(opId)
            vm.showBannerNotice("Request already expired or resolved")
        }
        HumanOpRespondResult.FAILED -> onError(failedMessage)
    }
}

private data class FleetOpMediaLaunchers(
    val launchCamera: () -> Unit,
    val launchDocScan: () -> Unit,
    val launchGallery: () -> Unit,
)

@Composable
private fun rememberFleetOpMediaLaunchers(
    opId: String,
    onCapturedUri: (Uri, Boolean) -> Unit,
    onError: (String) -> Unit,
): FleetOpMediaLaunchers {
    val context = LocalContext.current
    var pendingCameraUri by remember(opId) { mutableStateOf<Uri?>(null) }

    val cameraLauncher = rememberLauncherForActivityResult(ActivityResultContracts.TakePicture()) { ok ->
        val uri = pendingCameraUri
        pendingCameraUri = null
        if (ok && uri != null) {
            onCapturedUri(uri, true)
        } else if (uri != null) {
            DeviceCaptureHelpers.deleteCaptureUri(context, uri)
        }
    }
    val cameraPermLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { granted ->
        if (granted) {
            val uri = DeviceCaptureHelpers.createCameraCaptureUri(context)
            pendingCameraUri = uri
            cameraLauncher.launch(uri)
        } else {
            onError("Camera permission is required to capture a photo.")
        }
    }
    val galleryLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.PickVisualMedia(),
    ) { uri ->
        if (uri != null) onCapturedUri(uri, false)
    }
    val docScannerLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.StartIntentSenderForResult(),
    ) { result ->
        if (result.resultCode == Activity.RESULT_OK) {
            val pageUri = GmsDocumentScanningResult.fromActivityResultIntent(result.data)
                ?.pages?.firstOrNull()?.imageUri
            if (pageUri != null) onCapturedUri(pageUri, false)
        }
    }

    val launchCamera = {
        val granted = ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.CAMERA,
        ) == PackageManager.PERMISSION_GRANTED
        if (granted) {
            val uri = DeviceCaptureHelpers.createCameraCaptureUri(context)
            pendingCameraUri = uri
            cameraLauncher.launch(uri)
        } else {
            cameraPermLauncher.launch(Manifest.permission.CAMERA)
        }
    }

    val launchDocScan: () -> Unit = {
        val activity = context as? Activity
        if (activity == null) {
            launchCamera()
        } else {
            val options = GmsDocumentScannerOptions.Builder()
                .setGalleryImportAllowed(true)
                .setPageLimit(1)
                .setResultFormats(GmsDocumentScannerOptions.RESULT_FORMAT_JPEG)
                .setScannerMode(GmsDocumentScannerOptions.SCANNER_MODE_FULL)
                .build()
            GmsDocumentScanning.getClient(options)
                .getStartScanIntent(activity)
                .addOnSuccessListener { sender ->
                    docScannerLauncher.launch(IntentSenderRequest.Builder(sender).build())
                }
                .addOnFailureListener {
                    onError("Document scanner unavailable; try Camera or Gallery.")
                }
        }
    }

    return FleetOpMediaLaunchers(
        launchCamera = launchCamera,
        launchDocScan = launchDocScan,
        launchGallery = {
            galleryLauncher.launch(
                PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly),
            )
        },
    )
}

private data class FleetOpDialogUiState(
    val replyText: String,
    val submitting: Boolean,
    val errorMsg: String?,
)

private data class FleetOpDialogCallbacks(
    val onReplyTextChange: (String) -> Unit,
    val onSubmit: (HumanOpReplyPayload) -> Unit,
    val onLaunchCamera: () -> Unit,
    val onLaunchDocScan: () -> Unit,
    val onLaunchGallery: () -> Unit,
)

@Composable
private fun FleetOpAlertDialogContent(
    op: PendingHumanOpUi,
    ui: FleetOpDialogUiState,
    callbacks: FleetOpDialogCallbacks,
) {
    AlertDialog(
        onDismissRequest = { if (!ui.submitting) callbacks.onSubmit(HumanOpReplyPayload(approved = false)) },
        icon = if (op.isHomelabOp) {
            { Icon(Icons.Default.Warning, contentDescription = null, tint = MaterialTheme.colorScheme.error) }
        } else {
            null
        },
        title = {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(op.title, style = MaterialTheme.typography.titleMedium)
                Text(
                    text = op.hostName,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        },
        text = { FleetOpDialogBody(op = op, ui = ui, callbacks = callbacks) },
        confirmButton = {
            if (!op.isMediaInput) {
                val canConfirm = !ui.submitting && (op.inputKind != "text" || ui.replyText.isNotBlank())
                val colors = if (op.isHomelabOp) {
                    ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error)
                } else {
                    ButtonDefaults.buttonColors()
                }
                Button(
                    enabled = canConfirm,
                    colors = colors,
                    onClick = {
                        callbacks.onSubmit(
                            HumanOpReplyPayload(
                                approved = true,
                                text = ui.replyText.trim().ifBlank { null },
                            ),
                        )
                    },
                ) {
                    Text(if (op.isHomelabOp) "Approve & Run" else "Confirm")
                }
            }
        },
        dismissButton = {
            TextButton(
                enabled = !ui.submitting,
                onClick = { callbacks.onSubmit(HumanOpReplyPayload(approved = false)) },
            ) {
                Text(if (op.isHomelabOp) "Deny" else "Decline")
            }
        },
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun FleetOpDialogBody(
    op: PendingHumanOpUi,
    ui: FleetOpDialogUiState,
    callbacks: FleetOpDialogCallbacks,
) {
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text(op.prompt, style = MaterialTheme.typography.bodyMedium)
        if (op.isHomelabOp && !op.commandPreview.isNullOrBlank()) {
            Surface(
                color = MaterialTheme.colorScheme.surfaceVariant,
                shape = RoundedCornerShape(8.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(
                    text = op.commandPreview,
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    modifier = Modifier.padding(10.dp),
                )
            }
        }
        if (op.options.isNotEmpty()) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                op.options.forEach { choice ->
                    SuggestionChip(
                        onClick = {
                            if (!ui.submitting) {
                                callbacks.onSubmit(
                                    HumanOpReplyPayload(
                                        approved = true,
                                        selectedOption = choice,
                                        text = choice,
                                    ),
                                )
                            }
                        },
                        label = { Text(choice) },
                    )
                }
            }
        }
        if (op.inputKind == "text" || op.isMediaInput) {
            OutlinedTextField(
                value = ui.replyText,
                onValueChange = callbacks.onReplyTextChange,
                modifier = Modifier.fillMaxWidth(),
                enabled = !ui.submitting,
                label = { Text(if (op.isMediaInput) "Optional note" else "Your response") },
                maxLines = 4,
            )
        }
        if (op.isMediaInput) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (op.inputKind == "document_scan") {
                    Button(onClick = callbacks.onLaunchDocScan, enabled = !ui.submitting) {
                        Icon(Icons.Default.DocumentScanner, contentDescription = null)
                        Text(" Scan", style = MaterialTheme.typography.labelLarge)
                    }
                } else {
                    Button(onClick = callbacks.onLaunchCamera, enabled = !ui.submitting) {
                        Icon(Icons.Default.CameraAlt, contentDescription = null)
                        Text(" Camera", style = MaterialTheme.typography.labelLarge)
                    }
                }
                OutlinedButton(onClick = callbacks.onLaunchGallery, enabled = !ui.submitting) {
                    Icon(Icons.Default.PhotoLibrary, contentDescription = null)
                    Text(" Gallery", style = MaterialTheme.typography.labelLarge)
                }
            }
        }
        if (!ui.errorMsg.isNullOrBlank()) {
            Text(
                text = ui.errorMsg,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.error,
            )
        }
    }
}

private suspend fun uploadUriToHost(
    context: Context,
    wsUrl: String,
    token: String?,
    uri: Uri,
    deleteAfter: Boolean,
): UploadedAttachmentResult? = withContext(Dispatchers.IO) {
    try {
        val mime = context.contentResolver.getType(uri)?.ifBlank { null } ?: "image/jpeg"
        val ext = if (mime.contains("png")) "png" else "jpg"
        val bytes = context.contentResolver.openInputStream(uri)?.use { stream ->
            val out = ByteArrayOutputStream()
            val buf = ByteArray(8192)
            var total = 0
            while (true) {
                val n = stream.read(buf)
                if (n <= 0) break
                total += n
                if (total > MAX_CAPTURED_UPLOAD_BYTES) return@withContext null
                out.write(buf, 0, n)
            }
            out.toByteArray()
        } ?: return@withContext null
        FleetOpsApiClient.uploadImageBytes(
            wsUrl = wsUrl,
            token = token,
            filename = "phone-capture-${System.currentTimeMillis()}.$ext",
            mimeType = mime,
            bytes = bytes,
        )
    } finally {
        if (deleteAfter) DeviceCaptureHelpers.deleteCaptureUri(context, uri)
    }
}
