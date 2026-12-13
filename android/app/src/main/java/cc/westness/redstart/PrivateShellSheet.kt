package cc.westness.redstart

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.view.WindowManager
import android.widget.EditText
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Keyboard
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.Button
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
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
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import androidx.compose.ui.window.SecureFlagPolicy

private val SHIELD_GREEN_DARK = Color(0xFF34D399)
private val SHIELD_GREEN_LIGHT = Color(0xFF059669)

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

    DisposableEffect(controller) {
        controller.connect()
        onDispose { controller.disconnect() }
    }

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
                    onZoomOut = { fontSizeSp = (fontSizeSp - 1.5f).coerceAtLeast(8.5f) },
                    onZoomIn = { fontSizeSp = (fontSizeSp + 1.5f).coerceAtMost(20f) },
                    onReconnect = { controller.connect() },
                    onShowKeyboard = { showPrivateShellKeyboard(imeEditText) },
                    onClose = {
                        controller.disconnect()
                        onDismiss()
                    },
                )
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                if (
                    ui.status == PrivateShellStatus.EXITED ||
                    ui.status == PrivateShellStatus.ERROR ||
                    ui.status == PrivateShellStatus.DISCONNECTED
                ) {
                    PrivateShellStatusBanner(
                        ui = ui,
                        onReconnect = { controller.connect() },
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
    }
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
    onZoomOut: () -> Unit,
    onZoomIn: () -> Unit,
    onReconnect: () -> Unit,
    onShowKeyboard: () -> Unit,
    onClose: () -> Unit,
) {
    val shieldColor = if (darkTheme) SHIELD_GREEN_DARK else SHIELD_GREEN_LIGHT
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(
            imageVector = Icons.Default.Lock,
            contentDescription = "End-to-end encrypted",
            tint = shieldColor,
            modifier = Modifier.size(18.dp),
        )
        Column(modifier = Modifier.weight(1f)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = "Private Shell",
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                )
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
                        modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                    )
                }
                if (ui.status != PrivateShellStatus.CONNECTED) {
                    PrivateShellStatusPill(status = ui.status)
                }
            }
            val sub = if (ui.shell.isNotBlank()) {
                "${ui.shell} · ${ui.cwd} · Agent-blind"
            } else {
                "${ui.statusMessage} · Agent-blind · No history"
            }
            Text(
                text = sub,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        TextButton(onClick = onZoomOut) { Text("A-", fontSize = 12.sp) }
        TextButton(onClick = onZoomIn) { Text("A+", fontSize = 12.sp) }
        IconButton(onClick = onShowKeyboard, modifier = Modifier.size(34.dp)) {
            Icon(Icons.Default.Keyboard, contentDescription = "Show keyboard", modifier = Modifier.size(18.dp))
        }
        IconButton(onClick = onReconnect, modifier = Modifier.size(34.dp)) {
            Icon(Icons.Default.Refresh, contentDescription = "Reconnect", modifier = Modifier.size(18.dp))
        }
        IconButton(onClick = onClose, modifier = Modifier.size(34.dp)) {
            Icon(Icons.Default.Close, contentDescription = "Close Private Shell", modifier = Modifier.size(18.dp))
        }
    }
}

@Composable
private fun PrivateShellStatusPill(status: PrivateShellStatus) {
    val label = when (status) {
        PrivateShellStatus.CONNECTING -> "Connecting"
        PrivateShellStatus.EXITED -> "Exited"
        PrivateShellStatus.ERROR -> "Error"
        PrivateShellStatus.DISCONNECTED -> "Disconnected"
        PrivateShellStatus.INSECURE_TRANSPORT -> "Insecure"
        PrivateShellStatus.CONNECTED -> "Connected"
    }
    val tint = if (status == PrivateShellStatus.ERROR || status == PrivateShellStatus.INSECURE_TRANSPORT) {
        MaterialTheme.colorScheme.error
    } else {
        MaterialTheme.colorScheme.secondary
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
            TextButton(onClick = onReconnect) { Text("Reconnect") }
        }
    }
}

@Composable
private fun PrivateShellSuggestionBar(
    suggestion: PendingSuggestedTerminalCommand,
    actionsEnabled: Boolean,
    onInsert: () -> Unit,
    onRun: () -> Unit,
    onDismiss: () -> Unit,
) {
    Surface(
        modifier = Modifier.fillMaxWidth(),
        color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.35f),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                text = suggestion.reason?.takeIf { it.isNotBlank() }
                    ?: "Suggested command (review carefully — never auto-executed)",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.primary,
                fontWeight = FontWeight.SemiBold,
            )
            Surface(
                shape = RoundedCornerShape(6.dp),
                color = MaterialTheme.colorScheme.surface,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text(
                    text = suggestion.command,
                    fontFamily = FontFamily.Monospace,
                    fontSize = 12.sp,
                    modifier = Modifier.padding(8.dp),
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.End,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                TextButton(onClick = onDismiss) { Text("Dismiss") }
                OutlinedButton(onClick = onInsert, enabled = actionsEnabled) { Text("Insert") }
                Spacer(modifier = Modifier.size(6.dp))
                Button(onClick = onRun, enabled = actionsEnabled) { Text("Run") }
            }
        }
    }
}

@Composable
private fun PrivateShellInsecureCard(
    modifier: Modifier,
    darkTheme: Boolean,
) {
    val shieldColor = if (darkTheme) SHIELD_GREEN_DARK else SHIELD_GREEN_LIGHT
    Box(
        modifier = modifier.padding(24.dp),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = RoundedCornerShape(14.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        ) {
            Column(
                modifier = Modifier.padding(20.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(Icons.Default.Lock, contentDescription = null, tint = shieldColor, modifier = Modifier.size(32.dp))
                Text(
                    text = "Encrypted Transport Required",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = "Private Shell requires wss:// (Tailscale HTTPS) or local loopback so interactive terminal sessions cannot be intercepted on plaintext LAN.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Surface(
                    shape = RoundedCornerShape(8.dp),
                    color = MaterialTheme.colorScheme.surface,
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = "tailscale serve --bg https / http://127.0.0.1:9123",
                        fontFamily = FontFamily.Monospace,
                        fontSize = 11.sp,
                        modifier = Modifier.padding(10.dp),
                    )
                }
            }
        }
    }
}


