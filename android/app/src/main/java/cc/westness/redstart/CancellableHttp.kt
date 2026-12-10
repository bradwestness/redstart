package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import java.net.HttpURLConnection
import java.util.concurrent.atomic.AtomicReference

/**
 * Cooperatively cancels blocking [HttpURLConnection] calls inside `Dispatchers.IO` coroutines
 * by calling [HttpURLConnection.disconnect] as soon as the enclosing coroutine [Job] is cancelled.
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

    suspend fun <T> run(block: () -> T): T {
        val job = currentCoroutineContext()[Job]
        if (job != null && !job.isActive) throw CancellationException()
        val stateRef = AtomicReference<Any?>(null)
        val handle = job?.invokeOnCompletion { cause ->
            if (cause != null) {
                val prev = stateRef.getAndSet(CANCELLED)
                if (prev is HttpURLConnection) runCatching { prev.disconnect() }
            }
        }
        val prev = activeState.get()
        activeState.set(stateRef)
        return try {
            val result = block()
            if (stateRef.get() === CANCELLED || (job != null && !job.isActive)) throw CancellationException()
            result
        } finally {
            if (prev == null) activeState.remove() else activeState.set(prev)
            stateRef.compareAndSet(stateRef.get().takeIf { it !== CANCELLED }, null)
            handle?.dispose()
        }
    }

    suspend fun <T> runCatchingOrNull(block: () -> T): T? =
        runCatching { run(block) }
            .onFailure { if (it is CancellationException) throw it }
            .getOrNull()
}
