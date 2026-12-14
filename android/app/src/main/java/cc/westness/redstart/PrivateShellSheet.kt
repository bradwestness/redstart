package cc.westness.redstart

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.view.WindowManager
import android.widget.EditText
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.ElectricalServices
import androidx.compose.material.icons.filled.Keyboard
import androidx.compose.material.icons.filled.KeyboardHide
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import androidx.compose.ui.window.SecureFlagPolicy

internal val SHIELD_GREEN_DARK = Color(0xFF34D399)
internal val SHIELD_GREEN_LIGHT = Color(0xFF059669)

@Composable
internal fun PrivateShellDialog(
    baseWsUrl: String,
    token: String?,
    cwd: String?,
    initialSuggestion: PendingSuggestedTerminalCommand?,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val controller = remember(baseWsUrl, token, cwd) {
        PrivateShellController(baseWsUrl, token, cwd, scope)
    }
    val ui by controller.uiState.collectAsState()
    var suggestion by remember(initialSuggestion) { mutableStateOf(initialSuggestion) }
    var fontSizeSp by remember { mutableFloatStateOf(12f) }
    var imeEditText by remember { mutableStateOf<EditText?>(null) }
    var confirmClose by remember { mutableStateOf(false) }

    DisposableEffect(controller) {
        controller.connect()
        onDispose { controller.disconnect() }
    }
    ObservePrivateShellResume(controller)

    LaunchedEffect(ui.status) {
        if (ui.status == PrivateShellStatus.EXITED) {
            controller.disconnect()
            onDismiss()
        }
    }

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(
            usePlatformDefaultWidth = false,
            dismissOnBackPress = false,
            dismissOnClickOutside = false,
            decorFitsSystemWindows = false,
            securePolicy = SecureFlagPolicy.SecureOn,
        ),
    ) {
        ApplyWindowFlagSecure()
        val darkTheme = isSystemInDarkTheme()
        val imeVisible = WindowInsets.ime.getBottom(LocalDensity.current) > 0
        Surface(
            modifier = Modifier
                .fillMaxSize()
                .systemBarsPadding()
                .imePadding(),
            color = MaterialTheme.colorScheme.background,
        ) {
            Column(modifier = Modifier.fillMaxSize()) {
                PrivateShellHeader(
                    ui = ui,
                    darkTheme = darkTheme,
                    imeVisible = imeVisible,
                    onZoomOut = { fontSizeSp = (fontSizeSp - 1.5f).coerceAtLeast(8.5f) },
                    onZoomIn = { fontSizeSp = (fontSizeSp + 1.5f).coerceAtMost(20f) },
                    onReconnect = { controller.connect() },
                    onToggleKeyboard = {
                        if (imeVisible) {
                            hidePrivateShellKeyboard(imeEditText)
                        } else {
                            showPrivateShellKeyboard(imeEditText)
                        }
                    },
                    onClose = {
                        if (ui.hasRunningForegroundJob()) {
                            confirmClose = true
                        } else {
                            controller.disconnect()
                            onDismiss()
                        }
                    },
                )
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                if (ui.status.showsStatusBanner()) {
                    PrivateShellStatusBanner(
                        ui = ui,
                        onReconnect = {
                            if (ui.status == PrivateShellStatus.RECONNECTING) {
                                controller.reconnectNow()
                            } else {
                                controller.connect()
                            }
                        },
                    )
                }
                if (ui.status != PrivateShellStatus.INSECURE_TRANSPORT) {
                    suggestion?.let { item ->
                        PrivateShellSuggestionBar(
                            suggestion = item,
                            actionsEnabled = ui.status == PrivateShellStatus.CONNECTED,
                            onInsert = {
                                if (controller.sendBytes(item.command.toByteArray(Charsets.UTF_8))) {
                                    suggestion = null
                                    showPrivateShellKeyboard(imeEditText)
                                }
                            },
                            onRun = {
                                if (controller.sendBytes("${item.command}\r".toByteArray(Charsets.UTF_8))) {
                                    suggestion = null
                                    showPrivateShellKeyboard(imeEditText)
                                }
                            },
                            onDismiss = { suggestion = null },
                        )
                    }
                }
                if (ui.status == PrivateShellStatus.INSECURE_TRANSPORT) {
                    PrivateShellInsecureCard(
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxWidth(),
                        darkTheme = darkTheme,
                    )
                } else {
                    PrivateShellGrid(
                        snapshot = ui.snapshot,
                        fontSizeSp = fontSizeSp,
                        darkTheme = darkTheme,
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxWidth(),
                        onResize = { c, r -> controller.resize(c, r) },
                        onScrollback = { controller.setScrollback(it) },
                        onTapGrid = { showPrivateShellKeyboard(imeEditText) },
                    )
                    PrivateShellImeBridge(
                        onBindEditText = { imeEditText = it },
                        onTypedText = { controller.sendTypedText(it) },
                        onSendRawBytes = { controller.sendBytes(it) },
                    )
                    PrivateShellExtraKeyToolbar(
                        ctrlArmed = ui.ctrlArmed,
                        onToggleCtrl = controller::toggleCtrl,
                        onSendBytes = { controller.sendBytes(it) },
                        onFocusKeyboard = { showPrivateShellKeyboard(imeEditText) },
                    )
                }
            }
        }
        if (confirmClose) {
            PrivateShellCloseConfirmDialog(
                processName = ui.foregroundProcess,
                onKeepRunning = { confirmClose = false },
                onTerminate = {
                    confirmClose = false
                    controller.disconnect()
                    onDismiss()
                },
            )
        }
    }
}

