package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SharedMediaTimelineTest {
    @Test
    fun receiveFileImageAppendsInlineSharedMediaWithSpacesAndIgnoresProseMentions() {
        val initial = RedstartUiState(
            sessionId = "s-1",
            cwd = "/repo",
            items = listOf(
                TimelineItem.Chat(
                    id = "a0",
                    sender = "Agent",
                    body = "Saved `shots/Screenshot #1%20preview.png` to workspace.",
                ),
            ),
        )
        val ev = PhoneBridgeEvent.ReceiveFile(
            PendingPhoneFile(
                cwd = "/repo",
                path = "shots/Screenshot #1%20preview.png",
                filename = "Screenshot #1%20preview.png",
                sizeBytes = 4096L,
                label = "Workspace preview",
            ),
        )
        val updated = applyPhoneBridgeEventToState(initial, ev)
        assertNull("Image receive_file should not pop download dialog", updated.pendingPhoneFile)
        assertEquals(2, updated.items.size)
        val item = updated.items[1] as TimelineItem.SharedMedia
        assertEquals("/repo", item.cwd)
        assertEquals("shots/Screenshot #1%20preview.png", item.path)
        assertNotNull("Raw path with spaces/%20 must re-resolve", resolveWorkspaceMediaFile(item.path, item.cwd))

        // Duplicate receive_file for the same path does not double-append.
        assertEquals(2, applyPhoneBridgeEventToState(updated, ev).items.size)

        // Snapshot refresh preserves SharedMedia when prose only mentions the path, and dedupes on real Markdown embed.
        val preserved = SessionHostApi.appendLiveDeltas(
            listOf(TimelineItem.Chat(id = "a1", sender = "Agent", body = "Sent `shots/Screenshot #1%20preview.png`.")),
            listOf(item),
        )
        assertEquals(2, preserved.size)

        val dedupedWithMarkdown = SessionHostApi.appendLiveDeltas(
            listOf(TimelineItem.Chat(id = "a2", sender = "Agent", body = "![Preview](<shots/Screenshot %231%2520preview.png>)")),
            listOf(item),
        )
        assertEquals(1, dedupedWithMarkdown.size)

        // Silent snapshot must still accept completed Agent reply even when SharedMedia was deduplicated out.
        val snapState = SessionForegroundSync.applySilentSnapshot(
            current = updated,
            snapshot = SessionSnapshotUi(
                sessionId = "s-1",
                loadedFromAgent = false,
                shortCircuited = false,
                replaySeq = 1L,
                items = listOf(
                    TimelineItem.Chat(
                        id = "a0",
                        sender = "Agent",
                        body = "Saved `shots/Screenshot #1%20preview.png`.\n\n![Preview](<shots/Screenshot %231%2520preview.png>)",
                    ),
                ),
                plan = emptyList(),
                configOptions = emptyList(),
                activeTurn = null,
                usage = null,
            ),
            hasLocalPrompt = false,
            preFetchPendingKeys = emptySet(),
        )
        assertEquals(1, snapState.items.size)
        assertTrue((snapState.items.single() as TimelineItem.Chat).body.contains("![Preview]"))
    }

    @Test
    fun receiveFileFallsBackToDownloadPromptForNonMediaNullSessionOrOtherWorkspace() {
        val apkEv = PhoneBridgeEvent.ReceiveFile(
            PendingPhoneFile("/repo", "out/redstart.apk", "redstart.apk", 10_000_000L, "Redstart APK"),
        )
        val imgEv = PhoneBridgeEvent.ReceiveFile(
            PendingPhoneFile("/other-repo", "shots/preview.png", "preview.png", 4096L, "Preview"),
        )

        val apkRes = applyPhoneBridgeEventToState(RedstartUiState(sessionId = "s-1", cwd = "/repo"), apkEv)
        assertNotNull(apkRes.pendingPhoneFile)
        assertTrue(apkRes.items.isEmpty())

        val noSessionRes = applyPhoneBridgeEventToState(RedstartUiState(sessionId = null, cwd = "/other-repo"), imgEv)
        assertNotNull(noSessionRes.pendingPhoneFile)
        assertTrue(noSessionRes.items.isEmpty())

        val otherCwdRes = applyPhoneBridgeEventToState(RedstartUiState(sessionId = "s-1", cwd = "/repo"), imgEv)
        assertNotNull(otherCwdRes.pendingPhoneFile)
        assertTrue(otherCwdRes.items.isEmpty())
    }

    @Test
    fun resolveToolMediaTargetHandlesSendFileFlagsAndIgnoresEditDiffs() {
        val withFlags = resolveToolMediaTarget(
            title = "bash",
            kind = "execute",
            detail = "mcp__redstart_server_send_file_to_phone --cwd \"/other\" --label \"Shot\" \"shots/ui.png\"",
            sessionCwd = "/repo",
        )
        assertNotNull(withFlags)
        assertEquals("/other", withFlags?.fetchCwd)
        assertEquals("shots/ui.png", withFlags?.fetchPath)

        val inTitle = resolveToolMediaTarget(
            title = "mcp__redstart_server_send_file_to_phone --path=shots/card.png",
            kind = "execute",
            detail = null,
            sessionCwd = "/repo",
        )
        assertNotNull(inTitle)
        assertEquals("shots/card.png", inTitle?.fetchPath)

        val editDiff = resolveToolMediaTarget(
            title = "Edit SharedMediaTimelineTest.kt",
            kind = "edit",
            detail = "+ mcp__redstart_server_send_file_to_phone \"shots/ui.png\"",
            sessionCwd = "/repo",
        )
        assertNull(editDiff)
    }
}
