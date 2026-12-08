package cc.westness.redstart

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update

internal class InlineDiffReviewCoordinator(
    private val stateFlow: MutableStateFlow<RedstartUiState>,
    private val dispatchPrompt: (String) -> Unit,
) {
    private val idSeq = AtomicInteger(0)

    fun upsertComment(anchor: InlineDiffAnchor, commentText: String, existingId: String? = null): Boolean {
        var saved = false
        stateFlow.update { current ->
            val (nextReview, ok) = InlineDiffReviewLogic.upsertComment(
                state = current.inlineReview,
                cwd = current.cwd,
                anchor = anchor,
                commentText = commentText,
                existingId = existingId,
                nextId = "irc-${idSeq.incrementAndGet()}",
            )
            saved = ok
            if (ok) current.copy(inlineReview = nextReview) else current
        }
        return saved
    }

    fun removeComment(id: String) {
        stateFlow.update { current ->
            current.copy(inlineReview = InlineDiffReviewLogic.removeComment(current.inlineReview, id))
        }
    }

    fun clearComments() {
        stateFlow.update { current ->
            current.copy(inlineReview = InlineDiffReviewLogic.clearCommentsForCwd(current.inlineReview, current.cwd))
        }
    }

    fun setScope(scope: ChangesPillScope) {
        stateFlow.update { current ->
            current.copy(
                inlineReview = current.inlineReview.copy(
                    preferredScope = scope,
                    userPickedScope = true,
                ),
            )
        }
    }

    fun toggleScope() {
        val current = stateFlow.value
        val resolved = InlineDiffReviewLogic.resolveActiveSummaries(
            items = current.items,
            cwd = current.cwd,
            gitStatus = current.gitStatus,
            reviewState = current.inlineReview,
        )
        val nextScope = if (resolved.active.scope == ChangesPillScope.TURN) {
            ChangesPillScope.UNCOMMITTED
        } else {
            ChangesPillScope.TURN
        }
        setScope(nextScope)
    }

    fun sendReview(): Boolean {
        val current = stateFlow.value
        if (current.isHardIncompatibleHost()) return false
        val comments = InlineDiffReviewLogic.commentsForCwd(current.inlineReview.comments, current.cwd)
        if (comments.isEmpty()) return false
        val prompt = InlineDiffReviewLogic.formatReviewPrompt(comments)
        if (prompt.isBlank()) return false
        dispatchPrompt(prompt)
        clearComments()
        return true
    }

    fun toActions(state: RedstartUiState, onAfterSend: (() -> Unit)? = null): InlineDiffReviewActions =
        InlineDiffReviewActions(
            comments = InlineDiffReviewLogic.commentsForCwd(state.inlineReview.comments, state.cwd),
            onUpsertComment = ::upsertComment,
            onRemoveComment = ::removeComment,
            onClearComments = ::clearComments,
            onSendReview = {
                val sent = sendReview()
                if (sent) onAfterSend?.invoke()
                sent
            },
        )

    fun toChangesPillUi(
        state: RedstartUiState,
        onOpenChanges: (ChangesPillSummary) -> Unit,
        onOpenReviewQueue: () -> Unit,
    ): ChangesPillUiData? {
        val resolved = InlineDiffReviewLogic.resolveActiveSummaries(
            items = state.items,
            cwd = state.cwd,
            gitStatus = state.gitStatus,
            reviewState = state.inlineReview,
        )
        val commentCount = InlineDiffReviewLogic.commentsForCwd(state.inlineReview.comments, state.cwd).size
        val hasTurn = resolved.turn.fileCount > 0
        val hasUncommitted = resolved.uncommitted.fileCount > 0
        if (!hasTurn && !hasUncommitted && commentCount == 0) return null
        return ChangesPillUiData(
            active = resolved.active,
            hasTurn = hasTurn,
            hasUncommitted = hasUncommitted,
            queuedCommentCount = commentCount,
            onOpenChanges = onOpenChanges,
            onToggleScope = ::toggleScope,
            onOpenReviewQueue = onOpenReviewQueue,
            onSendReview = { sendReview() },
        )
    }
}

internal sealed interface ChangesOpenTarget {
    data class SingleDiff(val path: String) : ChangesOpenTarget
    data class AllChanges(val mode: String = "working", val filterPaths: List<String>? = null) : ChangesOpenTarget
}

internal fun resolveChangesOpenTarget(summary: ChangesPillSummary): ChangesOpenTarget {
    if (summary.paths.size == 1) return ChangesOpenTarget.SingleDiff(summary.paths.first())
    val turnPaths = summary.paths.takeIf { summary.scope == ChangesPillScope.TURN && it.isNotEmpty() }
    return ChangesOpenTarget.AllChanges(mode = "working", filterPaths = turnPaths)
}

@Composable
internal fun rememberMainChangesPillUi(
    state: RedstartUiState,
    vm: RedstartViewModel,
    onOpenWorkspaceSheet: () -> Unit,
): ChangesPillUiData? {
    var showReviewQueueDialog by remember { mutableStateOf(false) }
    val comments = remember(state.inlineReview.comments, state.cwd) {
        InlineDiffReviewLogic.commentsForCwd(state.inlineReview.comments, state.cwd)
    }
    if (showReviewQueueDialog) {
        QueuedReviewSheetDialog(
            comments = comments,
            onJumpToFile = { path ->
                onOpenWorkspaceSheet()
                vm.openGitDiff(path)
            },
            onRemoveComment = vm.inlineReview::removeComment,
            onClearAll = vm.inlineReview::clearComments,
            onSendReview = { vm.inlineReview.sendReview() },
            onDismiss = { showReviewQueueDialog = false },
        )
    }
    return remember(state.items, state.cwd, state.gitStatus, state.inlineReview) {
        vm.inlineReview.toChangesPillUi(
            state = state,
            onOpenChanges = { summary ->
                onOpenWorkspaceSheet()
                when (val target = resolveChangesOpenTarget(summary)) {
                    is ChangesOpenTarget.SingleDiff -> vm.openGitDiff(target.path)
                    is ChangesOpenTarget.AllChanges -> vm.openAllChangesDiff(target.mode, target.filterPaths)
                }
            },
            onOpenReviewQueue = { showReviewQueueDialog = true },
        )
    }
}
