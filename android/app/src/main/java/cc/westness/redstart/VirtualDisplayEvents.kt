package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.DesktopWindows
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import uniffi.redstart_core.CoreRawNotification

data class PendingVirtualDisplayTakeoverUi(
    val displayId: String,
    val title: String,
    val body: String,
)

internal fun applyVirtualDisplayTakeoverToState(
    current: RedstartUiState,
    ev: CoreRawNotification.VirtualDisplayTakeover,
): RedstartUiState = current.copy(
    pendingVirtualDisplayTakeover = PendingVirtualDisplayTakeoverUi(
        displayId = ev.displayId,
        title = ev.title.ifBlank { "Virtual Browser Needs You" },
        body = ev.body,
    ),
    vdisplayChangedSeq = current.vdisplayChangedSeq + 1L,
    hapticEventSeq = current.hapticEventSeq + 1,
)

internal fun applyVirtualDisplayChangedToState(
    current: RedstartUiState,
): RedstartUiState = current.copy(
    vdisplayChangedSeq = current.vdisplayChangedSeq + 1L,
)

@Composable
internal fun VirtualDisplayTakeoverBannerHost(
    state: RedstartUiState,
    vm: RedstartViewModel,
    onOpenVirtualBrowser: (String?) -> Unit,
) {
    if (state.isHandsFreeMode) return
    val req = state.pendingVirtualDisplayTakeover ?: return
    VirtualDisplayTakeoverBannerCard(
        request = req,
        onTakeOver = {
            vm.dismissVirtualDisplayTakeover()
            onOpenVirtualBrowser(req.displayId)
        },
        onDismiss = vm::dismissVirtualDisplayTakeover,
    )
}

@Composable
private fun VirtualDisplayTakeoverBannerCard(
    request: PendingVirtualDisplayTakeoverUi,
    onTakeOver: () -> Unit,
    onDismiss: () -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.primaryContainer,
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary),
        modifier = Modifier.fillMaxWidth().clickable(onClick = onTakeOver),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = Icons.Default.DesktopWindows,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onPrimaryContainer,
                modifier = Modifier.size(18.dp),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = request.title,
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onPrimaryContainer,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (request.body.isNotBlank()) {
                    Text(
                        text = request.body,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onPrimaryContainer.copy(alpha = 0.9f),
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            TextButton(onClick = onTakeOver) { Text("Take Over") }
            IconButton(onClick = onDismiss, modifier = Modifier.size(28.dp)) {
                Icon(
                    imageVector = Icons.Default.Close,
                    contentDescription = "Dismiss takeover notification",
                    tint = MaterialTheme.colorScheme.onPrimaryContainer,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
    }
}
