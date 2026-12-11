package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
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
import androidx.compose.material3.CircularProgressIndicator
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

internal fun ServerHandshakeEventInfo.isSelfUpdateSupported(): Boolean =
    supportsSelfUpdate || hasCapability("self_update")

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
    "windows" -> "redstart-server update"
    "macos" -> "redstart-server update"
    else -> "redstart-server update"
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
    isUpdatingServer: Boolean = false,
    serverUpdateNotice: String? = null,
    onTriggerSelfUpdate: (() -> Unit)? = null,
) {
    handshake ?: return
    when {
        handshake.isHardIncompatible() -> ServerIncompatibilityCard(
            handshake = handshake,
            onRetryConnect = onRetryConnect,
            onOpenHostSettings = onOpenHostSettings,
            isUpdatingServer = isUpdatingServer,
            serverUpdateNotice = serverUpdateNotice,
            onTriggerSelfUpdate = onTriggerSelfUpdate,
            modifier = modifier,
        )
        handshake.isSoftUpdateRecommended() && dismissedKey != handshake.compatibilityKey() ->
            ServerCompatibilityBanner(
                handshake = handshake,
                onDismiss = onDismissSoftBanner,
                suppressDialogs = suppressDialogs,
                isUpdatingServer = isUpdatingServer,
                serverUpdateNotice = serverUpdateNotice,
                onTriggerSelfUpdate = onTriggerSelfUpdate,
                modifier = modifier,
            )
    }
}

@Composable
private fun ServerCompatibilityBanner(
    handshake: ServerHandshakeEventInfo,
    onDismiss: () -> Unit,
    suppressDialogs: Boolean = false,
    isUpdatingServer: Boolean = false,
    serverUpdateNotice: String? = null,
    onTriggerSelfUpdate: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    var showDetails by remember { mutableStateOf(false) }
    LaunchedEffect(suppressDialogs) {
        if (suppressDialogs) showDetails = false
    }
    val summary = serverUpdateNotice ?: handshake.message ?: if (handshake.compatibility == ServerCompatibilityKind.CLIENT_UPDATE_RECOMMENDED) {
        "A newer Redstart app update is recommended for this host."
    } else {
        "Update redstart-server on this host for full compatibility."
    }
    val canSelfUpdate = handshake.compatibility == ServerCompatibilityKind.SERVER_UPDATE_RECOMMENDED &&
        handshake.isSelfUpdateSupported() &&
        onTriggerSelfUpdate != null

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
            if (canSelfUpdate) {
                TextButton(
                    onClick = { onTriggerSelfUpdate.invoke() },
                    enabled = !isUpdatingServer,
                ) {
                    Text(if (isUpdatingServer) "Updating…" else "Update")
                }
            } else {
                TextButton(onClick = { showDetails = true }) {
                    Text("Details")
                }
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
            isUpdatingServer = isUpdatingServer,
            serverUpdateNotice = serverUpdateNotice,
            onTriggerSelfUpdate = onTriggerSelfUpdate,
            onDismiss = { showDetails = false },
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ServerIncompatibilityCard(
    handshake: ServerHandshakeEventInfo,
    onRetryConnect: () -> Unit,
    onOpenHostSettings: () -> Unit,
    isUpdatingServer: Boolean = false,
    serverUpdateNotice: String? = null,
    onTriggerSelfUpdate: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val isServerTooOld = handshake.compatibility == ServerCompatibilityKind.SERVER_TOO_OLD
    val canSelfUpdate = isServerTooOld && handshake.isSelfUpdateSupported() && onTriggerSelfUpdate != null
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
            if (!serverUpdateNotice.isNullOrBlank()) {
                Text(
                    text = serverUpdateNotice,
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onErrorContainer,
                )
            }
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
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (canSelfUpdate) {
                    Button(
                        onClick = { onTriggerSelfUpdate.invoke() },
                        enabled = !isUpdatingServer,
                    ) {
                        if (isUpdatingServer) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(16.dp),
                                strokeWidth = 2.dp,
                            )
                        } else {
                            Icon(
                                imageVector = Icons.Rounded.SystemUpdate,
                                contentDescription = null,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                        Text(
                            text = if (isUpdatingServer) " Updating…" else " Update server",
                        )
                    }
                }
                Button(onClick = onRetryConnect, enabled = !isUpdatingServer) {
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
    isUpdatingServer: Boolean,
    serverUpdateNotice: String?,
    onTriggerSelfUpdate: (() -> Unit)?,
    onDismiss: () -> Unit,
) {
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    val isClientUpdate = handshake.compatibility == ServerCompatibilityKind.CLIENT_UPDATE_RECOMMENDED
    val canSelfUpdate = !isClientUpdate && handshake.isSelfUpdateSupported() && onTriggerSelfUpdate != null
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
                    text = serverUpdateNotice
                        ?: handshake.message
                        ?: "Updating keeps Redstart features in sync across devices.",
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
            if (canSelfUpdate) {
                TextButton(
                    onClick = { onTriggerSelfUpdate.invoke() },
                    enabled = !isUpdatingServer,
                ) {
                    Text(if (isUpdatingServer) "Updating…" else "Update server")
                }
            } else if (!isClientUpdate) {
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

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ServerSelfUpdateCard(
    handshake: ServerHandshakeEventInfo?,
    isUpdatingServer: Boolean,
    serverUpdateNotice: String?,
    onCheckForUpdate: () -> Unit,
    onTriggerSelfUpdate: () -> Unit,
    modifier: Modifier = Modifier,
    serverUpdateAvailable: Boolean = false,
) {
    val label = formatServerVersionLabel(handshake) ?: return
    val canSelfUpdate = handshake?.isSelfUpdateSupported() == true
    Surface(
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f),
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                text = "Connected Host Server",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.primary,
            )
            Text(
                text = label,
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (!serverUpdateNotice.isNullOrBlank()) {
                Text(
                    text = serverUpdateNotice,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurface,
                )
            }
            if (canSelfUpdate) {
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    OutlinedButton(onClick = onCheckForUpdate, enabled = !isUpdatingServer) {
                        Text("Check for update")
                    }
                    if (serverUpdateAvailable) {
                        Button(onClick = onTriggerSelfUpdate, enabled = !isUpdatingServer) {
                            Icon(
                                imageVector = Icons.Rounded.SystemUpdate,
                                contentDescription = null,
                                modifier = Modifier.size(16.dp),
                            )
                            Text(if (isUpdatingServer) " Updating…" else " Update server")
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun ConnectedHostVersionCard(
    handshake: ServerHandshakeEventInfo?,
    onManageInHosts: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val label = formatServerVersionLabel(handshake) ?: return
    Surface(
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f),
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(
                    text = "Connected Host Server",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                )
                Text(
                    text = label,
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            TextButton(onClick = onManageInHosts) { Text("Hosts & Updates") }
        }
    }
}
