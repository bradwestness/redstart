package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.redstart_core.CoreAgentHubActions
import uniffi.redstart_core.CoreAgentHubCounts
import uniffi.redstart_core.CoreAgentHubNode
import uniffi.redstart_core.CoreAgentHubSnapshot
import uniffi.redstart_core.CoreRailNode
import uniffi.redstart_core.CoreRailNodeKind
import uniffi.redstart_core.CoreRailTrack
import uniffi.redstart_core.CoreRailTrackKind
import uniffi.redstart_core.CoreSemanticRailRow
import uniffi.redstart_core.ServerHandshakeEventInfo

class AgentHubTest {
    @Test
    fun `agentHubKindLabel and agentHubStatusLabel map canonical protocol tokens`() {
        assertEquals("Fork", agentHubKindLabel("fork"))
        assertEquals("Task", agentHubKindLabel("dag_run"))
        assertEquals("Sub-task", agentHubKindLabel("dag_child"))
        assertEquals("Session", agentHubKindLabel("session"))

        assertEquals("Working", agentHubStatusLabel("active_turn"))
        assertEquals("Waiting on sub-tasks", agentHubStatusLabel("waiting_children"))
        assertEquals("Interrupted", agentHubStatusLabel("interrupted"))
        assertEquals("Idle", agentHubStatusLabel("unknown"))
    }

    @Test
    fun `agentHubFilterCount reads snapshot counts per filter tab`() {
        val snap = CoreAgentHubSnapshot(
            generatedAtMs = 1L,
            palette = listOf("#f05a28"),
            counts = CoreAgentHubCounts(
                total = 6u,
                active = 3u,
                waitingChildren = 1u,
                interrupted = 1u,
                forks = 2u,
                dagRuns = 3u,
            ),
            nodes = emptyList(),
            hostCount = 2u,
            reachableHosts = 2u,
        )
        assertEquals(6, agentHubFilterCount(snap, AgentHubFilterTab.ALL))
        assertEquals(3, agentHubFilterCount(snap, AgentHubFilterTab.ACTIVE))
        assertEquals(3, agentHubFilterCount(snap, AgentHubFilterTab.DAG))
        assertEquals(2, agentHubFilterCount(snap, AgentHubFilterTab.FORKS))
        assertEquals(0, agentHubFilterCount(null, AgentHubFilterTab.ALL))
    }

    @Test
    fun `toSemanticRailRowUi maps CoreSemanticRailRow for shared Canvas painter`() {
        val coreRail = CoreSemanticRailRow(
            lanes = 3,
            node = CoreRailNode(lane = 0, colorIdx = 1, kind = CoreRailNodeKind.ROOT),
            tracks = listOf(
                CoreRailTrack(
                    kind = CoreRailTrackKind.OUT_FORK,
                    fromLane = 0,
                    toLane = 1,
                    colorIdx = 2,
                ),
            ),
        )
        val ui = coreRail.toSemanticRailRowUi()
        assertEquals(3, ui.lanes)
        assertEquals(RailNodeKindUi.ROOT, ui.node.kind)
        assertEquals(1, ui.tracks.size)
        assertEquals(RailTrackKindUi.OUT_FORK, ui.tracks[0].kind)
    }

    @Test
    fun `AgentHubSheetUiState fences stale reloads and preserves snapshot on transient failure`() {
        val dagSnap = CoreAgentHubSnapshot(
            generatedAtMs = 2L,
            palette = listOf("#f05a28"),
            counts = CoreAgentHubCounts(2u, 1u, 1u, 0u, 0u, 2u),
            nodes = emptyList(),
            hostCount = 2u,
            reachableHosts = 2u,
        )
        val allSnap = CoreAgentHubSnapshot(
            generatedAtMs = 1L,
            palette = listOf("#f05a28"),
            counts = CoreAgentHubCounts(6u, 3u, 1u, 1u, 2u, 3u),
            nodes = emptyList(),
            hostCount = 2u,
            reachableHosts = 2u,
        )

        val (s1, seq1) = AgentHubSheetUiState().startReload(AgentHubFilterTab.ALL)
        val (s2, seq2) = s1.startReload(AgentHubFilterTab.DAG)
        assertEquals(AgentHubFilterTab.DAG, s2.filter)

        // Newer DAG response arrives first.
        val s3 = s2.applyReloadResult(seq2, dagSnap)
        assertEquals(dagSnap, s3.snapshot)
        assertFalse(s3.loading)
        assertNull(s3.feedback)

        // Stale ALL response (or stale null failure) must be discarded.
        val s4 = s3.applyReloadResult(seq1, allSnap)
        assertEquals(dagSnap, s4.snapshot)
        val s5 = s4.applyReloadResult(seq1, null)
        assertEquals(dagSnap, s5.snapshot)
        assertNull(s5.feedback)

        // Current reload fails transiently: existing snapshot is preserved and error banner shown.
        val (s6, seq3) = s5.startReload(AgentHubFilterTab.DAG)
        val s7 = s6.applyReloadResult(seq3, null)
        assertEquals(dagSnap, s7.snapshot)
        assertFalse(s7.loading)
        assertNotNull(s7.feedback)

        // Next successful reload clears the transient load error banner.
        val (s8, seq4) = s7.startReload(AgentHubFilterTab.ALL)
        val s9 = s8.applyReloadResult(seq4, allSnap)
        assertEquals(allSnap, s9.snapshot)
        assertNull(s9.feedback)
    }

