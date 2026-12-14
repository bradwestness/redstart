package cc.westness.redstart

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import uniffi.redstart_core.ClientCoreActor
import uniffi.redstart_core.CorePendingConnectDispatch
import uniffi.redstart_core.CorePendingPostConnectAction
import uniffi.redstart_core.RedstartClient
import uniffi.redstart_core.SessionInfo
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.util.Collections
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Thread-safe holder for the active [RedstartClient] instance, preventing overlapping
 * `connect()` coroutines from clobbering newer clients or installing clients after `onCleared()`,
 * and tracking mid-handshake WebSocket disconnects per connection epoch.
 */
internal open class EpochClientHolder<T : Any> {
    private val lock = Any()
    private var client: T? = null
    private var cleared = false
    private var disconnectedEpoch = -1L

    val current: T?
        get() = synchronized(lock) { client }

    val isCleared: Boolean
        get() = synchronized(lock) { cleared }

    fun takeForDisconnect(): T? = synchronized(lock) {
        val prev = client
        client = null
        prev
    }

    fun takeForDisconnectIfCurrent(
        epoch: Long,
        currentEpoch: () -> Long,
    ): T? = synchronized(lock) {
        if (cleared || epoch != currentEpoch()) {
            null
        } else {
            val prev = client
            client = null
            prev
        }
    }

    fun installIfCurrent(
        epoch: Long,
        currentEpoch: () -> Long,
        next: T,
    ): Boolean = synchronized(lock) {
        if (cleared || epoch != currentEpoch()) {
            false
        } else {
            client = next
            true
        }
    }

    fun clearIfSame(target: T) {
        synchronized(lock) {
            if (client === target) {
                client = null
            }
        }
    }

    fun markEpochDisconnected(epoch: Long) {
        synchronized(lock) {
            if (epoch >= disconnectedEpoch) {
                disconnectedEpoch = epoch
            }
        }
    }

    fun clearEpochDisconnected(epoch: Long) {
        synchronized(lock) {
            if (disconnectedEpoch == epoch) {
                disconnectedEpoch = -1L
            }
        }
    }

    fun isEpochDisconnected(epoch: Long): Boolean = synchronized(lock) {
        disconnectedEpoch == epoch
    }

    fun isEpochLive(epoch: Long, currentEpoch: () -> Long): Boolean = synchronized(lock) {
        !cleared && epoch == currentEpoch() && disconnectedEpoch != epoch
    }

    fun isEpochCurrent(epoch: Long, currentEpoch: () -> Long): Boolean = synchronized(lock) {
        !cleared && epoch == currentEpoch()
    }

    fun markCleared(): T? = synchronized(lock) {
        cleared = true
        val prev = client
        client = null
        prev
    }
}

internal class ClientConnectionHolder : EpochClientHolder<RedstartClient>()

internal class SessionSwitchSupersededException : Exception()

internal data class ActivePromptOwner(
    val turnGen: Long,
    val sessionId: String,
)

internal sealed interface PendingPostConnectAction {
    data class SelectSession(val sessionId: String) : PendingPostConnectAction
    data class StartNewSession(val cwd: String?) : PendingPostConnectAction
    data class ForkSession(val session: SessionInfo) : PendingPostConnectAction
}

internal enum class PostConnectDispatch {
    RUN_NOW,
    DEFERRED_TO_CONNECT,
    START_CONNECT,
}

/**
 * Coordinates connect-in-flight state with deferred notification session taps, drawer selection,
 * fork, and New Session requests so actions arriving during `connect()`'s session-open phase are
 * atomically drained on completion instead of racing or tearing down live connections.
 */
private fun PendingPostConnectAction.toCore(): CorePendingPostConnectAction = when (this) {
    is PendingPostConnectAction.SelectSession -> CorePendingPostConnectAction.SelectSession(sessionId)
    is PendingPostConnectAction.StartNewSession -> CorePendingPostConnectAction.StartNewSession(cwd)
    is PendingPostConnectAction.ForkSession -> CorePendingPostConnectAction.ForkSession(session)
}

private fun CorePendingPostConnectAction.toUi(): PendingPostConnectAction = when (this) {
    is CorePendingPostConnectAction.SelectSession -> PendingPostConnectAction.SelectSession(sessionId)
    is CorePendingPostConnectAction.StartNewSession -> PendingPostConnectAction.StartNewSession(cwd)
    is CorePendingPostConnectAction.ForkSession -> PendingPostConnectAction.ForkSession(session)
}

