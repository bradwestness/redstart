package cc.westness.redstart

import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.QueuedPromptSnapshot
import uniffi.redstart_core.RedstartEvent

internal object ElicitationStateReducers {
    const val CONCISE_MODE_SYSTEM_PROMPT =
        "Keep responses concise, direct, and easy to skim or hear read aloud on mobile. " +
            "Lead with the answer or action taken, avoid filler, and keep code snippets focused."

    fun formatCompactionLabel(summary: String, freedTokens: ULong?): String {
        val base = summary.trim().ifEmpty { "Context compacted" }
        val freed = freedTokens?.takeIf { it > 0u } ?: return base
        return "$base · freed ${formatCompactTokens(freed)} tok"
    }

    fun upsertSubagentItem(
        list: MutableList<TimelineItem>,
        fallbackId: String,
        event: RedstartEvent.SubagentUpdated,
    ) {
        val idx = list.indexOfFirst { it is TimelineItem.Subagent && it.subagentId == event.subagentId }
        val updated = TimelineItem.Subagent(
            id = if (idx >= 0) list[idx].id else fallbackId,
            subagentId = event.subagentId,
            role = event.role,
            agentType = event.agentType,
            model = event.model,
            status = event.status,
            summary = event.summary,
            toolCount = event.toolCount.toInt(),
        )
        if (idx >= 0) list[idx] = updated else list.add(updated)
    }

    fun resolveElicitation(
        current: RedstartUiState,
        requestIdJson: String,
        action: String,
    ): RedstartUiState {
        val label = when (action.lowercase()) {
            "accept" -> "Submitted"
            "decline" -> "Declined"
            else -> "Cancelled"
        }
        val updated = current.items.map { item ->
            if (item is TimelineItem.Elicitation && item.requestIdJson == requestIdJson) {
                item.copy(resolvedLabel = label)
            } else {
                item
            }
        }
        return current.copy(
            items = updated,
            activityLabel = if (action.equals("accept", ignoreCase = true)) "Working…" else current.activityLabel,
        )
    }

    fun markElicitationCompleted(
        current: RedstartUiState,
        elicitationId: String,
    ): RedstartUiState {
        val updated = current.items.map { item ->
            if (item is TimelineItem.Elicitation &&
                item.elicitationId == elicitationId &&
                item.resolvedLabel == null
            ) {
                item.copy(resolvedLabel = "Completed")
            } else {
                item
            }
        }
        return current.copy(items = updated)
    }

    fun buildElicitationItem(
        id: String,
        event: RedstartEvent.ElicitationRequest,
    ): TimelineItem.Elicitation = TimelineItem.Elicitation(
        id = id,
        requestIdJson = event.requestIdJson,
        mode = event.mode,
        message = event.message,
        elicitationId = event.elicitationId,
        url = event.url,
        fields = event.fields,
    )

    fun mapQueuedSnapshots(items: List<QueuedPromptSnapshot>): List<QueuedFollowUp> = items.map { item ->
        QueuedFollowUp(
            id = item.id,
            text = item.text,
            displayLabel = item.displayLabel,
            remoteAttachmentCount = item.attachmentCount.toInt(),
        )
    }

    fun resolvePermission(
        current: RedstartUiState,
        requestId: ULong,
        option: PermissionOption?,
        answers: Map<String, String>,
    ): RedstartUiState {
        val label = when {
            answers.isNotEmpty() -> answers.entries.sortedBy { it.key.toIntOrNull() ?: 0 }.joinToString(" · ") { it.value }
            option != null -> option.name
            else -> "Denied"
        }
        val updated = current.items.map { item ->
            if (item is TimelineItem.Permission && item.requestId == requestId) {
                item.copy(resolvedLabel = label)
            } else {
                item
            }
        }
        return current.copy(
            items = updated,
            activityLabel = if (option != null || answers.isNotEmpty()) "Working…" else current.activityLabel,
        )
    }

    fun markPermissionApproved(
        current: RedstartUiState,
        requestId: ULong,
    ): RedstartUiState = current.copy(
        items = current.items.map { item ->
            if (item is TimelineItem.Permission && item.requestId == requestId) {
                item.copy(resolvedLabel = "Approved")
            } else {
                item
            }
        },
        activityLabel = "Working…",
    )

    fun appendTranscriptChunk(
        messages: MutableList<Pair<String, String>>,
        sender: String,
        text: String,
    ) {
        val last = messages.lastOrNull()
        if (last != null && last.first == sender) {
            messages[messages.lastIndex] = sender to (last.second + text)
        } else {
            messages.add(sender to text)
        }
    }

    fun applyToggleVoiceReplies(current: RedstartUiState, next: Boolean): RedstartUiState = current.copy(
        voiceRepliesEnabled = next,
        handsFreeEnabled = if (!next) false else current.handsFreeEnabled,
        speakingItemId = if (!next) null else current.speakingItemId,
    )

    fun applyBackgroundAttention(
        current: RedstartUiState,
        sessionId: String,
        sessionTitle: String,
        verb: String,
        preview: String,
    ): RedstartUiState = current.copy(
        sessionsAwaitingAttention = current.sessionsAwaitingAttention + sessionId,
        bannerMessage = "$sessionTitle $verb: ${preview.take(60)}",
        bannerSessionId = sessionId,
        hapticEventSeq = current.hapticEventSeq + 1,
    )
}
