package cc.westness.redstart

import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.redstart_core.PromptAudioAttachment
import uniffi.redstart_core.PromptResourceAttachment

@RunWith(RobolectricTestRunner::class)
class UserAttachmentsTest {
    @Test
    fun parsesSnapshotAttachmentsAndPreservesOnReload() {
        val snap = SessionHostApi.parseSnapshotJson(
            JSONObject(
                """
                {
                  "session_id": "s-1",
                  "items": [
                    {
                      "id": "u-1",
                      "kind": "user",
                      "body": "make links clickable",
                      "attachments": [
                        { "kind": "image", "mime_type": "image/png" },
                        { "kind": "file", "label": "spec.pdf", "mime_type": "application/pdf" }
                      ]
                    }
                  ]
                }
                """.trimIndent(),
            ),
            fallbackSessionId = "s-1",
        )
        assertEquals(1, snap.items.size)
        val user = snap.items[0] as TimelineItem.Chat
        assertEquals("make links clickable", user.body)
        assertEquals(1, user.imageCount)
        assertEquals(2, user.attachments.size)
        assertEquals("image", user.attachments[0].kind)
        assertEquals("spec.pdf", user.attachments[1].label)

        val chips = UserAttachments.summarizeChips(user.attachments)
        assertEquals(listOf("1 image attached", "spec.pdf"), chips.map { it.text })
    }

    @Test
    fun composerExtractionCoversImagesAudioAndResources() {
        val atts = UserAttachments.fromComposer(
            images = listOf(
                PendingImageAttachment(
                    mimeType = "image/png",
                    dataBase64 = "AAA",
                    previewBytes = byteArrayOf(),
                    label = "shot.png",
                ),
            ),
            audioClip = RecordedAudioClip(
                attachment = PromptAudioAttachment(mimeType = "audio/webm", dataBase64 = "BBB"),
                durationMs = 4_200L,
            ),
            resources = listOf(
                PromptResourceAttachment(
                    uri = "attachment://my%20file.rs",
                    name = null,
                    mimeType = "text/plain",
                    text = "fn main() {}",
                ),
            ),
        )
        assertEquals(listOf("image", "audio", "file"), atts.map { it.kind })
        assertEquals("my file.rs", atts[2].label)
    }

    @Test
    fun legacyBodyInferenceAndDisplayStrippingMatchWebUi() {
        val (inlineText, inlineAtts) = UserAttachments.resolveForDisplay(
            body = "Does Android support dots?[Image attached]",
            attachments = emptyList(),
            legacyImageCount = 0,
        )
        assertEquals("Does Android support dots?", inlineText)
        assertEquals(1, inlineAtts.size)
        assertEquals("image", inlineAtts[0].kind)

        val (imgOnlyText, imgOnlyAtts) = UserAttachments.resolveForDisplay(
            body = "[Image attached]",
            attachments = listOf(UserAttachmentUi(kind = "image")),
            legacyImageCount = 1,
        )
        assertEquals("", imgOnlyText)
        assertEquals(1, imgOnlyAtts.size)

        val (uploadedText, uploadedAtts) = UserAttachments.resolveForDisplay(
            body = "Check this\n[Attached file: .redstart/uploads/report.pdf (application/pdf)]",
            attachments = emptyList(),
            legacyImageCount = 0,
        )
        assertEquals("Check this", uploadedText)
        assertEquals("report.pdf", uploadedAtts.single().label)
    }

