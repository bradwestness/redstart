package cc.westness.redstart

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import uniffi.redstart_core.SessionInfo

/** ACP v2-aligned session topology and live ownership metadata returned by `GET /api/sessions`. */
data class SessionCatalogMetaUi(
    val updatedAt: Long = 0L,
    val sessionRole: String? = null,
    val parentSessionId: String? = null,
    val liveState: String? = null,
    val messageCount: Long? = null,
    val revisionCount: Int? = null,
)

private val LiveIndicatorGreen = Color(0xFF22C55E)

internal fun parseSessionCatalogMeta(row: JSONObject): SessionCatalogMetaUi {
    fun optStr(key: String): String? =
        if (row.isNull(key)) null else row.optString(key).trim().takeIf { it.isNotEmpty() }

    val updatedAt = row.optLong("updated_at", 0L).coerceAtLeast(0L)
    val messageCount = if (row.isNull("message_count")) null else row.optLong("message_count", -1L).takeIf { it > 0L }
    val revisionCount = if (row.isNull("revision_count")) null else row.optInt("revision_count", -1).takeIf { it > 0 }
    return SessionCatalogMetaUi(
        updatedAt = updatedAt,
        sessionRole = optStr("session_role"),
        parentSessionId = optStr("parent_session_id"),
        liveState = optStr("live_state"),
        messageCount = messageCount,
        revisionCount = revisionCount,
    )
}

internal fun formatRelativeSessionAge(
    updatedAtSecs: Long,
    nowMs: Long = System.currentTimeMillis(),
): String {
    if (updatedAtSecs <= 0L) return ""
    val ms = if (updatedAtSecs > 1_000_000_000_000L) updatedAtSecs else updatedAtSecs * 1000L
    val diffSecs = ((nowMs - ms) / 1000L).coerceAtLeast(0L)
    return when {
        diffSecs < 60L -> "just now"
        diffSecs < 3600L -> "${diffSecs / 60L}m ago"
        diffSecs < 86_400L -> "${diffSecs / 3600L}h ago"
        diffSecs < 86_400L * 30L -> "${diffSecs / 86_400L}d ago"
        diffSecs < 86_400L * 365L -> "${diffSecs / (86_400L * 30L)}mo ago"
        else -> "${diffSecs / (86_400L * 365L)}y ago"
    }
}

internal fun formatSessionSubmetaTokens(
    meta: SessionCatalogMetaUi?,
    nowMs: Long = System.currentTimeMillis(),
): List<String> {
    if (meta == null) return emptyList()
    return buildList {
        val age = formatRelativeSessionAge(meta.updatedAt, nowMs)
        if (age.isNotEmpty()) add(age)
        val revCount = meta.revisionCount
        if (revCount != null && revCount > 0) {
            add("$revCount rev")
        } else if (meta.sessionRole == "fork") {
            add("fork")
        }
        val msgCount = meta.messageCount
        if (msgCount != null && msgCount > 0L) {
            add("$msgCount msgs")
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun SessionDrawerRow(
    session: SessionInfo,
    isSelected: Boolean,
    isPinned: Boolean,
    isAwaitingAttention: Boolean,
    activeTurn: ActiveTurnUi?,
    catalogMeta: SessionCatalogMetaUi?,
    snippet: String?,
    worktrees: List<WorktreeInfoUi>,
    onSelect: () -> Unit,
    onLongPress: () -> Unit,
    onOpenActions: () -> Unit,
    onCleanupWorktree: (WorktreeInfoUi) -> Unit,
) {
    val submetaText = remember(catalogMeta) {
        formatSessionSubmetaTokens(catalogMeta).joinToString(" · ")
    }
    Surface(
        shape = RoundedCornerShape(6.dp),
        color = if (isSelected) {
            MaterialTheme.colorScheme.secondaryContainer
        } else {
            Color.Transparent
        },
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 10.dp, vertical = 2.dp)
            .clip(RoundedCornerShape(6.dp))
            .combinedClickable(onClick = onSelect, onLongClick = onLongPress),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = 16.dp, end = 6.dp, top = 8.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (isPinned) {
                Icon(
                    imageVector = Icons.Default.PushPin,
                    contentDescription = "Pinned",
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(14.dp),
                )
            }
            if (isAwaitingAttention && !isSelected) {
                Surface(
                    shape = CircleShape,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(8.dp),
                ) {}
            }
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = session.title?.takeIf { it.isNotBlank() }
                        ?: if (isSelected) "New session" else session.id.take(12),
                    style = MaterialTheme.typography.labelLarge,
                    color = if (isSelected) {
                        MaterialTheme.colorScheme.onSecondaryContainer
                    } else {
                        MaterialTheme.colorScheme.onSurfaceVariant
                    },
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                SessionCwdBadgeRow(cwd = session.cwd, isSelected = isSelected)
                if (submetaText.isNotEmpty()) {
                    Text(
                        text = submetaText,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.7f),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                val sessionWt = remember(worktrees, session.cwd) {
                    WorktreeLogic.findWorktreeForCwd(worktrees, session.cwd)
                }
                if (sessionWt != null) {
                    WorktreeSessionBadgeRow(sessionWt) { onCleanupWorktree(sessionWt) }
                }
                SessionDrawerLiveStatusRow(activeTurn = activeTurn, liveState = catalogMeta?.liveState)
                if (snippet != null) {
                    Text(
                        text = snippet,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.75f),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            IconButton(
                onClick = onOpenActions,
                modifier = Modifier.size(30.dp),
            ) {
                Icon(
                    imageVector = Icons.Default.MoreVert,
                    contentDescription = "Session options",
                    tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.7f),
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}

@Composable
private fun SessionDrawerLiveStatusRow(
    activeTurn: ActiveTurnUi?,
    liveState: String?,
) {
    val label: String
    val tint: Color
    when {
        activeTurn != null -> {
            label = activeTurn.label.ifBlank { "Working…" }
            tint = MaterialTheme.colorScheme.primary
        }
        liveState == "live_external" -> {
            label = "Live · CLI"
            tint = LiveIndicatorGreen
        }
        liveState == "live_local" -> {
            label = "Live"
            tint = LiveIndicatorGreen
        }
        else -> return
    }
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        Surface(
            shape = CircleShape,
            color = tint,
            modifier = Modifier.size(6.dp),
        ) {}
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = tint,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}
