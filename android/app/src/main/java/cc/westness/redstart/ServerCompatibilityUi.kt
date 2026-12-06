package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.SystemUpdate
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import uniffi.redstart_core.ServerCompatibilityKind
import uniffi.redstart_core.ServerHandshakeEventInfo

internal fun ServerHandshakeEventInfo.isHardIncompatible(): Boolean =
    compatibility == ServerCompatibilityKind.SERVER_TOO_OLD ||
        compatibility == ServerCompatibilityKind.CLIENT_TOO_OLD

internal fun RedstartUiState.isHardIncompatibleHost(): Boolean =
    serverHandshake?.isHardIncompatible() == true

internal fun ServerHandshakeEventInfo.isSoftUpdateRecommended(): Boolean =
    compatibility == ServerCompatibilityKind.SERVER_UPDATE_RECOMMENDED ||
        compatibility == ServerCompatibilityKind.CLIENT_UPDATE_RECOMMENDED

internal fun ServerHandshakeEventInfo.hasCapability(capability: String): Boolean =
    capabilities.any { it == capability }

internal fun ServerHandshakeEventInfo.compatibilityKey(): String =
    "${serverVersion.orEmpty()}:$serverApiVersion:$minClientApiVersion:$compatibility"

internal fun formatServerVersionLabel(handshake: ServerHandshakeEventInfo?): String? {
    handshake ?: return null
    if (handshake.legacyUnversioned) return "Legacy server (pre-API v1)"
    val ver = handshake.serverVersion?.let { "v$it" } ?: "API v${handshake.serverApiVersion}"
    val osPart = handshake.hostOs?.let { " · $it" }.orEmpty()
    return "$ver (API v${handshake.serverApiVersion}$osPart)"
}

internal fun serverUpdateCommandForHostOs(hostOs: String?): String = when (hostOs?.lowercase()) {
    "windows" -> "cargo install --git https://github.com/bradwestness/redstart redstart-server --force"
    "macos" -> "cargo install --git https://github.com/bradwestness/redstart redstart-server --force && launchctl kickstart -k gui/$(id -u)/cc.westness.redstart"
    else -> "cargo install --git https://github.com/bradwestness/redstart redstart-server --force && systemctl --user restart redstart-server.service"
}

/**
 * Renders either the non-dismissible hard-incompatibility recovery card or the dismissible
 * soft update notice banner based on the active host's negotiated handshake.
 */
@Composable
internal fun ServerCompatibilityNotice(
    handshake: ServerHandshakeEventInfo?,
    dismissedKey: String?,
    onDismissSoftBanner: () -> Unit,
    onRetryConnect: () -> Unit,
    onOpenHostSettings: () -> Unit,
    modifier: Modifier = Modifier,
    suppressDialogs: Boolean = false,
) {
    handshake ?: return
    when {
        handshake.isHardIncompatible() -> ServerIncompatibilityCard(
            handshake = handshake,
            onRetryConnect = onRetryConnect,
            onOpenHostSettings = onOpenHostSettings,
            modifier = modifier,
        )
        handshake.isSoftUpdateRecommended() && dismissedKey != handshake.compatibilityKey() ->
            ServerCompatibilityBanner(
                handshake = handshake,
                onDismiss = onDismissSoftBanner,
                suppressDialogs = suppressDialogs,
                modifier = modifier,
            )
    }
}