    @Test
    fun liveUserEchoAndQueuedDispatchPreserveAttachments() {
        val list = mutableListOf<TimelineItem>(
            TimelineItem.Chat(
                id = "u-1",
                sender = "You",
                body = "Check screenshot",
                imageCount = 1,
                attachments = listOf(UserAttachmentUi(kind = "image", mimeType = "image/png")),
            ),
        )
        UserAttachments.appendUserTextDelta(
            list = list,
            newId = "u-2",
            text = "Check screenshot",
            dedupeLiveEcho = true,
            onNewUserTurn = {},
        )
        assertEquals(1, list.size)
        assertEquals("Check screenshot", (list[0] as TimelineItem.Chat).body)
        assertEquals(1, (list[0] as TimelineItem.Chat).attachments.size)

        val queuedList = mutableListOf<TimelineItem>()
        ElicitationStateReducers.dedupeAndAppendQueuedPrompt(
            list = queuedList,
            id = "q-1",
            body = "Follow up",
            attachments = UserAttachments.parseJsonArray(
                JSONArray("""[{"kind":"image"},{"kind":"image"}]"""),
            ),
        )
        assertEquals(1, queuedList.size)
        val qChat = queuedList[0] as TimelineItem.Chat
        assertEquals(2, qChat.imageCount)
        assertEquals(2, qChat.attachments.size)
        assertTrue(UserAttachments.summarizeChips(qChat.attachments).single().text == "2 images attached")

        // Back-to-back attachment-only queued prompts must not collide.
        val attOnlyList = mutableListOf<TimelineItem>(
            TimelineItem.Chat(
                id = "q-a",
                sender = "You",
                body = "[1 attachment]",
                imageCount = 1,
                attachments = listOf(UserAttachmentUi(kind = "image")),
            ),
        )
        ElicitationStateReducers.dedupeAndAppendQueuedPrompt(
            list = attOnlyList,
            id = "q-b",
            body = "[1 attachment]",
            attachments = listOf(UserAttachmentUi(kind = "file", label = "a.pdf")),
        )
        assertEquals(2, attOnlyList.size)
        assertEquals("", UserAttachments.stripAttachmentTrailers("[2 attachments]"))
        assertEquals(null, UserAttachments.labelFromUri("/"))
        assertTrue(UserAttachments.inferLegacyFromBody("[Attached   ]").isEmpty())
    }

    @Test
    fun multiChunkUserEchoSuppressedWhileRemoteChunksCoalesce() {
        val optimistic = mutableListOf<TimelineItem>(
            TimelineItem.Chat(
                id = "u-opt",
                sender = "You",
                body = "Describe this",
                imageCount = 1,
                attachments = listOf(UserAttachmentUi(kind = "image", mimeType = "image/png")),
            ),
        )
        UserAttachments.appendUserTextDelta(optimistic, "u-e1", "Describe ", true) {}
        UserAttachments.appendUserTextDelta(optimistic, "u-e2", "this", true) {}
        assertEquals(1, optimistic.size)
        assertEquals("Describe this", (optimistic[0] as TimelineItem.Chat).body)

        // Remote prompt arriving via user_message_chunk after an agent reply coalesces multi-chunk text.
        val remote = mutableListOf<TimelineItem>(
            TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Ready."),
        )
        UserAttachments.appendUserTextDelta(remote, "u-r1", "Remote ", true) {}
        UserAttachments.appendUserTextDelta(remote, "u-r2", "prompt", true) {}
        assertEquals(2, remote.size)
        assertEquals("Remote prompt", (remote[1] as TimelineItem.Chat).body)
    }

    @Test
    fun resourceOnlyDisplayBodyStripsCleanlyAndMatchesServerFormat() {
        val res = PromptResourceAttachment(
            uri = "attachment://notes.md",
            name = "notes.md",
            mimeType = "text/markdown",
            text = "# hi",
        )
        val body = SessionHistoryReconciler.buildPromptDisplayBody(
            trimmed = "",
            audioClip = null,
            images = emptyList(),
            resources = listOf(res),
        )
        assertEquals("[Attached attachment://notes.md]", body)
        val (displayText, chips) = UserAttachments.resolveForDisplay(
            body = body,
            attachments = listOf(UserAttachmentUi(kind = "file", label = "notes.md")),
            legacyImageCount = 0,
        )
        assertEquals("", displayText)
        assertEquals(listOf("notes.md"), chips.map { it.label })
    }

