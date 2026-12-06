package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PromptQueueTest {

    @Test
    fun enqueuesPopsAndRemovesPerSessionInFifoOrder() {
        val store = PromptQueueStore()
        val (_, afterFirst) = store.enqueue("s1", "first follow-up", emptyList(), emptyList(), null)
        val (secondEntry, afterSecond) = store.enqueue("s1", "second follow-up", emptyList(), emptyList(), null)
        store.enqueue("s2", "other session", emptyList(), emptyList(), null)

        assertEquals(1, afterFirst.size)
        assertEquals(2, afterSecond.size)
        assertEquals(listOf("first follow-up", "second follow-up"), store.forSession("s1").map { it.text })
        assertEquals(listOf("other session"), store.forSession("s2").map { it.text })

        val (taken, remaining) = store.takeById("s1", secondEntry.id)
        assertEquals("second follow-up", taken?.text)
        assertEquals(listOf("first follow-up"), remaining.map { it.text })

        val (next, emptyAfter) = store.popNext("s1")
        assertEquals("first follow-up", next?.text)
        assertEquals(0, emptyAfter.size)

        val (none, _) = store.popNext("s1")
        assertNull(none)
        assertEquals(1, store.forSession("s2").size)
    }

    @Test
    fun parsesBusySendModeWithQueueDefault() {
        assertEquals(BusySendMode.QUEUE, BusySendMode.fromWire(null))
        assertEquals(BusySendMode.QUEUE, BusySendMode.fromWire("queue"))
        assertEquals(BusySendMode.QUEUE, BusySendMode.fromWire("unknown"))
        assertEquals(BusySendMode.INTERRUPT, BusySendMode.fromWire("interrupt"))
        assertEquals(BusySendMode.INTERRUPT, BusySendMode.fromWire(" INTERRUPT "))
    }

    @Test
    fun replaceSessionIfSeqMatchesRejectsStaleFetchAfterConcurrentMutation() {
        val store = PromptQueueStore()
        val seq1 = store.beginFetchSeq("s1")
        // Concurrent local enqueue bumps seq atomically under the store lock
        store.enqueue("s1", "fresh follow-up", emptyList(), emptyList(), null)

        // Stale GET response must NOT overwrite the newer local enqueue
        val staleResult = store.replaceSessionIfSeqMatches("s1", seq1, emptyList())
        assertNull(staleResult)
        assertEquals(listOf("fresh follow-up"), store.forSession("s1").map { it.text })

        // Uncontested fetch succeeds
        val seq2 = store.beginFetchSeq("s1")
        val remote = listOf(QueuedFollowUp(id = "remote-1", text = "server item"))
        val applied = store.replaceSessionIfSeqMatches("s1", seq2, remote)
        assertEquals(remote, applied)
        assertEquals(remote, store.forSession("s1"))

        // Concurrent WS replaceSession also invalidates in-flight GET seq
        val seq3 = store.beginFetchSeq("s1")
        val pushed = listOf(QueuedFollowUp(id = "ws-2", text = "pushed item"))
        store.replaceSession("s1", pushed)
        assertNull(store.replaceSessionIfSeqMatches("s1", seq3, emptyList()))
        assertEquals(pushed, store.forSession("s1"))
    }

    @Test
    fun restoreItemIfAbsentAndSendQueuedNowFailureReducerRecoverCleanly() {
        val store = PromptQueueStore()
        val first = QueuedFollowUp(id = "q-1", text = "steer me")
        val second = QueuedFollowUp(id = "q-2", text = "later")
        store.replaceSession("s1", listOf(first, second))

        val (taken, afterTake) = store.takeById("s1", "q-1")
        assertEquals(first, taken)
        assertEquals(listOf(second), afterTake)

        // Network failure restores taken item at head without duplicating on repeated restore
        val restored = store.restoreItemIfAbsent("s1", first)
        assertEquals(listOf(first, second), restored)
        assertEquals(listOf(first, second), store.restoreItemIfAbsent("s1", first))

        // Unreachable host clears optimistic Steering… state and surfaces an actionable banner
        val steeringState = RedstartUiState(
            sessionId = "s1",
            isGenerating = true,
            activityLabel = "Steering…",
            queuedPrompts = afterTake,
            activeTurns = mapOf("s1" to ActiveTurnUi("agy", "s1", "Running tests", 1L)),
        )
        val offlineRecovered = SessionLifecycleReducers.applySendQueuedNowFailed(
            current = steeringState,
            sessionId = "s1",
            updatedQueue = restored,
            syncedWithServer = false,
        )
        assertFalse(offlineRecovered.isGenerating)
        assertNull(offlineRecovered.activityLabel)
        assertEquals(restored, offlineRecovered.queuedPrompts)
        assertTrue(offlineRecovered.bannerMessage?.contains("check connection") == true)

        // Reachable server with active turn keeps generating with the real active turn label
        val syncedActive = SessionLifecycleReducers.applySendQueuedNowFailed(
            current = steeringState,
            sessionId = "s1",
            updatedQueue = afterTake,
            syncedWithServer = true,
        )
        assertTrue(syncedActive.isGenerating)
        assertEquals("Running tests", syncedActive.activityLabel)
        assertEquals(afterTake, syncedActive.queuedPrompts)
    }
}
