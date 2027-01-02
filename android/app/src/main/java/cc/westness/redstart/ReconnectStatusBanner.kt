package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

internal const val RECONNECT_BANNER_GRACE_MS = 6_000L

internal fun isImmediateReconnectFailureStatus(connectionState: String): Boolean =
    connectionState == "Connection failed"

internal fun shouldShowReconnectCandidate(
    state: RedstartUiState,
    showTailscaleCard: Boolean,
): Boolean = !state.isConnected &&
    state.url.isNotBlank() &&
    !state.showConnectionEditor &&
    !showTailscaleCard &&
    state.serverHandshake?.isHardIncompatible() != true

/**
 * Subtle floating reconnect pill overlaid above the timeline (zero layout shift) that suppresses
 * transient cellular/tab-wake flashes for a single monotonic [graceMs] window (matching Web UI
 * and iOS) before surfacing a compact manual "Reconnect" action, while still surfacing terminal
 * non-retry `"Connection failed"` errors immediately.
 */
@Composable
internal fun ReconnectStatusBanner(
    visibleCandidate: Boolean,
    connectionState: String,
    onReconnect: () -> Unit,
    modifier: Modifier = Modifier,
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
    val isInFlight = connectionState.startsWith("Connecting") ||
        connectionState.startsWith("Reconnecting") ||
        connectionState.startsWith("Resuming")
    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh.copy(alpha = 0.94f),
        shape = RoundedCornerShape(999.dp),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        shadowElevation = 4.dp,
        tonalElevation = 4.dp,
        modifier = modifier.widthIn(max = 360.dp),
    ) {
        Row(
            modifier = Modifier.padding(start = 12.dp, end = 6.dp, top = 2.dp, bottom = 2.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (isInFlight) {
                CircularProgressIndicator(
                    modifier = Modifier.size(12.dp),
                    strokeWidth = 1.75.dp,
                    color = MaterialTheme.colorScheme.tertiary,
                )
            } else {
                Box(
                    modifier = Modifier
                        .size(7.dp)
                        .clip(CircleShape)
                        .background(MaterialTheme.colorScheme.tertiary),
                )
            }
            Text(
                text = connectionState,
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
            TextButton(
                onClick = onReconnect,
                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 2.dp),
                modifier = Modifier.heightIn(min = 30.dp),
            ) {
                Text("Reconnect", style = MaterialTheme.typography.labelMedium)
            }
        }
    }
}
