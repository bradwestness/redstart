package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import java.net.HttpURLConnection
import java.util.concurrent.atomic.AtomicReference

/**
 * Cooperatively cancels blocking [HttpURLConnection] calls inside `Dispatchers.IO` coroutines
 * by calling [HttpURLConnection.disconnect] as soon as the enclosing coroutine is cancelled.
 */
internal object CancellableHttp {
    private val CANCELLED = Any()
    private val activeState = ThreadLocal<AtomicReference<Any?>?>()

    fun isCancelled(): Boolean = activeState.get()?.get() === CANCELLED

    fun track(conn: HttpURLConnection) {
        val ref = activeState.get() ?: return
        while (true) {
            val cur = ref.get()
            if (cur === CANCELLED) {
                runCatching { conn.disconnect() }
                throw CancellationException("HTTP request cancelled")
            }
            if (ref.compareAndSet(cur, conn)) return
        }
    }

    fun clear(conn: HttpURLConnection) {
        activeState.get()?.compareAndSet(conn, null)
    }

    suspend fun <T> run(block: () -> T): T = coroutineScope {
        coroutineContext.ensureActive()
        val stateRef = AtomicReference<Any?>(null)
        val watcher = launch(Dispatchers.IO, start = CoroutineStart.UNDISPATCHED) {
            try {
                awaitCancellation()
            } finally {
                val prev = stateRef.getAndSet(CANCELLED)
                if (prev is HttpURLConnection) runCatching { prev.disconnect() }
            }
        }
        val prev = activeState.get()
        activeState.set(stateRef)
        try {
            val result = block()
            if (stateRef.get() === CANCELLED) throw CancellationException()
            coroutineContext.ensureActive()
            result
        } finally {
            if (prev == null) activeState.remove() else activeState.set(prev)
            stateRef.compareAndSet(stateRef.get().takeIf { it !== CANCELLED }, null)
            watcher.cancel()
        }
    }

    suspend fun <T> runCatchingOrNull(block: () -> T): T? =
        runCatching { run(block) }
            .onFailure { if (it is CancellationException) throw it }
            .getOrNull()
}