@Composable
private fun ServerCompatibilityBanner(
    handshake: ServerHandshakeEventInfo,
    onDismiss: () -> Unit,
    suppressDialogs: Boolean = false,
    modifier: Modifier = Modifier,
) {
    var showDetails by remember { mutableStateOf(false) }
    LaunchedEffect(suppressDialogs) {
        if (suppressDialogs) showDetails = false
    }
    val summary = handshake.message ?: if (handshake.compatibility == ServerCompatibilityKind.CLIENT_UPDATE_RECOMMENDED) {
        "A newer Redstart app update is recommended for this host."
    } else {
        "Update redstart-server on this host for full compatibility."
    }

    Surface(
        color = MaterialTheme.colorScheme.secondaryContainer,
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = 12.dp, end = 4.dp, top = 6.dp, bottom = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = Icons.Rounded.SystemUpdate,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSecondaryContainer,
                modifier = Modifier.size(18.dp),
            )
            Text(
                text = summary,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSecondaryContainer,
                modifier = Modifier.weight(1f),
            )
            TextButton(onClick = { showDetails = true }) {
                Text("Details")
            }
            IconButton(onClick = onDismiss) {
                Icon(
                    imageVector = Icons.Default.Close,
                    contentDescription = "Dismiss version notice",
                    tint = MaterialTheme.colorScheme.onSecondaryContainer,
                )
            }
        }
    }

    if (showDetails && !suppressDialogs) {
        ServerUpdateHelpDialog(
            handshake = handshake,
            onDismiss = { showDetails = false },
        )
    }
}

@Composable
private fun ServerIncompatibilityCard(
    handshake: ServerHandshakeEventInfo,
    onRetryConnect: () -> Unit,
    onOpenHostSettings: () -> Unit,
    modifier: Modifier = Modifier,
) {
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val isServerTooOld = handshake.compatibility == ServerCompatibilityKind.SERVER_TOO_OLD
    val title = if (isServerTooOld) "Host server update required" else "Redstart app update required"
    val body = handshake.message ?: if (isServerTooOld) {
        "This host's redstart-server is too old for this version of Redstart."
    } else {
        "This host requires a newer version of the Redstart app."
    }
    val updateCmd = remember(handshake.hostOs) { serverUpdateCommandForHostOs(handshake.hostOs) }

    Surface(
        color = MaterialTheme.colorScheme.errorContainer,
        shape = MaterialTheme.shapes.medium,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.55f)),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Rounded.WarningAmber,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onErrorContainer,
                )
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleSmall,
                    color = MaterialTheme.colorScheme.onErrorContainer,
                )
            }
            Text(
                text = body,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onErrorContainer,
            )
            if (isServerTooOld) {
                Surface(
                    color = MaterialTheme.colorScheme.surface.copy(alpha = 0.7f),
                    shape = MaterialTheme.shapes.small,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 10.dp, vertical = 8.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = updateCmd,
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = MaterialTheme.colorScheme.onSurface,
                            modifier = Modifier.weight(1f),
                        )
                        IconButton(onClick = { clipboard.setText(AnnotatedString(updateCmd)) }) {
                            Icon(
                                imageVector = Icons.Rounded.ContentCopy,
                                contentDescription = "Copy update command",
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(onClick = onRetryConnect) {
                    Text("Retry")
                }
                OutlinedButton(onClick = onOpenHostSettings) {
                    Text("Switch host")
                }
            }
        }
    }
}

@Composable
private fun ServerUpdateHelpDialog(
    handshake: ServerHandshakeEventInfo,
    onDismiss: () -> Unit,
) {
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val isClientUpdate = handshake.compatibility == ServerCompatibilityKind.CLIENT_UPDATE_RECOMMENDED
    val updateCmd = remember(handshake.hostOs) { serverUpdateCommandForHostOs(handshake.hostOs) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = {
            Text(if (isClientUpdate) "App update available" else "Host server update")
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                formatServerVersionLabel(handshake)?.let { label ->
                    Text(
                        text = "Host: $label",
                        style = MaterialTheme.typography.labelMedium,
                    )
                }
                Text(
                    text = handshake.message ?: "Updating keeps Redstart features in sync across devices.",
                    style = MaterialTheme.typography.bodySmall,
                )
                if (!isClientUpdate) {
                    Text(
                        text = updateCmd,
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    )
                }
            }
        },
        confirmButton = {
            if (!isClientUpdate) {
                TextButton(
                    onClick = {
                        clipboard.setText(AnnotatedString(updateCmd))
                        onDismiss()
                    },
                ) {
                    Text("Copy command")
                }
            } else {
                TextButton(onClick = onDismiss) {
                    Text("OK")
                }
            }
        },
        dismissButton = {
            if (!isClientUpdate) {
                TextButton(onClick = onDismiss) {
                    Text("Close")
                }
            }
        },
    )
}