internal class PendingConnectActionCoordinator(
    private val actor: ClientCoreActor = ClientCoreActor(),
) {
    fun markConnectStarted(epoch: Long, clearPending: Boolean) =
        actor.connectGateMarkStarted(epoch, clearPending)

    fun isConnectInFlight(): Boolean = actor.connectGateIsInFlight()

    fun deferOrRunIfConnected(
        canRunNow: Boolean,
        action: PendingPostConnectAction,
    ): PostConnectDispatch = when (actor.connectGateDeferOrRun(canRunNow, action.toCore())) {
        CorePendingConnectDispatch.RUN_NOW -> PostConnectDispatch.RUN_NOW
        CorePendingConnectDispatch.DEFERRED_TO_CONNECT -> PostConnectDispatch.DEFERRED_TO_CONNECT
        CorePendingConnectDispatch.START_CONNECT -> PostConnectDispatch.START_CONNECT
    }

    fun takePendingBeforeSessionOpen(epoch: Long): PendingPostConnectAction? =
        actor.connectGateTakePendingBeforeOpen(epoch)?.toUi()

    fun finishConnectAndDrain(epoch: Long): PendingPostConnectAction? =
        actor.connectGateFinishAndDrain(epoch)?.toUi()

    fun finishConnectWithoutDrain(epoch: Long) = actor.connectGateFinishWithoutDrain(epoch)

    fun clearPending() = actor.connectGateClearPending()

    fun resetForTeardown(newEpoch: Long) = actor.connectGateResetForTeardown(newEpoch)
}

/**
 * Ensures connect-pipeline teardown (disconnecting detached clients, joining the superseded
 * connect job, and clearing repointed FTS rows) runs exactly once even when a `LAZY` connect
 * coroutine is cancelled before Dispatchers.IO enters its body.
 */
internal class ConnectCleanupGuard(
    private val hasFallbackWork: Boolean,
    private val cleanup: suspend () -> Unit,
) {
    private val claimed = AtomicBoolean(false)

    suspend fun runInlineIfUnclaimed() {
        if (claimed.compareAndSet(false, true)) {
            cleanup()
        }
    }

    fun dispatchFallbackIfUnclaimed(
        scope: CoroutineScope,
        registry: MutableSet<Job>? = null,
    ): Job? {
        if (!hasFallbackWork || !claimed.compareAndSet(false, true)) return null
        val job = scope.launch(start = CoroutineStart.LAZY) {
            runCatching { cleanup() }
        }
        if (registry != null) {
            registry.add(job)
            job.invokeOnCompletion { registry.remove(job) }
        }
        job.start()
        return job
    }
}

/**
 * Tracks out-of-band detached client disconnects and repointed-host FTS clears so subsequent
 * connect pipelines wait for them before indexing and `onCleared()` closes SQLite cleanly after
 * any pending pre-dispatch fallback clear finishes.
 */
internal class DetachedCleanupTracker(
    private val searchIndex: SessionSearchIndex,
    private val fallbackDispatcher: CoroutineDispatcher = Dispatchers.IO,
) {
    private val pendingJobs = Collections.newSetFromMap(ConcurrentHashMap<Job, Boolean>())

    fun launchDetached(detachedClient: RedstartClient?, clearSearchHostId: String?) {
        if (detachedClient == null && clearSearchHostId.isNullOrBlank()) return
        val job = CoroutineScope(fallbackDispatcher).launch(start = CoroutineStart.LAZY) {
            disconnectNonCancellable(detachedClient)
            if (!clearSearchHostId.isNullOrBlank()) {
                withContext(NonCancellable) { runCatching { searchIndex.clearHost(clearSearchHostId) } }
            }
        }
        pendingJobs.add(job)
        job.invokeOnCompletion { pendingJobs.remove(job) }
        job.start()
    }

    fun newConnectGuard(
        extraDetachedClient: RedstartClient?,
        detachedClient: RedstartClient?,
        previousConnectJob: Job?,
        clearSearchHostId: String?,
    ): ConnectCleanupGuard = ConnectCleanupGuard(
        hasFallbackWork = extraDetachedClient != null || detachedClient != null || !clearSearchHostId.isNullOrBlank(),
    ) {
        disconnectNonCancellable(extraDetachedClient)
        disconnectNonCancellable(detachedClient)
        try {
            previousConnectJob?.cancelAndJoin()
        } finally {
            if (!clearSearchHostId.isNullOrBlank()) {
                withContext(NonCancellable) { runCatching { searchIndex.clearHost(clearSearchHostId) } }
            }
        }
    }

    fun dispatchFallback(guard: ConnectCleanupGuard): Job? =
        guard.dispatchFallbackIfUnclaimed(CoroutineScope(fallbackDispatcher), pendingJobs)

    suspend fun joinPending() {
        pendingJobs.toList().forEach { runCatching { it.join() } }
    }

    fun closeIndexAfterPending() {
        val remaining = pendingJobs.toList()
        if (remaining.isEmpty()) {
            runCatching { searchIndex.close() }
        } else {
            CoroutineScope(fallbackDispatcher).launch {
                try { remaining.forEach { runCatching { it.join() } } } finally { runCatching { searchIndex.close() } }
            }
        }
    }
}

/**
 * Thread-safe auto-reconnect backoff timer. Deduplicates concurrent schedule calls from UniFFI,
 * IO, and Main threads and always invokes [onTrigger] on [dispatcher] (Main by default) so it
 * cannot orphan jobs or race with Main-thread `connect()` setup.
 */
