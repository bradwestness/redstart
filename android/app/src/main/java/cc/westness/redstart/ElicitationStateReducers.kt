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

    fun dedupeAndAppendQueuedPrompt(
        list: MutableList<TimelineItem>,
        id: String,
        body: String,
    ) {
        val trimmed = body.trim()
        if (trimmed.isEmpty()) return
        val tailStart = (list.size - 4).coerceAtLeast(0)
        for (i in list.lastIndex downTo tailStart) {
            val cur = list[i]
            if (cur is TimelineItem.Chat && cur.sender == "You" && cur.body.trim() == trimmed) {
                return
            }
        }
        list.add(TimelineItem.Chat(id = id, sender = "You", body = body))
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
        showBanner: Boolean = true,
    ): RedstartUiState = if (showBanner) {
        current.copy(
            sessionsAwaitingAttention = current.sessionsAwaitingAttention + sessionId,
            bannerMessage = if (preview.isNotBlank()) "$sessionTitle $verb: ${preview.take(60)}" else "$sessionTitle $verb",
            bannerSessionId = sessionId,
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

internal object SessionLifecycleReducers {
    fun applyAuthResult(
        current: RedstartUiState,
        success: Boolean,
        message: String,
    ): RedstartUiState = current.copy(
        pendingAuthPrompt = if (success) null else current.pendingAuthPrompt,
        bannerMessage = message,
        bannerSessionId = null,
    )

    fun applyCompactionFinished(
        current: RedstartUiState,
        sessionId: String,
        errorMessage: String?,
    ): RedstartUiState = if (current.sessionId == sessionId) {
        current.copy(
            isGenerating = false,
            activityLabel = null,
            bannerMessage = errorMessage ?: current.bannerMessage,
            bannerSessionId = null,
        )
    } else {
        current
    }

    fun applySteerFailed(
        current: RedstartUiState,
        sessionId: String,
        errorMessage: String,
    ): RedstartUiState = if (sessionId.isBlank() || sessionId == current.sessionId) {
        current.copy(
            isGenerating = false,
            activityLabel = null,
            bannerMessage = "Interrupt prompt failed: $errorMessage",
            bannerSessionId = null,
        )
    } else {
        current
    }

    fun applyUsageEvent(
        current: RedstartUiState,
        event: RedstartEvent.UsageUpdated,
    ): RedstartUiState {
        val merged = (current.sessionUsage ?: SessionUsageUi()).merge(event)
        return current.copy(
            usedTokens = merged.usedTokens,
            maxTokens = merged.maxTokens,
            sessionCostAmount = merged.costAmount,
            sessionCostCurrency = merged.costCurrency,
            sessionUsage = merged,
        )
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
