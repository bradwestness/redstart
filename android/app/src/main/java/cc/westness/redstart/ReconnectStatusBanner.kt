package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

internal const val RECONNECT_BANNER_GRACE_MS = 2_500L

internal fun isImmediateReconnectFailureStatus(connectionState: String): Boolean =
    connectionState == "Connection failed"

/**
 * Calm reconnect status banner that suppresses transient connecting/reconnecting/disconnected
 * flashes for a single monotonic [graceMs] window (matching Web UI) before surfacing a manual
 * "Reconnect" action, while still surfacing terminal non-retry `"Connection failed"` errors
 * immediately.
 */
@Composable
internal fun ReconnectStatusBanner(
    visibleCandidate: Boolean,
    connectionState: String,
    onReconnect: () -> Unit,
    graceMs: Long = RECONNECT_BANNER_GRACE_MS,
) {
    val showImmediately = isImmediateReconnectFailureStatus(connectionState)
    var bannerShown by remember(visibleCandidate) { mutableStateOf(showImmediately) }
    LaunchedEffect(visibleCandidate, showImmediately) {
        if (visibleCandidate && showImmediately) {
            bannerShown = true
        }
    }
    LaunchedEffect(visibleCandidate, graceMs) {
        if (visibleCandidate && !bannerShown) {
            delay(graceMs)
            bannerShown = true
        }
    }
    if (!visibleCandidate || (!bannerShown && !showImmediately)) return
    Surface(
        color = MaterialTheme.colorScheme.surfaceVariant,
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = connectionState,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.weight(1f),
            )
            TextButton(onClick = onReconnect) { Text("Reconnect") }
        }
    }
}
