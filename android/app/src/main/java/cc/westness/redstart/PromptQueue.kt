package cc.westness.redstart

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.FlashOn
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.LocalRedstartTokens
import java.util.concurrent.atomic.AtomicLong
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.PromptResourceAttachment
import uniffi.redstart_core.RedstartException

internal fun formatRedstartError(err: Throwable): String = when (err) {
    is RedstartException.RequestFailed -> err.reason
    is RedstartException.ConnectionFailed -> err.reason
    is RedstartException.InvalidUrl -> err.reason
    is RedstartException.NotConnected -> "Not connected to server"
    else -> err.message ?: "Unknown error"
}

data class TurnStats(
    val durationMs: Long? = null,
    val thoughtTokens: Int = 0,
    val outputTokens: Int = 0,
    val toolCalls: Int = 0,
    val exactDeltaTokens: Int? = null,
    val stopReason: String? = null,
    val telemetry: TurnTelemetryUi? = null,
)

sealed interface TimelineItem {
    val id: String

    data class Chat(
        override val id: String,
        val sender: String,
        val body: String,
        val thought: String = "",
        val thoughtDurationMs: Long? = null,
        val stats: TurnStats? = null,
        val imageCount: Int = 0,
        val attachments: List<UserAttachmentUi> = emptyList(),
        val fromUserChunk: Boolean = false,
        val steered: Boolean = false,
        val echoTextCursor: Int = 0,
    ) : TimelineItem

    data class Tool(
        override val id: String,
        val toolCallId: String,
        val title: String,
        val kind: String?,
        val status: String,
        val detail: String? = null,
    ) : TimelineItem

    data class Permission(
        override val id: String,
        val requestId: ULong,
        val title: String,
        val options: List<PermissionOption>,
        val questions: List<uniffi.redstart_core.UserQuestionInfo> = emptyList(),
        val resolvedLabel: String? = null,
        val rawRequestIdJson: String = requestId.toString(),
    ) : TimelineItem

    data class Elicitation(
        override val id: String,
        val requestIdJson: String,
        val mode: String,
        val message: String,
        val elicitationId: String? = null,
        val url: String? = null,
        val fields: List<uniffi.redstart_core.ElicitationFieldInfo> = emptyList(),
        val resolvedLabel: String? = null,
    ) : TimelineItem

    data class SystemDivider(
        override val id: String,
        val label: String,
    ) : TimelineItem

    data class Subagent(
        override val id: String,
        val subagentId: String,
        val role: String,
        val agentType: String? = null,
        val model: String? = null,
        val status: String = "running",
        val summary: String? = null,
        val toolCount: Int = 0,
    ) : TimelineItem

    data class SharedMedia(override val id: String, val cwd: String, val path: String, val filename: String, val label: String) : TimelineItem
}

data class ServerAgentInfo(
    val id: String,
    val label: String,
    val command: String,
    val wsPath: String,
    val running: Boolean,
    val remoteHostId: String? = null, val remoteHostName: String? = null, val remoteAgentId: String? = null,
)

enum class SessionFilter { RECENT, PINNED, ARCHIVED, ALL }

enum class BusySendMode(val wireValue: String, val label: String) {
    QUEUE("queue", "Queue"),
    INTERRUPT("interrupt", "Interrupt"),
    ;

    companion object {
        fun fromWire(raw: String?): BusySendMode = when (raw?.trim()?.lowercase()) {
            "interrupt" -> INTERRUPT
            else -> QUEUE
        }
    }
}

data class HostProfile(
    val name: String,
    val url: String,
    val cwd: String,
    val token: String? = null,
)

data class PairingConfirmationRequest(
    val url: String,
    val name: String,
    val cwd: String,
    val token: String?,
    val serverHostId: String? = null,
)

internal data class SessionDraft(
    val text: String,
    val images: List<PendingImageAttachment>,
    val resources: List<PromptResourceAttachment>,
)

internal data class QueuedPrompt(
    val text: String,
    val audioClip: RecordedAudioClip?,
    val targetUrl: String = "",
    val targetSessionId: String? = null,
)

