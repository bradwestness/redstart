package cc.westness.redstart

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.LocalRedstartTokens
import kotlinx.coroutines.delay
import uniffi.redstart_core.coreFormatCliResumeCommand

internal fun shouldShowExternalCliBanner(
    state: RedstartUiState,
    dismissedSessionIds: Set<String>,
    unifiedSnapshot: FleetSessionsSnapshotUi? = null,
): Boolean {
    if (state.isHandsFreeMode || state.isGenerating) return false
    val sid = state.sessionId?.trim().orEmpty()
    if (sid.isEmpty() || sid in dismissedSessionIds) return false
    val localLive = state.sessionCatalogMeta[sid]?.liveState
    if (localLive != null) {
        return localLive == "live_external"
    }
    val activeAgent = state.activeAgentId?.trim().orEmpty()
    val unifiedMatch = unifiedSnapshot?.sessions?.firstOrNull { entry ->
        entry.isSelf &&
            entry.sessionId == sid &&
            (activeAgent.isEmpty() || entry.agentId.isBlank() || entry.agentId.equals(activeAgent, ignoreCase = true))
    }
    return unifiedMatch?.liveState == "live_external"
}

internal fun formatExternalCliResumeCommand(agentId: String?, sessionId: String?): String? {
    val aid = agentId?.trim().orEmpty()
    val sid = sessionId?.trim().orEmpty()
    if (aid.isEmpty() || sid.isEmpty()) return null
    return coreFormatCliResumeCommand(aid, sid)
}

@Composable
internal fun ExternalCliOwnershipBannerHost(
    state: RedstartUiState,
    vm: RedstartViewModel,
    unifiedSnapshot: FleetSessionsSnapshotUi? = null,
) {
    var dismissedIds by rememberSaveable { mutableStateOf(emptyList<String>()) }
    if (!shouldShowExternalCliBanner(state, dismissedIds.toSet(), unifiedSnapshot)) return
    val sid = state.sessionId ?: return
    val resumeCmd = remember(state.activeAgentId, sid) {
        formatExternalCliResumeCommand(state.activeAgentId, sid)
    }
    val context = LocalContext.current
    var justCopied by remember(sid) { mutableStateOf(false) }

    LaunchedEffect(justCopied) {
        if (justCopied) {
            delay(1600)
            justCopied = false
        }
    }

    val tokens = LocalRedstartTokens.current
    Surface(
        color = tokens.warnText.copy(alpha = 0.12f),
        shape = RoundedCornerShape(10.dp),
        border = BorderStroke(1.dp, tokens.warnText.copy(alpha = 0.36f)),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.Top,
            ) {
                Icon(
                    imageVector = Icons.Default.Terminal,
                    contentDescription = null,
                    tint = tokens.warnText,
                    modifier = Modifier.padding(top = 2.dp).size(16.dp),
                )
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Text(
                        text = "Open in local terminal",
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = FontWeight.SemiBold,
                        color = tokens.warnText,
                    )
                    Text(
                        text = "Replying here creates a separate Redstart copy that your open terminal won't see. Refresh to follow read-only, or resume in your terminal afterward.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                }
                IconButton(
                    onClick = { if (sid !in dismissedIds) dismissedIds = dismissedIds + sid },
                    modifier = Modifier.size(28.dp),
                ) {
                    Icon(
                        imageVector = Icons.Default.Close,
                        contentDescription = "Dismiss external terminal notice",
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
            ExternalCliBannerActions(
                resumeCmd = resumeCmd,
                justCopied = justCopied,
                onRefresh = { vm.refreshCurrentSession() },
                onCopyResume = { cmd ->
                    val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                    cm?.setPrimaryClip(ClipData.newPlainText("CLI resume command", cmd))
                    justCopied = true
                },
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ExternalCliBannerActions(
    resumeCmd: String?,
    justCopied: Boolean,
    onRefresh: () -> Unit,
    onCopyResume: (String) -> Unit,
) {
    val buttonColors = ButtonDefaults.outlinedButtonColors(
        containerColor = MaterialTheme.colorScheme.surface,
        contentColor = MaterialTheme.colorScheme.onSurface,
    )
    val buttonBorder = BorderStroke(1.dp, MaterialTheme.colorScheme.outline)
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        OutlinedButton(
            onClick = onRefresh,
            colors = buttonColors,
            border = buttonBorder,
            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
        ) {
            Icon(
                imageVector = Icons.Default.Refresh,
                contentDescription = null,
                modifier = Modifier.size(14.dp),
            )
            Text(
                text = "Refresh",
                style = MaterialTheme.typography.labelSmall,
                maxLines = 1,
                modifier = Modifier.padding(start = 5.dp),
            )
        }
        if (resumeCmd != null) {
            OutlinedButton(
                onClick = { onCopyResume(resumeCmd) },
                colors = buttonColors,
                border = buttonBorder,
                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
            ) {
                Icon(
                    imageVector = if (justCopied) Icons.Default.Check else Icons.Default.ContentCopy,
                    contentDescription = null,
                    modifier = Modifier.size(14.dp),
                )
                Text(
                    text = if (justCopied) "Copied" else "Copy resume cmd",
                    style = MaterialTheme.typography.labelSmall,
                    maxLines = 1,
                    modifier = Modifier.padding(start = 5.dp),
                )
            }
        }
    }
}
