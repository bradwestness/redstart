package cc.westness.redstart

import kotlin.math.abs

/**
 * Full-timeline user attachment reconciliation and in-flight live-delta turn alignment helpers.
 * Mirrors `crates/redstart-server/src/user_attachments_reconcile.rs` and Web UI's `snapshot_merge.ts`
 * so Android and Web render identical histories across replay, reload, and active-turn open races.
 */
internal object UserAttachmentsReconcile {
    private const val USER_RECONCILE_LOOKAHEAD = 16
    private const val MIN_TEXT_OVERLAP_CHARS = 4
    private const val MAX_TEXT_OVERLAP_WINDOW = 8192

    private data class UserAnchorScore(
        val runLen: Int,
        val tailDist: Int,
        val outIdx: Int,
        val extraIdx: Int,
    ) : Comparable<UserAnchorScore> {
        override fun compareTo(other: UserAnchorScore): Int {
            if (runLen != other.runLen) return runLen.compareTo(other.runLen)
            if (tailDist != other.tailDist) return other.tailDist.compareTo(tailDist)
            if (outIdx != other.outIdx) return outIdx.compareTo(other.outIdx)
            return extraIdx.compareTo(other.extraIdx)
        }
    }

    fun userItemsMatch(a: TimelineItem.Chat, b: TimelineItem.Chat): Boolean {
        if (a.sender != "You" || b.sender != "You") return false
        val at = a.body.trim()
        val bt = b.body.trim()
        if (at.isNotEmpty() && bt.isNotEmpty() && at.take(160) == bt.take(160)) return true
        val au = UserAttachments.stripAttachmentTrailers(a.body)
        val bu = UserAttachments.stripAttachmentTrailers(b.body)
        if (au.isNotEmpty() && bu.isNotEmpty()) return au.take(160) == bu.take(160)
        return au.isEmpty() &&
            bu.isEmpty() &&
            a.attachments.isNotEmpty() &&
            b.attachments.isNotEmpty() &&
            a.attachments.first().kind == b.attachments.first().kind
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

    private fun findBestUserAnchor(
        out: List<TimelineItem>,
        outUserIndices: List<Int>,
        extraUsers: List<TimelineItem.Chat>,
    ): Pair<Int, Int>? {
        val m = outUserIndices.size
        val n = extraUsers.size
        var prevRun = IntArray(n)
        var curRun = IntArray(n)
        var bestScore: UserAnchorScore? = null
        var bestPair: Pair<Int, Int>? = null
        for (o in 0 until m) {
            val target = out[outUserIndices[o]] as TimelineItem.Chat
            for (e in 0 until n) {
                if (!userItemsMatch(target, extraUsers[e])) {
                    curRun[e] = 0
                    continue
                }
                val run = if (e > 0) prevRun[e - 1] + 1 else 1
                curRun[e] = run
                val score = UserAnchorScore(run, abs((m - 1 - o) - (n - 1 - e)), o, e)
                if (bestScore == null || score > bestScore) {
                    bestScore = score
                    bestPair = o to e
                }
            }
            val tmp = prevRun
            prevRun = curRun
            curRun = tmp
            curRun.fill(0)
        }
        return bestPair
    }

    fun enrichReplayedUserAttachments(out: MutableList<TimelineItem>, extra: List<TimelineItem>) {
        val outUserIndices = out.indices.filter {
            val item = out[it]
            item is TimelineItem.Chat && item.sender == "You"
        }
        val extraUsers = extra.filterIsInstance<TimelineItem.Chat>().filter { it.sender == "You" }
        if (outUserIndices.isEmpty() || extraUsers.isEmpty()) return
        val (anchorO, anchorE) = findBestUserAnchor(out, outUserIndices, extraUsers) ?: return
        val anchorOutIdx = outUserIndices[anchorO]
        out[anchorOutIdx] = enrichUserChat(out[anchorOutIdx] as TimelineItem.Chat, extraUsers[anchorE])
        enrichBackward(out, outUserIndices, extraUsers, anchorO, anchorE)
        enrichForward(out, outUserIndices, extraUsers, anchorO, anchorE)
    }

    private fun enrichBackward(
        out: MutableList<TimelineItem>,
        outUserIndices: List<Int>,
        extraUsers: List<TimelineItem.Chat>,
        anchorO: Int,
        anchorE: Int,
    ) {
        var eBack = anchorE
        var misses = 0
        for (o in (anchorO - 1) downTo 0) {
            if (eBack == 0 || misses >= USER_RECONCILE_LOOKAHEAD) break
            val searchStart = (eBack - USER_RECONCILE_LOOKAHEAD).coerceAtLeast(0)
            val outIdx = outUserIndices[o]
            val target = out[outIdx] as TimelineItem.Chat
            val matched = (eBack - 1 downTo searchStart).firstOrNull { userItemsMatch(target, extraUsers[it]) }
            if (matched != null) {
                out[outIdx] = enrichUserChat(target, extraUsers[matched])
                eBack = matched
                misses = 0
            } else {
                misses += 1
            }
        }
    }

    private fun enrichForward(
        out: MutableList<TimelineItem>,
        outUserIndices: List<Int>,
        extraUsers: List<TimelineItem.Chat>,
        anchorO: Int,
        anchorE: Int,
    ) {
        var eFwd = anchorE + 1
        var misses = 0
        for (o in (anchorO + 1) until outUserIndices.size) {
            if (eFwd >= extraUsers.size || misses >= USER_RECONCILE_LOOKAHEAD) break
            val searchEnd = (eFwd + USER_RECONCILE_LOOKAHEAD).coerceAtMost(extraUsers.size)
            val outIdx = outUserIndices[o]
            val target = out[outIdx] as TimelineItem.Chat
            val matched = (eFwd until searchEnd).firstOrNull { userItemsMatch(target, extraUsers[it]) }
            if (matched != null) {
                out[outIdx] = enrichUserChat(target, extraUsers[matched])
                eFwd = matched + 1
                misses = 0
            } else {
                misses += 1
            }
        }
    }

    private fun longestSuffixPrefixOverlap(base: String, delta: String): Int {
        val maxLen = minOf(base.length, delta.length, MAX_TEXT_OVERLAP_WINDOW)
        for (len in maxLen downTo MIN_TEXT_OVERLAP_CHARS) {
            if (base.regionMatches(base.length - len, delta, 0, len)) return len
        }
        return 0
    }

    fun mergeStreamingText(existing: String, incoming: String): String {
        if (incoming.isEmpty()) return existing
        if (existing.isEmpty()) return incoming
        if (existing.endsWith(incoming)) return existing
        if (incoming.startsWith(existing)) return incoming
        val overlap = longestSuffixPrefixOverlap(existing, incoming)
        return if (overlap >= MIN_TEXT_OVERLAP_CHARS) existing + incoming.substring(overlap) else existing + incoming
    }

    private fun textOverlaps(base: String, delta: String): Boolean {
        if (base.isEmpty() || delta.isEmpty()) return false
        return base == delta ||
            base.startsWith(delta) ||
            delta.startsWith(base) ||
            base.endsWith(delta) ||
            longestSuffixPrefixOverlap(base, delta) >= MIN_TEXT_OVERLAP_CHARS
    }

    private fun agentChatsOverlap(base: TimelineItem.Chat, delta: TimelineItem.Chat): Boolean =
        textOverlaps(base.body, delta.body) || textOverlaps(base.thought, delta.thought)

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
