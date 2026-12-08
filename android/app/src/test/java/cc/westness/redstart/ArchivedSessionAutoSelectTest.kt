package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import uniffi.redstart_core.SessionInfo

class ArchivedSessionAutoSelectTest {
    @Test
    fun autoSelectSkipsArchivedSessionsAndStartsFreshWhenAllArchived() {
        val archivedSessions = listOf(
            SessionInfo(id = "s-arch-1", title = "Old 1", cwd = "/srv/a"),
            SessionInfo(id = "s-arch-2", title = "Old 2", cwd = "/srv/b"),
        )
        val remoteState = ClientStateUi(
            activeAgentId = "qwen",
            activeSessionId = "s-arch-1",
            activeCwd = "/srv/a",
            lastSessionsByAgent = mapOf("qwen" to "s-arch-1"),
            busySendMode = null,
        )

        val whenAllArchived = HostTargetResolver.resolveConnectTargetSession(
            sessions = archivedSessions,
            remoteState = remoteState,
            currentAgentId = "qwen",
            preferredSessionId = "s-arch-1",
            explicitSessionTarget = false,
            pendingAction = null,
            fallbackCwd = "/srv",
            archivedSessionIds = setOf("s-arch-1", "s-arch-2"),
        )
        assertNull("Should start fresh when agent has only archived sessions", whenAllArchived.targetSession)

        // When an unarchived session exists, auto-select picks it over the archived last-visited one.
        val mixed = archivedSessions + SessionInfo(id = "s-live", title = "Live", cwd = "/srv/live")
        val pickedActive = HostTargetResolver.resolveConnectTargetSession(
            sessions = mixed,
            remoteState = remoteState,
            currentAgentId = "qwen",
            preferredSessionId = "s-arch-1",
            explicitSessionTarget = false,
            pendingAction = null,
            fallbackCwd = "/srv",
            archivedSessionIds = setOf("s-arch-1", "s-arch-2"),
        )
        assertEquals("s-live", pickedActive.targetSession?.id)

        // Explicit selection of an archived session still opens it on demand.
        val explicitArchived = HostTargetResolver.resolveConnectTargetSession(
            sessions = archivedSessions,
            remoteState = remoteState,
            currentAgentId = "qwen",
            preferredSessionId = "s-arch-2",
            explicitSessionTarget = true,
            pendingAction = null,
            fallbackCwd = "/srv",
            archivedSessionIds = setOf("s-arch-1", "s-arch-2"),
        )
        assertEquals("s-arch-2", explicitArchived.targetSession?.id)
    }
}