    @Test
    fun appendLiveDeltasDeduplicatesInFlightTurnAlreadyInSnapshot() {
        val snapshotItems = listOf<TimelineItem>(
            TimelineItem.Chat(
                id = "u-1",
                sender = "You",
                body = "Check this",
                imageCount = 1,
                attachments = listOf(UserAttachmentUi(kind = "image")),
            ),
            TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Looking at it"),
        )
        val liveDeltas = listOf<TimelineItem>(
            TimelineItem.Chat(
                id = "u-live",
                sender = "You",
                body = "Check this",
                imageCount = 1,
                attachments = listOf(UserAttachmentUi(kind = "image")),
            ),
            TimelineItem.Chat(id = "a-live", sender = "Agent", body = "Looking at it now."),
        )
        val merged = SessionHostApi.appendLiveDeltas(snapshotItems, liveDeltas)
        assertEquals(2, merged.size)
        assertEquals("Looking at it now.", (merged[1] as TimelineItem.Chat).body)

        // Distinct follow-up turn with same prompt text is NOT collapsed.
        val prior = listOf<TimelineItem>(
            TimelineItem.Chat(id = "u-1", sender = "You", body = "continue"),
            TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Step 1 done."),
        )
        val next = listOf<TimelineItem>(
            TimelineItem.Chat(id = "u-2", sender = "You", body = "continue"),
            TimelineItem.Chat(id = "a-2", sender = "Agent", body = "Step 2 started."),
        )
        val mergedNext = SessionHostApi.appendLiveDeltas(prior, next)
        assertEquals(4, mergedNext.size)
    }

    @Test
    fun silentSnapshotAllowsVoiceTrailerShorteningAndHydratesAttachmentsWhileBlockingStaleDrop() {
        val voiceCurrent = RedstartUiState(
            sessionId = "s-voice",
            items = listOf(
                TimelineItem.Chat(
                    id = "u-1",
                    sender = "You",
                    body = "[Voice clip · 12s]",
                    attachments = listOf(UserAttachmentUi(kind = "audio")),
                ),
                TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Checking..."),
            ),
        )
        val voiceSnapshot = SessionSnapshotUi(
            sessionId = "s-voice",
            loadedFromAgent = true,
            shortCircuited = false,
            replaySeq = 2L,
            items = listOf(
                TimelineItem.Chat(
                    id = "u-1",
                    sender = "You",
                    body = "[Voice clip]",
                    attachments = listOf(UserAttachmentUi(kind = "audio")),
                ),
                TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Done: full answer"),
            ),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = null,
        )
        val voiceUpdated = SessionForegroundSync.applySilentSnapshot(voiceCurrent, voiceSnapshot, hasLocalPrompt = false)
        assertEquals("Done: full answer", (voiceUpdated.items[1] as TimelineItem.Chat).body)

        // Remote prompt initially received via UserTextDelta (text-only) gets hydrated when snapshot brings attachments.
        val remoteCurrent = RedstartUiState(
            sessionId = "s-remote",
            items = listOf(TimelineItem.Chat(id = "u-1", sender = "You", body = "Check this")),
        )
        val remoteSnapshot = SessionSnapshotUi(
            sessionId = "s-remote",
            loadedFromAgent = true,
            shortCircuited = false,
            replaySeq = 3L,
            items = listOf(
                TimelineItem.Chat(
                    id = "u-1",
                    sender = "You",
                    body = "Check this",
                    imageCount = 1,
                    attachments = listOf(UserAttachmentUi(kind = "image", mimeType = "image/png")),
                ),
            ),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = null,
        )
        val remoteHydrated = SessionForegroundSync.applySilentSnapshot(remoteCurrent, remoteSnapshot, hasLocalPrompt = false)
        assertEquals(1, (remoteHydrated.items[0] as TimelineItem.Chat).attachments.size)

        // Equal-length stale snapshot missing optimistic user attachments must NOT clobber them.
        val optimisticCurrent = RedstartUiState(
            sessionId = "s-stale",
            items = listOf(
                TimelineItem.Chat(
                    id = "u-1",
                    sender = "You",
                    body = "Check this",
                    imageCount = 1,
                    attachments = listOf(UserAttachmentUi(kind = "image", mimeType = "image/png")),
                ),
                TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Working"),
            ),
        )
        val staleMissingAtt = SessionSnapshotUi(
            sessionId = "s-stale",
            loadedFromAgent = true,
            shortCircuited = false,
            replaySeq = 4L,
            items = listOf(
                TimelineItem.Chat(id = "u-1", sender = "You", body = "Check this"),
                TimelineItem.Chat(id = "a-1", sender = "Agent", body = "Working on it"),
            ),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = null,
        )
        val kept = SessionForegroundSync.applySilentSnapshot(optimisticCurrent, staleMissingAtt, hasLocalPrompt = false)
        assertEquals(1, (kept.items[0] as TimelineItem.Chat).attachments.size)
        assertEquals("Working", (kept.items[1] as TimelineItem.Chat).body)
    }