data class QueuedFollowUp(
    val id: String,
    val text: String,
    val images: List<PendingImageAttachment> = emptyList(),
    val resources: List<PromptResourceAttachment> = emptyList(),
    val audioClip: RecordedAudioClip? = null,
    val displayLabel: String = "",
    val remoteAttachmentCount: Int = 0,
) {
    fun previewLabel(): String {
        val clean = (displayLabel.ifBlank { text }).replace(Regex("\\s+"), " ").trim()
        if (clean.isNotEmpty()) return clean
        val count = attachmentCount()
        return if (count == 1) "[1 attachment]" else "[$count attachments]"
    }

    fun attachmentCount(): Int {
        val local = images.size + resources.size + if (audioClip != null) 1 else 0
        return if (local > 0) local else remoteAttachmentCount
    }
}

internal class PromptQueueStore {
    private val seq = AtomicLong(1L)
    private val lock = Any()
    private val bySession = mutableMapOf<String, MutableList<QueuedFollowUp>>()
    private val sessionSeq = mutableMapOf<String, Long>()

    private fun bumpSeqLocked(sessionId: String): Long {
        val next = (sessionSeq[sessionId] ?: 0L) + 1L
        sessionSeq[sessionId] = next
        return next
    }

    fun beginFetchSeq(sessionId: String): Long = synchronized(lock) { bumpSeqLocked(sessionId) }

    fun enqueue(
        sessionId: String,
        text: String,
        images: List<PendingImageAttachment>,
        resources: List<PromptResourceAttachment>,
        audioClip: RecordedAudioClip?,
    ): Pair<QueuedFollowUp, List<QueuedFollowUp>> = synchronized(lock) {
        bumpSeqLocked(sessionId)
        val list = bySession.getOrPut(sessionId) { mutableListOf() }
        val entry = QueuedFollowUp(
            id = "pending-${seq.getAndIncrement()}",
            text = text,
            images = images,
            resources = resources,
            audioClip = audioClip,
        )
        list.add(entry)
        entry to list.toList()
    }

    fun clear() = synchronized(lock) {
        bySession.clear()
        sessionSeq.clear()
    }

    fun forSession(sessionId: String?): List<QueuedFollowUp> = synchronized(lock) {
        if (sessionId.isNullOrBlank()) emptyList() else bySession[sessionId]?.toList().orEmpty()
    }

    fun replaceSession(sessionId: String, items: List<QueuedFollowUp>): List<QueuedFollowUp> = synchronized(lock) {
        bumpSeqLocked(sessionId)
        if (items.isEmpty()) bySession.remove(sessionId) else bySession[sessionId] = items.toMutableList()
        items
    }

    fun replaceSessionIfSeqMatches(
        sessionId: String,
        expectedSeq: Long,
        items: List<QueuedFollowUp>,
    ): List<QueuedFollowUp>? = synchronized(lock) {
        if (sessionSeq[sessionId] != expectedSeq) return@synchronized null
        if (items.isEmpty()) bySession.remove(sessionId) else bySession[sessionId] = items.toMutableList()
        items
    }

    fun popNext(sessionId: String): Pair<QueuedFollowUp?, List<QueuedFollowUp>> = synchronized(lock) {
        bumpSeqLocked(sessionId)
        val list = bySession[sessionId] ?: return@synchronized null to emptyList()
        if (list.isEmpty()) return@synchronized null to emptyList()
        val next = list.removeAt(0)
        if (list.isEmpty()) bySession.remove(sessionId)
        next to list.toList()
    }

    fun takeById(sessionId: String, id: String): Pair<QueuedFollowUp?, List<QueuedFollowUp>> = synchronized(lock) {
        bumpSeqLocked(sessionId)
        val list = bySession[sessionId] ?: return@synchronized null to emptyList()
        val idx = list.indexOfFirst { it.id == id }
        if (idx < 0) return@synchronized null to list.toList()
        val item = list.removeAt(idx)
        if (list.isEmpty()) bySession.remove(sessionId)
        item to list.toList()
    }

    fun restoreItemIfAbsent(sessionId: String, item: QueuedFollowUp): List<QueuedFollowUp> = synchronized(lock) {
        bumpSeqLocked(sessionId)
        val list = bySession.getOrPut(sessionId) { mutableListOf() }
        if (list.none { it.id == item.id }) {
            list.add(0, item)
        }
        list.toList()
    }
}

