package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class UserAttachmentsRound3Test {
    @Test
    fun appendLiveDeltasKeepsRepeatFollowUpUserTurnBeforeAgentOutput() {
        val snapText = listOf<TimelineItem>(
            TimelineItem.Chat(id = "u-1", sender = "You", body = "continue"),
            TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Step 1 done."),
        )
        val mergedText = SessionHostApi.appendLiveDeltas(
            snapText,
            listOf(TimelineItem.Chat(id = "u-2", sender = "You", body = "continue")),
        )
        assertEquals(3, mergedText.size)
        assertEquals("continue", (mergedText[2] as TimelineItem.Chat).body)

        val snapImage = listOf<TimelineItem>(
            TimelineItem.Chat(
                id = "u-1",
                sender = "You",
                body = "[Image attached]",
                imageCount = 1,
                attachments = listOf(UserAttachmentUi(kind = "image")),
            ),
            TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Looks good."),
        )
        val mergedImage = SessionHostApi.appendLiveDeltas(
            snapImage,
            listOf(
                TimelineItem.Chat(
                    id = "u-2",
                    sender = "You",
                    body = "[1 attachment]",
                    imageCount = 1,
                    attachments = listOf(UserAttachmentUi(kind = "image")),
                ),
            ),
        )
        assertEquals(3, mergedImage.size)

        // Unanswered user bubble followed only by a system divider still deduplicates.
        val snapUnanswered = listOf<TimelineItem>(
            TimelineItem.Chat(id = "u-1", sender = "You", body = "continue"),
            TimelineItem.SystemDivider(id = "d-1", label = "Context compacted"),
        )
        val mergedUnanswered = SessionHostApi.appendLiveDeltas(
            snapUnanswered,
            listOf(
                TimelineItem.Chat(
                    id = "u-2",
                    sender = "You",
                    body = "continue",
                    imageCount = 1,
                    attachments = listOf(UserAttachmentUi(kind = "image")),
                ),
            ),
        )
        assertEquals(2, mergedUnanswered.size)
        assertEquals(1, (mergedUnanswered[0] as TimelineItem.Chat).attachments.size)
    }

    @Test
    fun steeredAttachmentOnlyPromptDedupesWithoutDroppingUnrelatedQueuedTurns() {
        // Optimistic steered attachment-only turn deduplicates against queued_dispatched and clears steered flag.
        val optimistic = SessionLifecycleReducers.applyOptimisticPromptTurn(
            current = RedstartUiState(sessionId = "s-1"),
            label = "Steering…",
            msgId = "u-opt",
            displayBody = "[Image attached]",
            imageCount = 1,
            clearComposerDraft = true,
            attachments = listOf(UserAttachmentUi(kind = "image", mimeType = "image/png")),
            steered = true,
        )
        val list = optimistic.items.toMutableList()
        assertTrue((list[0] as TimelineItem.Chat).steered)

        ElicitationStateReducers.dedupeAndAppendQueuedPrompt(
            list = list,
            id = "u-q1",
            body = "[1 attachment]",
            attachments = listOf(UserAttachmentUi(kind = "image", mimeType = "image/png")),
        )
        assertEquals(1, list.size)
        assertFalse((list[0] as TimelineItem.Chat).steered)

        // Back-to-back non-steered attachment-only queued prompt still appends separately.
        ElicitationStateReducers.dedupeAndAppendQueuedPrompt(
            list = list,
            id = "u-q2",
            body = "[1 attachment]",
            attachments = listOf(UserAttachmentUi(kind = "image", mimeType = "image/png")),
        )
        assertEquals(2, list.size)

        // Unrelated text prompt must NOT be absorbed by a steered user bubble.
        val afterNativeSteer = mutableListOf<TimelineItem>(
            TimelineItem.Chat(id = "u-1", sender = "You", body = "Fix the typo", steered = true),
            TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Done."),
        )
        ElicitationStateReducers.dedupeAndAppendQueuedPrompt(
            list = afterNativeSteer,
            id = "u-2",
            body = "Run cargo test",
            attachments = listOf(UserAttachmentUi(kind = "file", label = "a.rs")),
        )
        assertEquals(3, afterNativeSteer.size)
        assertTrue((afterNativeSteer[0] as TimelineItem.Chat).attachments.isEmpty())

        // clearSteeredFlag clears steered when native steer / PassThrough finishes normally.
        val cleared = SessionLifecycleReducers.clearSteeredFlag(optimistic, "s-1", "u-opt")
        assertFalse((cleared.items[0] as TimelineItem.Chat).steered)
    }

    @Test
    fun liveUserTextDeltaAppendsDistinctPromptAfterUnansweredHostSeededBubble() {
        val list = mutableListOf<TimelineItem>(
            TimelineItem.Chat(id = "u-1", sender = "You", body = "Check foo"),
        )
        var newTurns = 0
        UserAttachments.appendUserTextDelta(list, "u-2", "Check bar", true) { newTurns += 1 }
        assertEquals(2, list.size)
        assertEquals(1, newTurns)
        assertEquals("Check foo", (list[0] as TimelineItem.Chat).body)
        assertEquals("Check bar", (list[1] as TimelineItem.Chat).body)
        assertTrue((list[1] as TimelineItem.Chat).fromUserChunk)

        // Repeat prompt arriving after the first prompt's echo was already consumed appends a new bubble.
        val repeatList = mutableListOf<TimelineItem>(
            TimelineItem.Chat(id = "u-1", sender = "You", body = "Check foo"),
        )
        UserAttachments.appendUserTextDelta(repeatList, "u-e1", "Check foo", true) {}
        assertEquals(1, repeatList.size)
        UserAttachments.appendUserTextDelta(repeatList, "u-2", "Check foo", true) {}
        assertEquals(2, repeatList.size)

        // Mismatched trailer after attachment-only host-seeded bubble appends a new turn.
        val voiceAfterImage = mutableListOf<TimelineItem>(
            TimelineItem.Chat(
                id = "u-1",
                sender = "You",
                body = "[Image attached]",
                imageCount = 1,
                attachments = listOf(UserAttachmentUi(kind = "image")),
            ),
        )
        UserAttachments.appendUserTextDelta(voiceAfterImage, "u-2", "[Voice clip · 4s]", true) {}
        assertEquals(2, voiceAfterImage.size)
    }
}