@Composable
private fun ObservePrivateShellResume(controller: PrivateShellController) {
    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(lifecycleOwner, controller) {
        val observer = LifecycleEventObserver { _, event ->
            if (
                event == Lifecycle.Event.ON_RESUME &&
                controller.uiState.value.status == PrivateShellStatus.RECONNECTING
            ) {
                controller.reconnectNow()
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }
}

@Composable
private fun PrivateShellCloseConfirmDialog(
    processName: String?,
    onKeepRunning: () -> Unit,
    onTerminate: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onKeepRunning,
        title = { Text("Close Private Shell?") },
        text = {
            Text(
                "A process (${processName ?: "running job"}) is still running in this shell. " +
                    "Closing now will terminate it on the host.",
            )
        },
        confirmButton = {
            TextButton(onClick = onTerminate) {
                Text("Terminate & Close", color = MaterialTheme.colorScheme.error)
            }
        },
        dismissButton = {
            TextButton(onClick = onKeepRunning) { Text("Keep running") }
        },
    )
}

@Composable
private fun ApplyWindowFlagSecure() {
    val context = LocalContext.current
    val view = LocalView.current
    DisposableEffect(context, view) {
        val dialogWindow = (view.parent as? DialogWindowProvider)?.window
        val activityWindow = context.findActivity()?.window
        val hadDialogFlag = dialogWindow != null &&
            (dialogWindow.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE) != 0
        val hadActivityFlag = activityWindow != null &&
            (activityWindow.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE) != 0
        dialogWindow?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        activityWindow?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        onDispose {
            if (!hadDialogFlag) dialogWindow?.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
            if (!hadActivityFlag) activityWindow?.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
        }
    }
}

private tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}