    @Test
    fun `AgentHubSheetUiState tracks independent busyNodeIds and invalidates pending nav on dismiss`() {
        val base = AgentHubSheetUiState()
        val bothBusy = base.markNodeBusy("node-a").markNodeBusy("node-b")
        assertTrue("node-a" in bothBusy.busyNodeIds)
        assertTrue("node-b" in bothBusy.busyNodeIds)

        val onlyB = bothBusy.clearNodeBusy("node-a")
        assertFalse("node-a" in onlyB.busyNodeIds)
        assertTrue("node-b" in onlyB.busyNodeIds)

        val (navState, epoch1) = onlyB.bumpNavEpoch()
        val dismissed = navState.invalidatePending()
        assertFalse(dismissed.navEpoch == epoch1)
        assertFalse(dismissed.loading)
    }

    @Test
    fun `effectiveTopBarAttentionCounts merges remote fleet blocking and unread items`() {
        val local = AttentionCountsUi(total = 1, unreadTurns = 1)
        val remotePerm = FleetAttentionItemUi(
            hostId = "peer-gpu",
            hostName = "gpu-box",
            hostWebUrl = "https://gpu-box.ts.net",
            hostWsUrl = "wss://gpu-box.ts.net/acp",
            isSelf = false,
            item = AttentionItemUi(
                id = "perm-1",
                kind = AttentionKind.PERMISSION,
                priority = 1,
                agentId = "claude",
                agentLabel = "Claude",
                sessionId = "s-9",
                sessionTitle = "GPU train",
                cwd = "/srv/ml",
                scheduleName = null,
                summary = "Approve bash",
                status = null,
                createdAtMs = 1L,
            ),
        )
        val selfDup = remotePerm.copy(hostId = "self", isSelf = true)
        val combined = effectiveTopBarAttentionCounts(
            local = local,
            fleet = FleetUiState(inboxItems = listOf(selfDup, remotePerm, remotePerm)),
        )
        assertEquals(2, combined.total)
        assertEquals(1, combined.permissions)
        assertEquals(1, combined.unreadTurns)
        assertEquals(1, combined.blockingCount)
    }

    @Test
    fun `resolveAgentHubSelfIdentity recognizes server hostId from handshake, saved profile, and wsUrl`() {
        val handshake = ServerHandshakeEventInfo(
            serverVersion = "0.10.0",
            serverApiVersion = 1u,
            minClientApiVersion = 1u,
            clientApiVersion = 1u,
            minServerApiVersion = 1u,
            capabilities = listOf("version_handshake"),
            hostOs = "linux",
            hostId = "srv-uuid-local",
            hostName = "workstation",
            tailnetDnsName = "workstation.ts.net",
            legacyUnversioned = false,
            supportsSelfUpdate = false,
            compatibility = uniffi.redstart_core.ServerCompatibilityKind.COMPATIBLE,
            message = null,
        )
        val stateWithHandshake = RedstartUiState(
            activeHostId = "profile-local-uuid",
            url = "wss://workstation.ts.net/acp",
            serverHandshake = handshake,
            savedHosts = listOf(
                SavedHostProfile(
                    id = "profile-local-uuid",
                    serverHostId = "srv-uuid-saved",
                    name = "workstation",
                    baseUrl = "wss://workstation.ts.net/acp",
                    defaultCwd = ".",
                ),
            ),
        )
        val selfId = resolveAgentHubSelfIdentity(stateWithHandshake)
        assertEquals("srv-uuid-local", selfId.activeServerHostId)

        val localNode = CoreAgentHubNode(
            nodeId = "session:s-1",
            parentIds = emptyList(),
            kind = "session",
            status = "active_turn",
            title = "Local Session",
            subtitle = null,
            agentId = "agy",
            sessionId = "s-1",
            runId = null,
            hostId = "srv-uuid-local",
            hostName = "workstation",
            hostWebUrl = "https://workstation.ts.net",
            hostWsUrl = "ws://127.0.0.1:8787/acp",
            cwd = "/repo",
            role = null,
            updatedAt = 100L,
            depth = 0u,
            telemetry = null,
            actions = CoreAgentHubActions(true, true, true, false, false, true),
            rail = CoreSemanticRailRow(
                lanes = 1,
                node = CoreRailNode(0, 0, CoreRailNodeKind.ROOT),
                tracks = emptyList(),
            ),
        )
        assertTrue(selfId.isSelfNode(localNode.hostId, localNode.hostWsUrl))
        assertNull(selfId.remoteHostIdFor(localNode))

        // Remote peer node must be classified as remote.
        val remoteNode = localNode.copy(
            nodeId = "peer:mesh-gpu:session:s-2",
            hostId = "mesh-gpu",
            hostName = "gpu-box",
            hostWsUrl = "wss://gpu-box.ts.net/acp",
            hostWebUrl = "https://gpu-box.ts.net",
        )
        assertFalse(selfId.isSelfNode(remoteNode.hostId, remoteNode.hostWsUrl))
        assertEquals("mesh-gpu", selfId.remoteHostIdFor(remoteNode))

        // Fallback to SavedHostProfile.serverHostId and same-host wsUrl when handshake is absent.
        val stateNoHandshake = stateWithHandshake.copy(serverHandshake = null)
        val fallbackId = resolveAgentHubSelfIdentity(stateNoHandshake)
        assertEquals("srv-uuid-saved", fallbackId.activeServerHostId)
        assertTrue(fallbackId.isSelfNode("srv-uuid-saved", null))
        assertTrue(fallbackId.isSelfNode("unknown-id", "wss://workstation.ts.net/acp/agy"))
        assertTrue(fallbackId.isSelfNode("self", null))
        assertFalse(fallbackId.isSelfNode("mesh-gpu", "wss://gpu-box.ts.net/acp"))
    }
}
