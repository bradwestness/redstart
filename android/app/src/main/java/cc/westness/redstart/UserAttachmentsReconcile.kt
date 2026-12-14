package cc.westness.redstart

import uniffi.redstart_core.CoreUserMatchInput
import uniffi.redstart_core.coreFindUserAttachmentMatches
import uniffi.redstart_core.coreMergeStreamingText
import uniffi.redstart_core.coreStreamingTextOverlaps
import uniffi.redstart_core.coreUserItemsMatch

/**
 * Thin UniFFI facade over `redstart-core`'s user attachment anchor matching and streaming text
 * overlap reconciliation helpers.
 */
internal object UserAttachmentsReconcile {
    fun userItemsMatch(a: TimelineItem.Chat, b: TimelineItem.Chat): Boolean {
        if (a.sender != "You" || b.sender != "You") return false
        return coreUserItemsMatch(
            aBody = a.body,
            aFirstAttachmentKind = a.attachments.firstOrNull()?.kind,
            bBody = b.body,
            bFirstAttachmentKind = b.attachments.firstOrNull()?.kind,
        )
    }

    fun enrichUserChat(target: TimelineItem.Chat, persisted: TimelineItem.Chat): TimelineItem.Chat {
        if (target.sender != "You" || persisted.sender != "You") return target
        val nextAttachments = UserAttachments.mergeAttachments(target.attachments, persisted.attachments)
        val keepPersistedBody = persisted.body.length > target.body.length &&
            UserAttachments.stripAttachmentTrailers(target.body) ==
            UserAttachments.stripAttachmentTrailers(persisted.body)
        return target.copy(
            body = if (keepPersistedBody) persisted.body else target.body,
            attachments = nextAttachments,
            imageCount = nextAttachments.count { it.kind == "image" }
                .coerceAtLeast(maxOf(target.imageCount, persisted.imageCount)),
        )
    }

    fun enrichReplayedUserAttachments(out: MutableList<TimelineItem>, extra: List<TimelineItem>) {
        val outUserIndices = out.indices.filter {
            val item = out[it]
            item is TimelineItem.Chat && item.sender == "You"
        }
        val extraUsers = extra.filterIsInstance<TimelineItem.Chat>().filter { it.sender == "You" }
        if (outUserIndices.isEmpty() || extraUsers.isEmpty()) return
        val matches = coreFindUserAttachmentMatches(
            outUsers = outUserIndices.map { idx ->
                val chat = out[idx] as TimelineItem.Chat
                CoreUserMatchInput(chat.body, chat.attachments.firstOrNull()?.kind)
            },
            extraUsers = extraUsers.map { chat ->
                CoreUserMatchInput(chat.body, chat.attachments.firstOrNull()?.kind)
            },
        )
        for (pair in matches) {
            val outIdx = outUserIndices.getOrNull(pair.left) ?: continue
            val extraChat = extraUsers.getOrNull(pair.right) ?: continue
            val cur = out.getOrNull(outIdx) as? TimelineItem.Chat ?: continue
            out[outIdx] = enrichUserChat(cur, extraChat)
        }
    }

    fun mergeStreamingText(existing: String, incoming: String): String =
        coreMergeStreamingText(existing, incoming)

    private fun agentChatsOverlap(base: TimelineItem.Chat, delta: TimelineItem.Chat): Boolean =
        coreStreamingTextOverlaps(base.body, delta.body) ||
            coreStreamingTextOverlaps(base.thought, delta.thought)

    private fun hasMatchingToolOrSubagent(tail: List<TimelineItem>, id: String): Boolean =
        id.isNotBlank() && tail.any {
            (it is TimelineItem.Tool && it.toolCallId == id) ||
                (it is TimelineItem.Subagent && it.subagentId == id)
        }

    private fun isTurnBodyItem(item: TimelineItem): Boolean =
        item is TimelineItem.Tool ||
            item is TimelineItem.Subagent ||
            (item is TimelineItem.Chat && item.sender != "You")

    private fun deltaMatchesTurnTail(tailOut: List<TimelineItem>, next: TimelineItem): Boolean = when (next) {
        is TimelineItem.Tool -> hasMatchingToolOrSubagent(tailOut, next.toolCallId)
        is TimelineItem.Subagent -> hasMatchingToolOrSubagent(tailOut, next.subagentId)
        is TimelineItem.Chat -> tailOut.any {
            it is TimelineItem.Chat && it.sender == next.sender && agentChatsOverlap(it, next)
        }
        else -> false
    }

    private fun findMatchingTailUserIndex(
        out: List<TimelineItem>,
        deltas: List<TimelineItem>,
        deltaIdx: Int,
        userDelta: TimelineItem.Chat,
    ): Int {
        val lastUserIdx = out.indexOfLast { it is TimelineItem.Chat && it.sender == "You" }
        if (lastUserIdx < 0 || !userItemsMatch(out[lastUserIdx] as TimelineItem.Chat, userDelta)) {
            return -1
        }
        if (lastUserIdx == out.lastIndex) return lastUserIdx
        val tailOut = out.subList(lastUserIdx + 1, out.size)
        if (tailOut.none(::isTurnBodyItem)) return lastUserIdx
        for (j in (deltaIdx + 1) until deltas.size) {
            val next = deltas[j]
            if (next is TimelineItem.Chat && next.sender == "You") break
            if (!isTurnBodyItem(next)) continue
            if (deltaMatchesTurnTail(tailOut, next)) return lastUserIdx
        }
        return -1
    }

    fun mergeLiveDeltaChat(
        out: MutableList<TimelineItem>,
        deltas: List<TimelineItem>,
        deltaIdx: Int,
        delta: TimelineItem.Chat,
        activeTurnOutIdx: Int?,
    ): Int? {
        if (delta.sender == "You") {
            val matchedIdx = findMatchingTailUserIndex(out, deltas, deltaIdx, delta)
            return if (matchedIdx >= 0) {
                out[matchedIdx] = enrichUserChat(out[matchedIdx] as TimelineItem.Chat, delta)
                matchedIdx
            } else {
                out.add(delta)
                null
            }
        }
        val last = out.lastOrNull() as? TimelineItem.Chat
        if (last?.sender == delta.sender) {
            out[out.lastIndex] = last.copy(
                body = mergeStreamingText(last.body, delta.body),
                thought = mergeStreamingText(last.thought, delta.thought),
            )
            return activeTurnOutIdx
        }
        if (activeTurnOutIdx != null) {
            val matchIdx = ((activeTurnOutIdx + 1) until out.size).firstOrNull { idx ->
                val cur = out[idx]
                cur is TimelineItem.Chat && cur.sender == delta.sender && agentChatsOverlap(cur, delta)
            }
            if (matchIdx != null) {
                val cur = out[matchIdx] as TimelineItem.Chat
                out[matchIdx] = cur.copy(
                    body = mergeStreamingText(cur.body, delta.body),
                    thought = mergeStreamingText(cur.thought, delta.thought),
                )
                return activeTurnOutIdx
            }
        }
        out.add(delta)
        return activeTurnOutIdx
    }
}
