package cc.westness.redstart

import uniffi.redstart_core.PromptResourceAttachment

/**
 * Pure draft-preservation and prompt-error reducers ensuring unsent composer text, images,
 * and resource attachments are merged back without wiping newer edits across transient busy
 * races, transport/RPC failures, or session switches.
 */
internal object DraftRestoreReducers {
    private val MID_TURN_DISCONNECT_PATTERNS = listOf(
        "disconnected",
        "connection closed",
        "connection reset",
        "broken pipe",
        "unexpected eof",
        "websocket",
        "reconnecting",
        "connection switched",
        "socket closed",
        "stream closed",
    )

    /**
     * Returns `true` when [errorMessage] indicates a mid-turn transport drop after the server may
     * already have received and started executing the prompt. Pre-send errors like
     * `"Not connected to server"` return `false` so unsent prompts are still restored.
     */
    fun isMidTurnDisconnectError(errorMessage: String?): Boolean {
        val msg = errorMessage?.trim()?.lowercase().orEmpty()
        if (msg.isEmpty() || msg.contains("not connected")) return false
        return MID_TURN_DISCONNECT_PATTERNS.any { msg.contains(it) }
    }

    /**
     * Returns `true` when [draftText] matches one of the most recent sent user messages in [items],
     * indicating that a stale draft was already dispatched and must not be resurrected on restore.
     */
    fun isDraftAlreadySentInTimeline(
        draftText: String,
        items: List<TimelineItem>,
        recentUserTurns: Int = 5,
    ): Boolean {
        val needle = draftText.trim()
        if (needle.isEmpty() || items.isEmpty()) return false
        var checked = 0
        for (idx in items.lastIndex downTo 0) {
            val chat = items[idx] as? TimelineItem.Chat ?: continue
            if (chat.sender != "You") continue
            if (chat.body.trim() == needle) return true
            checked += 1
            if (checked >= recentUserTurns) break
        }
        return false
    }

    fun mergeRestoredDraftText(existing: String, restored: String): String {
        val cleanRestored = restored.trim()
        if (cleanRestored.isEmpty()) return existing
        if (existing.isBlank()) return restored
        if (existing.contains(cleanRestored)) return existing
        return "$restored\n\n$existing"
    }

    fun mergeRestoredImages(
        existing: List<PendingImageAttachment>,
        restored: List<PendingImageAttachment>,
    ): List<PendingImageAttachment> {
        if (restored.isEmpty()) return existing
        val existingIds = existing.mapTo(HashSet()) { it.id }
        return restored.filterNot { it.id in existingIds } + existing
    }

    fun mergeRestoredResources(
        existing: List<PromptResourceAttachment>,
        restored: List<PromptResourceAttachment>,
    ): List<PromptResourceAttachment> {
        if (restored.isEmpty()) return existing
        val existingKeys = existing.mapTo(HashSet()) { it.uri to it.text }
        return restored.filterNot { (it.uri to it.text) in existingKeys } + existing
    }

    @Suppress("LongParameterList")
    fun applyPromptErrorToState(
        current: RedstartUiState,
        sessionId: String,
        msgId: String,
        errId: String,
        errorMessage: String,
        isTransientBusy: Boolean,
        restoreDraft: Boolean,
        trimmed: String,
        imagesToSend: List<PendingImageAttachment>,
        resourcesToSend: List<PromptResourceAttachment>,
    ): RedstartUiState {
        if (current.sessionId != sessionId) {
            return if (restoreDraft) {
                val msg = if (isTransientBusy) {
                    "Previous turn is still wrapping up — draft saved to session"
                } else {
                    "Prompt failed — draft saved to session"
                }
                current.withBanner(msg)
            } else {
                current
            }
        }
        val base = if (isTransientBusy) {
            current.withBanner("Previous turn is still wrapping up — try sending again in a moment.").copy(
                items = current.items.filterNot { it.id == msgId },
            )
        } else {
            current.copy(
                items = current.items + TimelineItem.Chat(id = errId, sender = "Error", body = errorMessage),
            )
        }
        return if (restoreDraft) {
            base.copy(
                composerDraft = mergeRestoredDraftText(base.composerDraft, trimmed),
                pendingImages = mergeRestoredImages(base.pendingImages, imagesToSend),
                pendingResources = mergeRestoredResources(base.pendingResources, resourcesToSend),
            )
        } else {
            base
        }
    }

    fun applyTakenQueuedPromptToState(
        current: RedstartUiState,
        sessionId: String,
        remainingQueue: List<QueuedFollowUp>,
        taken: TakenQueuedPrompt,
    ): RedstartUiState {
        if (current.sessionId != sessionId) return current
        return current.copy(
            composerDraft = mergeRestoredDraftText(current.composerDraft, taken.text),
            pendingImages = mergeRestoredImages(current.pendingImages, taken.images),
            pendingResources = mergeRestoredResources(current.pendingResources, taken.resources),
            queuedPrompts = remainingQueue,
        )
    }

    internal data class PendingPromptRestorePlan(
        val nextState: RedstartUiState,
        val saveToDraftStoreSessionId: String?,
    )

    fun planMismatchedPendingPromptRestore(
        current: RedstartUiState,
        targetSessionId: String,
        promptText: String,
    ): PendingPromptRestorePlan {
        val targetStillExists = current.sessions.any { it.id == targetSessionId }
        val hasText = promptText.isNotBlank()
        return if (targetStillExists) {
            val banner = if (hasText) {
                "Session changed during reconnect — draft saved to original session"
            } else {
                "Session changed during reconnect — prompt not sent"
            }
            PendingPromptRestorePlan(
                nextState = current.withBanner(banner),
                saveToDraftStoreSessionId = targetSessionId.takeIf { hasText },
            )
        } else {
            val banner = if (hasText) {
                "Session changed during reconnect — draft restored"
            } else {
                "Session changed during reconnect — prompt not sent"
            }
            PendingPromptRestorePlan(
                nextState = current.withBanner(banner).copy(
                    composerDraft = mergeRestoredDraftText(current.composerDraft, promptText),
                ),
                saveToDraftStoreSessionId = null,
            )
        }
    }
}
