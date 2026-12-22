package cc.westness.redstart

import android.content.Context
import android.os.Looper
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import uniffi.redstart_core.SessionInfo
import java.util.concurrent.atomic.AtomicLong

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class CatalogRevTrackerTest {
    @Test
    fun monotonicCatalogAndSnapshotRevisionGating() {
        val tracker = CatalogRevTracker()
        assertTrue(tracker.acceptCatalogRev(5L))
        assertFalse(tracker.acceptCatalogRev(4L))
        assertTrue(tracker.acceptCatalogRev(5L))
        assertTrue(tracker.acceptCatalogRev(9L))
        // Legacy server without catalog_rev (0) is always accepted.
        assertTrue(tracker.acceptCatalogRev(0L))

        tracker.beginSnapshotSession("s1")
        assertTrue(tracker.acceptSnapshotRev("s1", 10L))
        assertFalse(tracker.acceptSnapshotRev("s1", 9L))
        assertTrue(tracker.acceptSnapshotRev("s1", 10L))
        // Switching sessions resets snapshot revision floor.
        tracker.beginSnapshotSession("s2")
        assertTrue(tracker.acceptSnapshotRev("s2", 2L))

        // Reconnect reset clears all watermarks so server restart (rev=1) is accepted.
        tracker.reset()
        assertTrue(tracker.acceptCatalogRev(1L))
        assertTrue(tracker.acceptSnapshotRev("s1", 1L))
    }

    @Test
    fun pushEvaluationDeduplicatesStaleRevsAndClassifiesReasons() {
        val tracker = CatalogRevTracker()
        val d1 = tracker.evaluatePush(10L, "session_created")
        assertFalse(d1.stale)
        assertTrue(d1.shouldRefreshCatalog)
        assertTrue(d1.shouldRefreshFleet)
        assertFalse(d1.shouldSyncActiveTurns)
        assertFalse(d1.shouldRefreshAttention)

        val dStale = tracker.evaluatePush(9L, "session_created")
        assertTrue(dStale.stale)
        assertFalse(dStale.shouldRefreshCatalog)
        assertFalse(dStale.shouldRefreshFleet)

        assertTrue(tracker.acceptCatalogRev(15L))
        val dCatalogAppliedOnly = tracker.evaluatePush(14L, "meta_updated")
        assertFalse(dCatalogAppliedOnly.stale)
        assertFalse(dCatalogAppliedOnly.shouldRefreshCatalog)
        assertTrue(dCatalogAppliedOnly.shouldRefreshFleet)

        assertTrue(tracker.acceptFleetRev(15L))
        val dAlreadyApplied = tracker.evaluatePush(15L, "meta_updated")
        assertFalse(dAlreadyApplied.stale)
        assertFalse(dAlreadyApplied.shouldRefreshCatalog)
        assertFalse(dAlreadyApplied.shouldRefreshFleet)

        val dTurn = tracker.evaluatePush(16L, "turn_started")
        assertFalse(dTurn.stale)
        assertTrue(dTurn.shouldRefreshCatalog)
        assertTrue(dTurn.shouldRefreshFleet)
        assertTrue(dTurn.shouldSyncActiveTurns)
        assertTrue(dTurn.shouldRefreshAttention)
    }

    @Test
    fun parseAndApplyOptimisticDeltasForCreatedAndMetaUpdated() {
        val createdDelta = CatalogRevTracker.parseSessionDelta(
            """{"session_id":"s-fresh","cwd":"/repo/redstart","updated_at":1765630000,"live_state":"live_local"}""",
        )
        assertNotNull(createdDelta)
        val initial = RedstartUiState(activeAgentId = "claude", cwd = "/home/user")
        val afterCreate = CatalogRevTracker.applyOptimisticDelta(
            initial,
            reason = "session_created",
            agentId = "claude",
            hostId = null,
            delta = createdDelta!!,
        )
        assertEquals(listOf("s-fresh"), afterCreate.sessions.map { it.id })
        assertEquals("live_local", afterCreate.sessionCatalogMeta["s-fresh"]?.liveState)

        // Different agent's session_created does not pollute current agent's list.
        val ignoredOtherAgent = CatalogRevTracker.applyOptimisticDelta(
            initial,
            reason = "session_created",
            agentId = "codex",
            hostId = null,
            delta = createdDelta,
        )
        assertTrue(ignoredOtherAgent.sessions.isEmpty())

        val metaDelta = CatalogRevTracker.parseSessionDelta(
            """{"session_id":"s-fresh","title":"Renamed","pinned":true,"archived":false}""",
        )
        assertNotNull(metaDelta)
        val afterMeta = CatalogRevTracker.applyOptimisticDelta(
            afterCreate,
            reason = "meta_updated",
            agentId = null,
            hostId = null,
            delta = metaDelta!!,
        )
        assertTrue("s-fresh" in afterMeta.pinnedSessionIds)
        assertFalse("s-fresh" in afterMeta.archivedSessionIds)
        assertEquals("Renamed", afterMeta.sessions.first().title)
    }

    @Test
    fun parsersExtractAdditiveCatalogRevAndModalStateDropsStaleFleetSnapshots() {
        val cat = SessionHostApi.parseCatalogJson(
            JSONObject("""{"agent_id":"claude","catalog_rev":18,"sessions":[],"active_turns":[]}"""),
        )
        assertEquals(18L, cat.catalogRev)

        val snap = SessionHostApi.parseSnapshotJson(
            JSONObject("""{"session_id":"s1","catalog_rev":22,"loaded_from_agent":true,"items":[]}"""),
            "s1",
        )
        assertEquals(22L, snap.catalogRev)

        val fleetNew = UnifiedMenuApi.parseFleetSessionsSnapshot(
            JSONObject("""{"self_host_id":"h1","self_host_name":"bazzite","catalog_rev":30,"hosts":[],"agents":[],"sessions":[],"errors":[]}"""),
        )
        assertEquals(30L, fleetNew.catalogRev)

        val fleetStale = UnifiedMenuApi.parseFleetSessionsSnapshot(
            JSONObject("""{"self_host_id":"h1","self_host_name":"bazzite","catalog_rev":29,"hosts":[],"agents":[],"sessions":[],"errors":[]}"""),
        )
        val liveEpoch = AtomicLong(1L)
        val tracker = CatalogRevTracker(liveEpoch::get)
        val modals = RedstartModalState(UnifiedFilterTab.RECENT, catalogRevTracker = tracker)
        val gen = modals.unifiedFetchGen
        assertTrue(modals.applyFetchedUnifiedSnapshot(gen, fleetNew, expectedEpoch = 1L))
        assertFalse(modals.applyFetchedUnifiedSnapshot(gen, fleetStale, expectedEpoch = 1L))
        assertEquals(30L, modals.unifiedSnapshot?.catalogRev)

        // Resetting tracker on reconnect bumps epoch, clears fleet rev, and accepts rev=1.
        liveEpoch.set(2L)
        tracker.reset(2L)
        val fleetRestarted = fleetNew.copy(catalogRev = 1L)
        assertFalse(modals.applyFetchedUnifiedSnapshot(gen, fleetNew.copy(catalogRev = 50L), expectedEpoch = 1L))
        assertTrue(modals.applyFetchedUnifiedSnapshot(gen, fleetRestarted, expectedEpoch = 2L))
        assertEquals(1L, modals.unifiedSnapshot?.catalogRev)
    }

    @Test
    fun inFlightFleetSnapshotFromSupersededEpochCannotPoisonPostRestartWatermark() = runBlocking {
        val liveEpoch = AtomicLong(1L)
        val tracker = CatalogRevTracker(liveEpoch::get)
        val modals = RedstartModalState(UnifiedFilterTab.RECENT, catalogRevTracker = tracker)

        val makeFleet = { rev: Long ->
            FleetSessionsSnapshotUi(
                selfHostId = "h1",
                selfHostName = "bazzite",
                hasMultipleHosts = false,
                hosts = emptyList(),
                agents = emptyList(),
                sessions = emptyList(),
                errors = emptyList(),
                catalogRev = rev,
            )
        }

        // Seed epoch 1 at catalog_rev=30.
        modals.refreshUnifiedSnapshot("wss://bazzite.ts.net/acp", null) { _, _, _ -> makeFleet(30L) }
        assertEquals(30L, modals.unifiedSnapshot?.catalogRev)

        // Start an in-flight /api/fleet/sessions request during epoch 1.
        val started = CompletableDeferred<Unit>()
        val gate = CompletableDeferred<FleetSessionsSnapshotUi?>()
        val staleJob = async {
            modals.refreshUnifiedSnapshot("wss://bazzite.ts.net/acp", null) { _, _, _ ->
                started.complete(Unit)
                gate.await()
            }
        }
        started.await()

        // Server restarts and Android reconnects in epoch 2 (even without Compose observing disconnect).
        liveEpoch.set(2L)
        tracker.reset(2L)

        // Pre-restart epoch 1 response arrives with catalog_rev=50: must be dropped, not poison epoch 2.
        gate.complete(makeFleet(50L))
        staleJob.await()
        assertEquals(30L, modals.unifiedSnapshot?.catalogRev)

        // Post-restart epoch 2 response arrives with catalog_rev=1: accepted cleanly.
        modals.refreshUnifiedSnapshot("wss://bazzite.ts.net/acp", null) { _, _, _ -> makeFleet(1L) }
        assertEquals(1L, modals.unifiedSnapshot?.catalogRev)
    }

    @Test
    fun sessionRefreshCoordinatorDropsStaleCatalogRev() {
        val tracker = CatalogRevTracker()
        val fresh = SessionCatalogUi(
            agentId = "claude",
            sessions = listOf(SessionInfo(id = "s-new", title = "New", cwd = "/a")),
            pinnedIds = emptySet(),
            archivedIds = emptySet(),
            activeTurns = emptyMap(),
            catalogRev = 12L,
        )
        val stale = fresh.copy(
            sessions = listOf(SessionInfo(id = "s-old", title = "Old", cwd = "/a")),
            catalogRev = 11L,
        )
        assertTrue(tracker.acceptCatalogRev(fresh.catalogRev))
        assertFalse(tracker.acceptCatalogRev(stale.catalogRev))
    }

    @Test
    fun resetWithNewEpochRejectsSupersededEpochPoisoningAcrossAllWatermarks() {
        val liveEpoch = AtomicLong(1L)
        val tracker = CatalogRevTracker(liveEpoch::get)
        assertTrue(tracker.acceptCatalogRev(42L, expectedEpoch = 1L))
        assertTrue(tracker.acceptFleetRev(41L, expectedEpoch = 1L))
        assertTrue(tracker.acceptSnapshotRev("s1", 40L, expectedEpoch = 1L))
        assertFalse(tracker.evaluatePush(42L, "meta_updated", expectedEpoch = 1L).stale)

        // Advance to epoch 2 (reconnect / host switch).
        liveEpoch.set(2L)
        tracker.reset(2L)

        // Superseded epoch 1 late responses and pushes must be dropped without poisoning epoch 2.
        assertFalse(tracker.acceptCatalogRev(99L, expectedEpoch = 1L))
        assertFalse(tracker.acceptFleetRev(99L, expectedEpoch = 1L))
        assertFalse(tracker.acceptSnapshotRev("s1", 99L, expectedEpoch = 1L))
        assertTrue(tracker.evaluatePush(99L, "session_created", expectedEpoch = 1L).stale)

        // Epoch 2 restarted server starting at rev=1 must be accepted cleanly.
        assertTrue(tracker.acceptCatalogRev(1L, expectedEpoch = 2L))
        assertTrue(tracker.acceptFleetRev(1L, expectedEpoch = 2L))
        assertTrue(tracker.acceptSnapshotRev("s1", 2L, expectedEpoch = 2L))
        val push = tracker.evaluatePush(3L, "turn_started", expectedEpoch = 2L)
        assertFalse(push.stale)
        assertTrue(push.shouldRefreshCatalog)
        assertTrue(push.shouldSyncActiveTurns)

        // Superseded epoch 1 beginSnapshotSession must NOT wipe epoch 2's snapshot watermark.
        tracker.beginSnapshotSession("s1", expectedEpoch = 1L)
        assertFalse(tracker.acceptSnapshotRev("s1", 1L, expectedEpoch = 2L))
        assertTrue(tracker.acceptSnapshotRev("s1", 2L, expectedEpoch = 2L))
    }

    @Test
    fun connectionCoordinatorResetsCatalogRevTrackerOnHostSwitchAndReconnect() {
        val app = RuntimeEnvironment.getApplication()
        val prefs = app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE)
        prefs.edit().clear().commit()
        val hostA = SavedHostProfile(
            id = "host-a",
            name = "Host A",
            baseUrl = "wss://host-a.tail123.ts.net/acp",
            token = "TOK_A",
            defaultCwd = "/srv/a",
        )
        val hostB = SavedHostProfile(
            id = "host-b",
            name = "Host B",
            baseUrl = "wss://host-b.tail123.ts.net/acp",
            token = "TOK_B",
            defaultCwd = "/srv/b",
        )
        HostProfileStore.saveRegistry(prefs, HostRegistryState(activeHostId = hostA.id, hosts = listOf(hostA, hostB)))

        val prevFg = TurnActionBridge.isAppInForeground
        val vm = RedstartViewModel(app)
        try {
            val epoch1 = vm.rt.connectionEpoch.incrementAndGet()
            vm.rt.catalogRevTracker.reset(epoch1)
            assertTrue(vm.rt.catalogRevTracker.acceptCatalogRev(50L, expectedEpoch = epoch1))
            assertTrue(vm.rt.catalogRevTracker.acceptFleetRev(50L, expectedEpoch = epoch1))
            assertFalse(vm.rt.catalogRevTracker.evaluatePush(50L, "meta_updated", expectedEpoch = epoch1).stale)

            // Switching to Host B resets CatalogRevTracker synchronously during connect setup.
            vm.connection.connectInternal(
                HostConnectParams(
                    url = hostB.baseUrl,
                    cwd = hostB.defaultCwd,
                    token = hostB.token,
                    hostName = hostB.name,
                    targetHostId = hostB.id,
                    quietFailure = true,
                ),
            )
            val epoch2 = vm.rt.connectionEpoch.get()
            assertTrue(epoch2 > epoch1)
            // Late epoch1 responses cannot poison Host B's freshly reset watermarks.
            assertFalse(vm.rt.catalogRevTracker.acceptCatalogRev(60L, expectedEpoch = epoch1))
            assertFalse(vm.rt.catalogRevTracker.acceptFleetRev(60L, expectedEpoch = epoch1))
            // Host B starts at rev=3 and is accepted for catalog, fleet, and WS push.
            assertTrue(vm.rt.catalogRevTracker.acceptCatalogRev(3L, expectedEpoch = epoch2))
            assertTrue(vm.rt.catalogRevTracker.acceptFleetRev(3L, expectedEpoch = epoch2))
            val pushB = vm.rt.catalogRevTracker.evaluatePush(4L, "session_created", expectedEpoch = epoch2)
            assertFalse(pushB.stale)
            assertTrue(pushB.shouldRefreshCatalog)
            assertTrue(pushB.shouldRefreshFleet)

            // Auto-reconnect after a server restart resets CatalogRevTracker back to 0 for rev=1.
            assertTrue(vm.rt.catalogRevTracker.acceptCatalogRev(25L, expectedEpoch = epoch2))
            assertTrue(vm.rt.catalogRevTracker.acceptFleetRev(25L, expectedEpoch = epoch2))
            assertFalse(vm.rt.catalogRevTracker.evaluatePush(25L, "meta_updated", expectedEpoch = epoch2).stale)
            vm.connection.connectInternal(
                HostConnectParams(
                    url = hostB.baseUrl,
                    cwd = hostB.defaultCwd,
                    token = hostB.token,
                    hostName = hostB.name,
                    targetHostId = hostB.id,
                    quietFailure = true,
                ),
                isAutoReconnect = true,
            )
            val epoch3 = vm.rt.connectionEpoch.get()
            assertTrue(epoch3 > epoch2)
            assertFalse(vm.rt.catalogRevTracker.acceptFleetRev(30L, expectedEpoch = epoch2))
            assertTrue(vm.rt.catalogRevTracker.acceptCatalogRev(1L, expectedEpoch = epoch3))
            assertTrue(vm.rt.catalogRevTracker.acceptFleetRev(1L, expectedEpoch = epoch3))
            assertFalse(vm.rt.catalogRevTracker.evaluatePush(2L, "turn_started", expectedEpoch = epoch3).stale)
        } finally {
            vm.rt.reconnectCoordinator.release()
            vm.rt.hostManager.cancelDiscovery()
            runBlocking { vm.rt.connectJob?.cancelAndJoin() }
            vm.rt.scope.cancel()
            TurnActionBridge.isAppInForeground = prevFg
            Shadows.shadowOf(Looper.getMainLooper()).idle()
        }
    }
}
