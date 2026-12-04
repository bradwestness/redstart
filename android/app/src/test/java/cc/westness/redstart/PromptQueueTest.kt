package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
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
}
