package cc.westness.redstart

import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.type

internal class ComposerHistoryNavigator {
    private var sessionKey: String? = null
    private var historyIndex: Int = -1
    private var savedDraft: String = ""

    fun reset() {
        sessionKey = null
        historyIndex = -1
        savedDraft = ""
    }

    fun onUp(
        sessionId: String?,
        currentText: String,
        queued: List<QueuedFollowUp>,
        sentHistory: List<String>,
        onEditQueued: (String) -> Unit,
        onReplaceDraft: (String) -> Unit,
    ): Boolean {
        if (sessionKey != sessionId) reset()
        if (historyIndex == -1 && currentText.isBlank() && queued.isNotEmpty()) {
            onEditQueued(queued.last().id)
            return true
        }
        if (sentHistory.isEmpty() || currentText.contains('\n')) return false
        if (historyIndex == -1) {
            sessionKey = sessionId
            savedDraft = currentText
            historyIndex = sentHistory.lastIndex
        } else if (historyIndex > 0) {
            historyIndex -= 1
        }
        onReplaceDraft(sentHistory[historyIndex])
        return true
    }

    fun onDown(
        sessionId: String?,
        sentHistory: List<String>,
        onReplaceDraft: (String) -> Unit,
    ): Boolean {
        if (sessionKey != sessionId || historyIndex == -1) return false
        historyIndex += 1
        if (historyIndex >= sentHistory.size) {
            val draft = savedDraft
            reset()
            onReplaceDraft(draft)
        } else {
            onReplaceDraft(sentHistory[historyIndex])
        }
        return true
    }

    fun onEscape(onReplaceDraft: (String) -> Unit): Boolean {
        if (historyIndex == -1) return false
        val draft = savedDraft
        reset()
        onReplaceDraft(draft)
        return true
    }
}

private fun sentUserPrompts(items: List<TimelineItem>): List<String> =
    items.filterIsInstance<TimelineItem.Chat>()
        .filter { (it.sender.equals("You", ignoreCase = true) || it.sender.equals("user", ignoreCase = true)) && it.body.isNotBlank() }
        .map { it.body }

@Suppress("LongParameterList")
internal fun handleComposerKeyEvent(
    ev: KeyEvent,
    state: RedstartUiState,
    promptInput: String,
    historyNav: ComposerHistoryNavigator,
    onSend: () -> Unit,
    onEditQueued: (String) -> Unit,
    onReplaceDraft: (String) -> Unit,
    onMarkdownAction: ((ComposerMarkdownAction) -> Unit)? = null,
): Boolean {
    if (ev.type != KeyEventType.KeyDown) return false
    val mdAction = if (onMarkdownAction != null) ComposerMarkdownFormatter.resolveShortcut(ev) else null
    if (mdAction != null && onMarkdownAction != null) {
        onMarkdownAction(mdAction)
        return true
    }
    if (state.enterToSendEnabled && !ev.isShiftPressed && (ev.key == Key.Enter || ev.key == Key.NumPadEnter)) {
        historyNav.reset()
        onSend()
        return true
    }
    if (!ev.isShiftPressed && ev.key == Key.DirectionUp) {
        return historyNav.onUp(
            sessionId = state.sessionId,
            currentText = promptInput,
            queued = state.queuedPrompts,
            sentHistory = sentUserPrompts(state.items),
            onEditQueued = onEditQueued,
            onReplaceDraft = onReplaceDraft,
        )
    }
    if (!ev.isShiftPressed && ev.key == Key.DirectionDown) {
        return historyNav.onDown(state.sessionId, sentUserPrompts(state.items), onReplaceDraft)
    }
    if (ev.key == Key.Escape) {
        return historyNav.onEscape(onReplaceDraft)
    }
    return false
}