@Composable
private fun PrivateShellHeader(
    ui: PrivateShellUiState,
    darkTheme: Boolean,
    imeVisible: Boolean,
    onZoomOut: () -> Unit,
    onZoomIn: () -> Unit,
    onReconnect: () -> Unit,
    onToggleKeyboard: () -> Unit,
    onClose: () -> Unit,
) {
    val shieldColor = if (darkTheme) SHIELD_GREEN_DARK else SHIELD_GREEN_LIGHT
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 6.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(
                imageVector = Icons.Default.Lock,
                contentDescription = "End-to-end encrypted",
                tint = shieldColor,
                modifier = Modifier.size(17.dp),
            )
            Text(
                text = "Private Shell",
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                softWrap = false,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            HeaderFontChip(label = "A-", onClick = onZoomOut)
            HeaderFontChip(label = "A+", onClick = onZoomIn)
            IconButton(onClick = onToggleKeyboard, modifier = Modifier.size(32.dp)) {
                Icon(
                    imageVector = if (imeVisible) Icons.Default.KeyboardHide else Icons.Default.Keyboard,
                    contentDescription = if (imeVisible) "Hide keyboard" else "Show keyboard",
                    modifier = Modifier.size(18.dp),
                )
            }
            IconButton(onClick = onReconnect, modifier = Modifier.size(32.dp)) {
                Icon(
                    imageVector = Icons.Default.ElectricalServices,
                    contentDescription = "Restart shell",
                    modifier = Modifier.size(18.dp),
                )
            }
            IconButton(onClick = onClose, modifier = Modifier.size(32.dp)) {
                Icon(
                    imageVector = Icons.Default.Close,
                    contentDescription = "Close Private Shell",
                    modifier = Modifier.size(18.dp),
                )
            }
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Surface(
                shape = RoundedCornerShape(999.dp),
                color = shieldColor.copy(alpha = 0.14f),
                border = BorderStroke(1.dp, shieldColor.copy(alpha = 0.4f)),
            ) {
                Text(
                    text = if (ui.fingerprint.isNotBlank()) "E2EE ${ui.fingerprint}" else "E2EE",
                    fontSize = 10.sp,
                    fontFamily = FontFamily.Monospace,
                    fontWeight = FontWeight.SemiBold,
                    color = shieldColor,
                    maxLines = 1,
                    softWrap = false,
                    modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                )
            }
            if (ui.status != PrivateShellStatus.CONNECTED) {
                PrivateShellStatusPill(status = ui.status)
            }
            val procPrefix = ui.foregroundProcess?.let { "Running $it · " }.orEmpty()
            val sub = if (ui.shell.isNotBlank()) {
                "$procPrefix${ui.shell} · ${ui.cwd}"
            } else {
                "${ui.statusMessage} · Agent-blind · No history"
            }
            Text(
                text = sub,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                softWrap = false,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
        }
    }
}

@Composable
private fun HeaderFontChip(label: String, onClick: () -> Unit) {
    Surface(
        shape = RoundedCornerShape(6.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
        modifier = Modifier.clickable(onClick = onClick),
    ) {
        Text(
            text = label,
            fontSize = 11.sp,
            fontWeight = FontWeight.SemiBold,
            color = MaterialTheme.colorScheme.onSurface,
            maxLines = 1,
            softWrap = false,
            modifier = Modifier.padding(horizontal = 7.dp, vertical = 5.dp),
        )
    }
}

@Composable
private fun PrivateShellStatusPill(status: PrivateShellStatus) {
    val label = when (status) {
        PrivateShellStatus.CONNECTING -> "Connecting"
        PrivateShellStatus.RECONNECTING -> "Reconnecting"
        PrivateShellStatus.EXITED -> "Exited"
        PrivateShellStatus.ERROR -> "Error"
        PrivateShellStatus.DISCONNECTED -> "Disconnected"
        PrivateShellStatus.INSECURE_TRANSPORT -> "Insecure"
        PrivateShellStatus.CONNECTED -> "Connected"
    }
    val tint = when (status) {
        PrivateShellStatus.ERROR, PrivateShellStatus.INSECURE_TRANSPORT -> MaterialTheme.colorScheme.error
        PrivateShellStatus.RECONNECTING -> MaterialTheme.colorScheme.tertiary
        else -> MaterialTheme.colorScheme.secondary
    }
    Surface(
        shape = RoundedCornerShape(999.dp),
        color = tint.copy(alpha = 0.14f),
        border = BorderStroke(1.dp, tint.copy(alpha = 0.4f)),
    ) {
        Text(
            text = label,
            fontSize = 10.sp,
            fontWeight = FontWeight.SemiBold,
            color = tint,
            maxLines = 1,
            softWrap = false,
            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
        )
    }
}

@Composable
private fun PrivateShellStatusBanner(
    ui: PrivateShellUiState,
    onReconnect: () -> Unit,
) {
    val isError = ui.status == PrivateShellStatus.ERROR
    val container = if (isError) {
        MaterialTheme.colorScheme.errorContainer
    } else {
        MaterialTheme.colorScheme.surfaceVariant
    }
    val content = if (isError) {
        MaterialTheme.colorScheme.onErrorContainer
    } else {
        MaterialTheme.colorScheme.onSurfaceVariant
    }
    Surface(modifier = Modifier.fillMaxWidth(), color = container) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = ui.statusMessage,
                style = MaterialTheme.typography.labelSmall,
                color = content,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            TextButton(onClick = onReconnect) {
                Text(if (ui.status == PrivateShellStatus.RECONNECTING) "Retry now" else "Reconnect")
            }
        }
    }
}