@Composable
internal fun BusySendModeSettingRow(
    mode: BusySendMode,
    onModeChange: (BusySendMode) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 20.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = Icons.Default.FlashOn,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.primary,
        )
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text("Sending While Busy", style = MaterialTheme.typography.bodyLarge)
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.65f),
                    border = BorderStroke(0.5.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.4f)),
                ) {
                    Text(
                        text = "Synced",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                    )
                }
            }
            Text(
                text = "Queue follow-ups or interrupt immediately · synced across Web & mobile",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Surface(
                shape = RoundedCornerShape(10.dp),
                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Row(
                    modifier = Modifier.padding(3.dp),
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    BusySendMode.entries.forEach { opt ->
                        val selected = opt == mode
                        val pillBg by animateColorAsState(
                            targetValue = if (selected) {
                                MaterialTheme.colorScheme.primary
                            } else {
                                MaterialTheme.colorScheme.surface.copy(alpha = 0f)
                            },
                            animationSpec = tween(RedstartMotion.DUR_FAST_MS),
                            label = "busy_mode_bg_${opt.wireValue}",
                        )
                        val pillFg by animateColorAsState(
                            targetValue = if (selected) {
                                MaterialTheme.colorScheme.onPrimary
                            } else {
                                MaterialTheme.colorScheme.onSurfaceVariant
                            },
                            animationSpec = tween(RedstartMotion.DUR_FAST_MS),
                            label = "busy_mode_fg_${opt.wireValue}",
                        )
                        Surface(
                            shape = RoundedCornerShape(7.dp),
                            color = pillBg,
                            modifier = Modifier
                                .weight(1f)
                                .clip(RoundedCornerShape(7.dp))
                                .clickable { if (!selected) onModeChange(opt) },
                        ) {
                            Text(
                                text = opt.label,
                                style = MaterialTheme.typography.labelMedium,
                                fontWeight = FontWeight.SemiBold,
                                color = pillFg,
                                modifier = Modifier
                                    .padding(vertical = 7.dp)
                                    .fillMaxWidth(),
                                textAlign = androidx.compose.ui.text.style.TextAlign.Center,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun PromptQueueBar(
    queued: List<QueuedFollowUp>,
    onSendNow: (String) -> Unit,
    onEdit: (String) -> Unit,
    onRemove: (String) -> Unit,
) {
    var lastItems by remember { mutableStateOf(queued) }
    if (queued.isNotEmpty()) lastItems = queued
    AnimatedVisibility(
        visible = queued.isNotEmpty(),
        enter = RedstartMotion.panelEnter(),
        exit = RedstartMotion.panelExit(),
    ) {
        val visibleItems = if (queued.isNotEmpty()) queued else lastItems
        val tokens = LocalRedstartTokens.current
        Surface(
            shape = RoundedCornerShape(12.dp),
            color = tokens.elevatedSurface,
            border = BorderStroke(tokens.hairlineWidth, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.7f)),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = "QUEUED (${visibleItems.size})",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        fontWeight = FontWeight.Bold,
                        color = MaterialTheme.colorScheme.primary,
                    )
                    Text(
                        text = "Host sends when turn ends",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                visibleItems.forEachIndexed { idx, item ->
                    if (idx > 0) {
                        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.4f))
                    }
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(vertical = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text(
                            text = item.previewLabel(),
                            style = MaterialTheme.typography.bodySmall,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        val attach = item.attachmentCount()
                        if (attach > 0 && item.text.isNotBlank()) {
                            Text(
                                text = "+$attach",
                                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                color = MaterialTheme.colorScheme.primary,
                            )
                        }
                        IconButton(
                            onClick = { onSendNow(item.id) },
                            modifier = Modifier.size(30.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Default.FlashOn,
                                contentDescription = "Interrupt and send now",
                                tint = MaterialTheme.colorScheme.primary,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                        IconButton(
                            onClick = { onEdit(item.id) },
                            modifier = Modifier.size(30.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Default.Edit,
                                contentDescription = "Edit queued prompt",
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(15.dp),
                            )
                        }
                        IconButton(
                            onClick = { onRemove(item.id) },
                            modifier = Modifier.size(30.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Default.Close,
                                contentDescription = "Remove queued prompt",
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}
