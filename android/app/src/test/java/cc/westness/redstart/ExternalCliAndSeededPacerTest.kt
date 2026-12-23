package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.redstart_core.CoreStreamPacer
import uniffi.redstart_core.coreFormatCliResumeCommand

class ExternalCliAndSeededPacerTest {
    @Test
    fun externalCliBannerVisibilityRespectsLiveExternalDismissAndGeneratingState() {
        val base = RedstartUiState(
            sessionId = "ext-1",
            activeAgentId = "omp",
            sessionCatalogMeta = mapOf(
                "ext-1" to SessionCatalogMetaUi(liveState = "live_external"),
                "local-1" to SessionCatalogMetaUi(liveState = "live_local"),
            ),
        )
        assertTrue(shouldShowExternalCliBanner(base, emptySet()))
        assertFalse(shouldShowExternalCliBanner(base, setOf("ext-1")))
        assertFalse(shouldShowExternalCliBanner(base.copy(isGenerating = true), emptySet()))
        assertFalse(shouldShowExternalCliBanner(base.copy(isHandsFreeMode = true), emptySet()))
        assertFalse(shouldShowExternalCliBanner(base.copy(sessionId = "local-1"), emptySet()))
        assertFalse(shouldShowExternalCliBanner(base.copy(sessionId = null), emptySet()))

        val unified = FleetSessionsSnapshotUi(
            selfHostId = "h1",
            selfHostName = "workstation",
            hasMultipleHosts = false,
            hosts = emptyList(),
            agents = emptyList(),
            sessions = listOf(
                UnifiedSessionUi(
                    hostId = "h1",
                    hostName = "workstation",
                    hostWebUrl = "",
                    hostWsUrl = "",
                    isSelf = true,
                    agentId = "omp",
                    agentLabel = "Oh My Pi",
                    sessionId = "ext-unified",
                    title = "Ext",
                    cwd = "/repo",
                    updatedAt = 100L,
                    pinned = false,
                    archived = false,
                    activeTurnLabel = null,
                    liveState = "live_external",
                ),
                UnifiedSessionUi(
                    hostId = "h1",
                    hostName = "workstation",
                    hostWebUrl = "",
                    hostWsUrl = "",
                    isSelf = true,
                    agentId = "omp",
                    agentLabel = "Oh My Pi",
                    sessionId = "local-1",
                    title = "Local",
                    cwd = "/repo",
                    updatedAt = 100L,
                    pinned = false,
                    archived = false,
                    activeTurnLabel = null,
                    liveState = "live_external",
                ),
            ),
        )
        assertTrue(
            shouldShowExternalCliBanner(base.copy(sessionId = "ext-unified"), emptySet(), unified),
        )
        assertFalse(
            shouldShowExternalCliBanner(base.copy(sessionId = "local-1"), emptySet(), unified),
        )
    }

    @Test
    fun coreFormatCliResumeCommandMatchesProtocolRules() {
        assertEquals("agy -r abc-123", coreFormatCliResumeCommand("agy", "abc-123"))
        assertEquals("omp -r sess_1", coreFormatCliResumeCommand("OMP", "sess_1"))
        assertEquals("claude --resume c-9", coreFormatCliResumeCommand("claude-agent-acp", "c-9"))
        assertEquals("codex resume t-2", coreFormatCliResumeCommand("codex-acp", "t-2"))
        assertEquals("agy -r 'a b; rm -rf /'", coreFormatCliResumeCommand("agy", "a b; rm -rf /"))
        assertNull(coreFormatCliResumeCommand("remote_gpu_agy_1a2b", "abc-123"))
        assertNull(coreFormatCliResumeCommand("agy", "abc\nwhoami"))
        assertNull(coreFormatCliResumeCommand("claude", "--dangerously-skip-permissions"))
        assertNull(coreFormatCliResumeCommand("codex", "--dangerously-bypass-approvals-and-sandbox"))
        assertNull(coreFormatCliResumeCommand("agy", "abc\u202Edef"))
        assertNull(coreFormatCliResumeCommand("unknown-agent", "abc"))
        assertNull(formatExternalCliResumeCommand(null, "abc"))
    }

    @Test
    fun seededCoreStreamPacerShowsExistingTextImmediatelyAndPacesOnlyNewDeltas() {
        val existing = "First paragraph already displayed before switching back to this session."
        val pacer = CoreStreamPacer.newSeeded(
            initialTarget = existing,
            initialDisplayedU16 = existing.length.toUInt(),
            isStreaming = true,
            nowMs = 1000uL,
        )
        try {
            assertEquals(existing.length, pacer.displayedLen().toInt())

            val extended = "$existing Newly arriving words streamed live."
            val afterSync = pacer.syncTarget(
                nextText = extended,
                everStreamed = true,
                isStreaming = true,
                nowMs = 1050uL,
            ).toInt()
            assertEquals(existing.length, afterSync)

            val afterStep = pacer.stepFrame(dtSecs = 1.0 / 60.0, nowMs = 1066uL, isStreaming = true).toInt()
            assertTrue(
                "new delta should advance smoothly from existing length without rewinding to 0",
                afterStep in existing.length..extended.length,
            )
        } finally {
            pacer.close()
        }

        val emojiText = "Hi \uD83D\uDE80 world"
        val emojiPacer = CoreStreamPacer.newSeeded(
            initialTarget = emojiText,
            initialDisplayedU16 = 4u,
            isStreaming = true,
            nowMs = 1000uL,
        )
        try {
            assertEquals(3, emojiPacer.displayedLen().toInt())
        } finally {
            emojiPacer.close()
        }
    }
}
