package cc.westness.redstart

import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.QueuedPromptSnapshot
import uniffi.redstart_core.RedstartEvent
import uniffi.redstart_core.SlashCommandInfo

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
        val updated = mergeSubagentFields(list.getOrNull(idx) as? TimelineItem.Subagent, fallbackId, event)
        if (idx >= 0) {
            list[idx] = updated
            list.removeAll { it is TimelineItem.Tool && it.toolCallId == event.subagentId }
        } else {
            val toolIdx = list.indexOfFirst { it is TimelineItem.Tool && it.toolCallId == event.subagentId }
            if (toolIdx >= 0) list[toolIdx] = updated else list.add(updated)
        }
    }

    fun appendCompactionDivider(
        list: MutableList<TimelineItem>,
        id: String,
        summary: String,
        freedTokens: ULong?,
    ) {
        val label = formatCompactionLabel(summary, freedTokens)
        val last = list.lastOrNull()
        if (last is TimelineItem.SystemDivider) {
            if (freedTokens != null && freedTokens > 0u || !last.label.contains("freed")) {
                list[list.lastIndex] = last.copy(label = label)
            }
        } else {
            list.add(TimelineItem.SystemDivider(id = id, label = label))
        }
    }

    private fun hasFollowingTurnBody(list: List<TimelineItem>, idx: Int): Boolean {
        for (k in (idx + 1) until list.size) {
            val next = list[k]
            if (next is TimelineItem.Tool ||
                next is TimelineItem.Subagent ||
                (next is TimelineItem.Chat && next.sender != "You")
            ) {
                return true
            }
        }
        return false
    }

    private fun matchesQueuedPromptCandidate(
        list: List<TimelineItem>,
        idx: Int,
        trimmed: String,
        attachments: List<UserAttachmentUi>,
    ): Boolean {
        val cur = list[idx] as? TimelineItem.Chat ?: return false
        if (cur.sender != "You") return false
        val curTrimmed = UserAttachments.stripAttachmentTrailers(cur.body)
        if (trimmed.isNotEmpty()) return curTrimmed == trimmed
        if (!cur.steered || curTrimmed.isNotEmpty() || hasFollowingTurnBody(list, idx)) return false
        return if (attachments.isEmpty()) {
            cur.attachments.isNotEmpty()
        } else {
            cur.attachments.isNotEmpty() && cur.attachments.first().kind == attachments.first().kind
        }
    }

    fun dedupeAndAppendQueuedPrompt(
        list: MutableList<TimelineItem>,
        id: String,
        body: String,
        attachments: List<UserAttachmentUi> = emptyList(),
    ) {
        val trimmed = UserAttachments.stripAttachmentTrailers(body)
        if (trimmed.isEmpty() && attachments.isEmpty()) return
        val tailStart = (list.size - 4).coerceAtLeast(0)
        val matchIdx = (list.lastIndex downTo tailStart).firstOrNull { i ->
            matchesQueuedPromptCandidate(list, i, trimmed, attachments)
        }
        if (matchIdx != null) {
            val cur = list[matchIdx] as TimelineItem.Chat
            val merged = UserAttachments.mergeAttachments(cur.attachments, attachments)
            if (merged != cur.attachments || cur.steered) {
                list[matchIdx] = cur.copy(
                    steered = false,
                    attachments = merged,
                    imageCount = merged.count { it.kind == "image" }.coerceAtLeast(cur.imageCount),
                )
            }
            return
        }
        list.add(
            TimelineItem.Chat(
                id = id,
                sender = "You",
                body = body,
                imageCount = attachments.count { it.kind == "image" },
                attachments = attachments,
            ),
        )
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
        val nextActivity = when {
            action.equals("accept", ignoreCase = true) -> "Working…"
            current.isGenerating -> "Working…"
            else -> null
        }
        return current.copy(items = updated, activityLabel = nextActivity)
    }

    fun revertElicitationResolution(
        current: RedstartUiState,
        requestIdJson: String,
        errorBanner: String,
    ): RedstartUiState {
        var reverted = false
        val updated = current.items.map { item ->
            if (item is TimelineItem.Elicitation && item.requestIdJson == requestIdJson && item.resolvedLabel != null) {
                reverted = true
                item.copy(resolvedLabel = null)
            } else {
                item
            }
        }
        val nextActivity = if (reverted && (current.activityLabel == "Working…" || current.activityLabel == null)) {
            "Waiting for input…"
        } else {
            current.activityLabel
        }
        return current.withBanner(errorBanner).copy(
            items = updated,
            activityLabel = nextActivity,
        )
    }

    fun markElicitationCompletedInList(
        list: MutableList<TimelineItem>,
        elicitationId: String,
    ) {
        for (i in list.indices) {
            val item = list[i]
            if (item is TimelineItem.Elicitation &&
                item.elicitationId == elicitationId &&
                item.resolvedLabel == null
            ) {
                list[i] = item.copy(resolvedLabel = "Completed")
            }
        }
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

    fun revertPermissionResolution(
        current: RedstartUiState,
        requestId: ULong,
        errorBanner: String,
    ): RedstartUiState {
        var reverted = false
        val updated = current.items.map { item ->
            if (item is TimelineItem.Permission && item.requestId == requestId && item.resolvedLabel != null) {
                reverted = true
                item.copy(resolvedLabel = null)
            } else {
                item
            }
        }
        val nextActivity = if (reverted && current.activityLabel == "Working…") {
            "Waiting for input…"
        } else {
            current.activityLabel
        }
        return current.withBanner(errorBanner).copy(
            items = updated,
            activityLabel = nextActivity,
        )
    }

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

    fun applyBackgroundAttention(
        current: RedstartUiState,
        sessionId: String,
        sessionTitle: String,
        verb: String,
        preview: String,
        showBanner: Boolean = true,
    ): RedstartUiState = if (showBanner) {
        val msg = if (preview.isNotBlank()) "$sessionTitle $verb: ${preview.take(60)}" else "$sessionTitle $verb"
        current.withBanner(
            message = msg,
            sessionId = sessionId,
            agentId = ServerUrlResolver.sanitizeAgentId(current.activeAgentId),
        ).copy(
            sessionsAwaitingAttention = current.sessionsAwaitingAttention + sessionId,
            hapticEventSeq = current.hapticEventSeq + 1,
        )
    } else {
        current.copy(sessionsAwaitingAttention = current.sessionsAwaitingAttention + sessionId)
    }

    fun normalizeSlashCommands(raw: List<SlashCommandInfo>): List<SlashCommandInfo> =
        raw.mapNotNull { cmd ->
            val trimmed = cmd.name.trim()
            if (trimmed.isEmpty()) null else cmd.copy(name = if (trimmed.startsWith("/")) trimmed else "/$trimmed")
        }

    fun selectQuickApproveOption(options: List<PermissionOption>): PermissionOption? {
        options.firstOrNull { it.kind.equals("allow_once", ignoreCase = true) }?.let { return it }
        options.firstOrNull {
            val k = it.kind ?: return@firstOrNull false
            k.contains("allow", ignoreCase = true) && !k.contains("always", ignoreCase = true)
        }?.let { return it }
        return options.firstOrNull { it.kind?.contains("allow", ignoreCase = true) == true }
    }

    fun upsertPermissionItem(
        list: MutableList<TimelineItem>,
        item: TimelineItem.Permission,
    ) {
        val idx = list.indexOfFirst { it is TimelineItem.Permission && it.rawRequestIdJson == item.rawRequestIdJson }
        if (idx >= 0) {
            val existing = list[idx] as TimelineItem.Permission
            list[idx] = item.copy(
                id = existing.id,
                resolvedLabel = existing.resolvedLabel ?: item.resolvedLabel,
            )
        } else {
            list.add(item)
        }
    }

    fun upsertElicitationItem(
        list: MutableList<TimelineItem>,
        item: TimelineItem.Elicitation,
    ) {
        val idx = list.indexOfFirst { it is TimelineItem.Elicitation && it.requestIdJson == item.requestIdJson }
        if (idx >= 0) {
            val existing = list[idx] as TimelineItem.Elicitation
            list[idx] = item.copy(
                id = existing.id,
                resolvedLabel = existing.resolvedLabel ?: item.resolvedLabel,
            )
        } else {
            list.add(item)
        }
    }

    fun upsertToolCallItem(
        list: MutableList<TimelineItem>,
        event: RedstartEvent.ToolCall,
    ) {
        if (list.any { it is TimelineItem.Subagent && it.subagentId == event.toolCallId }) return
        val idx = list.indexOfFirst { it is TimelineItem.Tool && it.toolCallId == event.toolCallId }
        val existing = list.getOrNull(idx) as? TimelineItem.Tool
        val toolItem = TimelineItem.Tool(
            id = "t-${event.toolCallId}",
            toolCallId = event.toolCallId,
            title = event.title.ifBlank { existing?.title ?: "Tool call" },
            kind = event.kind ?: existing?.kind,
            status = event.status.ifBlank { existing?.status ?: "in_progress" },
            detail = event.detail ?: existing?.detail,
        )
        if (idx >= 0) list[idx] = toolItem else list.add(toolItem)
    }
}

private fun mergeSubagentFields(
    existing: TimelineItem.Subagent?,
    fallbackId: String,
    event: RedstartEvent.SubagentUpdated,
): TimelineItem.Subagent {
    fun pick(next: String?, fallback: String?): String? = next?.takeIf { it.isNotBlank() } ?: fallback
    return TimelineItem.Subagent(
        id = existing?.id ?: fallbackId,
        subagentId = event.subagentId,
        role = pick(event.role, existing?.role) ?: "Subagent",
        agentType = pick(event.agentType, existing?.agentType),
        model = pick(event.model, existing?.model),
        status = pick(event.status, existing?.status) ?: "running",
        summary = pick(event.summary, existing?.summary),
        toolCount = maxOf(existing?.toolCount ?: 0, event.toolCount.toInt()),
    )
}
