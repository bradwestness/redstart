package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.filled.NotificationsActive
import androidx.compose.material.icons.filled.Sync
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.redstart_core.CorePtyTabSummary

private val STATUS_WORKING_DARK = Color(0xFF60A5FA)
private val STATUS_WORKING_LIGHT = Color(0xFF2563EB)
private val STATUS_ATTENTION_DARK = Color(0xFFF59E0B)
private val STATUS_ATTENTION_LIGHT = Color(0xFFD97706)
private val STATUS_ERROR_DARK = Color(0xFFF87171)
private val STATUS_ERROR_LIGHT = Color(0xFFDC2626)

internal fun programStatusIcon(status: String?): ImageVector = when (status?.lowercase()) {
    "working" -> Icons.Default.Sync
    "needs_input" -> Icons.Default.NotificationsActive
    "done" -> Icons.Default.CheckCircle
    "error" -> Icons.Default.ErrorOutline
    else -> Icons.Default.Terminal
}

@Composable
internal fun programStatusTint(status: String?, darkTheme: Boolean): Color =
    when (status?.lowercase()) {
        "working" -> if (darkTheme) STATUS_WORKING_DARK else STATUS_WORKING_LIGHT
        "needs_input" -> if (darkTheme) STATUS_ATTENTION_DARK else STATUS_ATTENTION_LIGHT
        "done" -> if (darkTheme) SHIELD_GREEN_DARK else SHIELD_GREEN_LIGHT
        "error" -> if (darkTheme) STATUS_ERROR_DARK else STATUS_ERROR_LIGHT
        else -> MaterialTheme.colorScheme.onSurfaceVariant
    }

@Composable
internal fun PrivateShellProgramStatusPill(
    status: String?,
    detail: String?,
    darkTheme: Boolean,
) {
    val label = formatProgramStatusLabel(status, detail) ?: return
    val tint = programStatusTint(status, darkTheme)
    Surface(
        shape = RoundedCornerShape(999.dp),
        color = tint.copy(alpha = 0.14f),
        border = BorderStroke(1.dp, tint.copy(alpha = 0.45f)),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Icon(
                imageVector = programStatusIcon(status),
                contentDescription = null,
                tint = tint,
                modifier = Modifier.size(12.dp),
            )
            Text(
                text = label,
                fontSize = 10.sp,
                fontWeight = FontWeight.SemiBold,
                color = tint,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.widthIn(max = 180.dp),
            )
        }
    }
}

@Composable
internal fun PrivateShellTabBar(
    tabs: List<CorePtyTabSummary>,
    activeSessionId: String?,
    darkTheme: Boolean,
    onSelectTab: (String) -> Unit,
    onNewTab: () -> Unit,
    onRenameTab: (CorePtyTabSummary) -> Unit,
    onCloseTab: (String) -> Unit,
) {
    LazyRow(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
        contentPadding = PaddingValues(horizontal = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        items(tabs, key = { it.sessionId }) { tab ->
            val isActive = tab.sessionId == activeSessionId
            PrivateShellTabChip(
                tab = tab,
                isActive = isActive,
                darkTheme = darkTheme,
                onSelect = { onSelectTab(tab.sessionId) },
                onRename = { onRenameTab(tab) },
                onClose = { onCloseTab(tab.sessionId) },
            )
        }
        item(key = "__new_pty_tab__") {
            Surface(
                shape = RoundedCornerShape(8.dp),
                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                modifier = Modifier.clickable(onClick = onNewTab),
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 9.dp, vertical = 5.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(3.dp),
                ) {
                    Icon(
                        imageVector = Icons.Default.Add,
                        contentDescription = "New shell tab",
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(14.dp),
                    )
                    Text(
                        text = "New",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }
}

@Composable
private fun PrivateShellTabChip(
    tab: CorePtyTabSummary,
    isActive: Boolean,
    darkTheme: Boolean,
    onSelect: () -> Unit,
    onRename: () -> Unit,
    onClose: () -> Unit,
) {
    val borderColor = if (isActive) {
        MaterialTheme.colorScheme.primary
    } else {
        MaterialTheme.colorScheme.outlineVariant
    }
    val containerColor = if (isActive) {
        MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.35f)
    } else {
        MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f)
    }
    val statusTint = programStatusTint(tab.programStatus, darkTheme)
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = containerColor,
        border = BorderStroke(if (isActive) 1.2.dp else 1.dp, borderColor),
    ) {
        Row(
            modifier = Modifier
                .clickable(onClick = onSelect)
                .padding(start = 8.dp, end = 2.dp, top = 2.dp, bottom = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Icon(
                imageVector = programStatusIcon(tab.programStatus),
                contentDescription = null,
                tint = statusTint,
                modifier = Modifier.size(13.dp),
            )
            Text(
                text = tab.label,
                style = MaterialTheme.typography.labelSmall,
                fontWeight = if (isActive) FontWeight.SemiBold else FontWeight.Normal,
                color = if (isActive) {
                    MaterialTheme.colorScheme.onSurface
                } else {
                    MaterialTheme.colorScheme.onSurfaceVariant
                },
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.widthIn(max = 120.dp),
            )
            IconButton(onClick = onRename, modifier = Modifier.size(22.dp)) {
                Icon(
                    imageVector = Icons.Default.Edit,
                    contentDescription = "Rename ${tab.label}",
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(12.dp),
                )
            }
            IconButton(onClick = onClose, modifier = Modifier.size(22.dp)) {
                Icon(
                    imageVector = Icons.Default.Close,
                    contentDescription = "Close ${tab.label}",
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(12.dp),
                )
            }
        }
    }
}

@Composable
internal fun PrivateShellRenameTabDialog(
    initialLabel: String,
    onDismiss: () -> Unit,
    onConfirm: (String) -> Unit,
) {
    var text by remember(initialLabel) { mutableStateOf(initialLabel) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Rename shell tab") },
        text = {
            OutlinedTextField(
                value = text,
                onValueChange = { text = it.take(48) },
                singleLine = true,
                label = { Text("Tab label") },
            )
        },
        confirmButton = {
            TextButton(
                onClick = { onConfirm(text.trim()) },
                enabled = text.trim().isNotEmpty(),
            ) {
                Text("Save")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
}

@Composable
internal fun PrivateShellCloseConfirmDialog(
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
internal fun PrivateShellStatusPill(status: PrivateShellStatus) {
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
internal fun PrivateShellStatusBanner(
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