    @Test
    fun replayBufferSuppressesEchoOnBufferedQueuedPromptWhileCoalescingRemoteChunks() {
        val state = MutableStateFlow(RedstartUiState(sessionId = "s-buf"))
        val replayBuffer = ReplayBufferCoordinator()
        replayBuffer.begin("s-buf")

        // Queued prompt dispatched into replayBuffer while /open is in flight.
        replayBuffer.mutateTimeline(
            state = state,
            eventSessionId = "s-buf",
            mutator = { list ->
                ElicitationStateReducers.dedupeAndAppendQueuedPrompt(
                    list = list,
                    id = "u-q1",
                    body = "Check this",
                    attachments = listOf(UserAttachmentUi(kind = "image", mimeType = "image/png")),
                )
            },
        )
        // Live echo arrives while still buffering (dedupeLiveEcho = true).
        replayBuffer.mutateTimeline(
            state = state,
            eventSessionId = "s-buf",
            mutator = { list ->
                UserAttachments.appendUserTextDelta(list, "u-echo", "Check this", true) {}
            },
        )
        val snapshot = SessionSnapshotUi(
            sessionId = "s-buf",
            loadedFromAgent = true,
            shortCircuited = false,
            replaySeq = 1L,
            items = listOf(
                TimelineItem.Chat(
                    id = "u-snap",
                    sender = "You",
                    body = "Check this",
                    imageCount = 1,
                    attachments = listOf(UserAttachmentUi(kind = "image", mimeType = "image/png")),
                ),
            ),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = null,
        )
        val committed = replayBuffer.commitSnapshotItems(state, "s-buf", snapshot) { true }
        assertEquals(1, committed?.size)
        assertEquals("Check this", (committed?.get(0) as TimelineItem.Chat).body)

        // Fresh multi-chunk UserTextDelta arriving while buffering still coalesces.
        replayBuffer.begin("s-buf")
        replayBuffer.mutateTimeline(state = state, eventSessionId = "s-buf", mutator = { list ->
            UserAttachments.appendUserTextDelta(list, "u-r1", "Part 1 ", true) {}
        })
        replayBuffer.mutateTimeline(state = state, eventSessionId = "s-buf", mutator = { list ->
            UserAttachments.appendUserTextDelta(list, "u-r2", "Part 2", true) {}
        })
        val committedRemote = replayBuffer.commitSnapshotItems(
            state,
            "s-buf",
            snapshot.copy(items = emptyList()),
        ) { true }
        assertEquals(1, committedRemote?.size)
        assertEquals("Part 1 Part 2", (committedRemote?.get(0) as TimelineItem.Chat).body)
    }
}