internal class AutoReconnectCoordinator(
    private val dispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
) {
    private val lock = Any()
    private var job: Job? = null
    private var attempt = 0
    private var released = false

    fun currentAttemptForTest(): Int = synchronized(lock) { attempt }

    fun isScheduled(): Boolean = synchronized(lock) { job?.isActive == true }

    fun schedule(
        scope: CoroutineScope,
        canSchedule: () -> Boolean,
        canFire: () -> Boolean,
        onTrigger: () -> Unit,
    ): Boolean {
        val launched: Job = synchronized(lock) {
            if (released || job?.isActive == true || !canSchedule()) return false
            val delayMs = backoffDelayMs(attempt)
            attempt = (attempt + 1).coerceAtMost(MAX_BACKOFF_ATTEMPT)
            lateinit var scheduledJob: Job
            scheduledJob = scope.launch(dispatcher, start = CoroutineStart.LAZY) {
                delay(delayMs)
                val shouldRun = synchronized(lock) {
                    if (!released && job === scheduledJob) {
                        job = null
                        true
                    } else {
                        false
                    }
                }
                if (shouldRun && canFire()) {
                    onTrigger()
                }
            }
            job = scheduledJob
            scheduledJob
        }
        launched.start()
        return true
    }

    fun cancel(resetAttempts: Boolean = false) {
        val toCancel = synchronized(lock) {
            if (resetAttempts) attempt = 0
            val prev = job
            job = null
            prev
        }
        toCancel?.cancel()
    }

    fun resetAttempts() {
        synchronized(lock) { attempt = 0 }
    }

    fun release() {
        val toCancel = synchronized(lock) {
            released = true
            attempt = 0
            val prev = job
            job = null
            prev
        }
        toCancel?.cancel()
    }

    private fun backoffDelayMs(currentAttempt: Int): Long = when (currentAttempt) {
        0 -> 1_500L
        1 -> 3_000L
        2 -> 6_000L
        else -> 10_000L
    }

    companion object {
        private const val MAX_BACKOFF_ATTEMPT = 5
    }
}

internal suspend fun disconnectNonCancellable(target: RedstartClient?) {
    if (target == null) return
    withContext(NonCancellable) {
        runCatching { target.disconnect() }
    }
}

internal object ServerAgentsApi {
    private const val CONNECT_TIMEOUT_MS = 4000
    private const val READ_TIMEOUT_MS = 4000
    private const val MAX_RESPONSE_BYTES = 1024 * 1024

    fun fetchServerAgents(
        wsUrl: String,
        token: String?,
    ): Pair<String, List<ServerAgentInfo>>? {
        val candidates = ServerUrlResolver.candidateAgentsHttpUrls(wsUrl)
        if (candidates.isEmpty()) return null

        for (httpUrl in candidates) {
            val (parsed, authRejected) = fetchFromCandidate(httpUrl, token)
            if (parsed != null) return parsed
            if (authRejected) return null
        }
        return null
    }

    private fun fetchFromCandidate(
        httpUrl: String,
        token: String?,
    ): Pair<Pair<String, List<ServerAgentInfo>>?, Boolean> {
        var authRejected = false
        val parsed = runCatching {
            val conn = (URL(httpUrl).openConnection() as HttpURLConnection).apply {
                requestMethod = "GET"
                connectTimeout = CONNECT_TIMEOUT_MS
                readTimeout = READ_TIMEOUT_MS
                instanceFollowRedirects = false
                if (!token.isNullOrBlank()) {
                    setRequestProperty("Authorization", "Bearer $token")
                }
            }
            try {
                val code = conn.responseCode
                if (code == 401 || code == 403) {
                    authRejected = true
                    return@runCatching null
                }
                if (code !in 200..299) return@runCatching null
                val raw = readBoundedBytes(conn) ?: return@runCatching null
                parseAgentsResponse(String(raw, Charsets.UTF_8))
            } finally {
                conn.disconnect()
            }
        }.getOrNull()
        return parsed to authRejected
    }

    private fun readBoundedBytes(conn: HttpURLConnection): ByteArray? = conn.inputStream.use { stream ->
        val out = ByteArrayOutputStream()
        val buf = ByteArray(4096)
        var total = 0
        while (true) {
            val n = stream.read(buf)
            if (n <= 0) break
            total += n
            if (total > MAX_RESPONSE_BYTES) return null
            out.write(buf, 0, n)
        }
        out.toByteArray()
    }

    private fun parseAgentsResponse(body: String): Pair<String, List<ServerAgentInfo>>? {
        val root = JSONObject(body)
        val defaultId = root.optString("default", "")
        val arr = root.optJSONArray("agents") ?: return null
        val agents = buildList {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                parseServerAgentJson(obj)?.let(::add)
            }
        }
        return if (agents.isEmpty()) null else (defaultId to agents)
    }
}
