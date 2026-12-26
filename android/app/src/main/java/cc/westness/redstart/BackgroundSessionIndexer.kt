package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlin.coroutines.coroutineContext
import uniffi.redstart_core.McpServerConfig
import uniffi.redstart_core.RedstartClient
import uniffi.redstart_core.SessionInfo

/**
 * Coordinates idle background transcript indexing for local session search without letting
 * replayed events bleed into the active chat timeline.
 */
internal class BackgroundSessionIndexer(
    private val scope: CoroutineScope,
    private val searchIndex: SessionSearchIndex,
) {
    private val lock = Any()
    private var job: Job? = null
    private var cancelGen: Long = 0L

    @Volatile
    var activeSessionId: String? = null
        private set

    @Volatile
    private var activeEpoch: Long? = null

    private var messages = mutableListOf<Pair<String, String>>()

    fun isActiveForEpoch(epoch: Long): Boolean = synchronized(lock) {
        activeSessionId != null && activeEpoch == epoch
    }

    fun isIndexing(sessionId: String, epoch: Long? = null): Boolean {
        if (sessionId.isBlank()) return false
        return synchronized(lock) {
            activeSessionId == sessionId && (epoch == null || activeEpoch == epoch)
        }
    }

    fun captureChunk(sessionId: String, sender: String, text: String, epoch: Long? = null): Boolean {
        if (activeSessionId != sessionId) return false
        return synchronized(lock) {
            if (activeSessionId != sessionId || (epoch != null && activeEpoch != epoch)) {
                false
            } else {
                ElicitationStateReducers.appendTranscriptChunk(messages, sender, text)
                true
            }
        }
    }

    fun cancel() {
        val detached = synchronized(lock) {
            cancelGen++
            val prev = job
            job = null
            activeSessionId = null
            activeEpoch = null
            messages = mutableListOf()
            prev
        }
        detached?.cancel()
    }

    private fun pickNextCandidate(
        expectedEpoch: Long,
        currentEpoch: () -> Long,
        clientProvider: () -> RedstartClient?,
        stateProvider: () -> RedstartUiState,
    ): Triple<RedstartClient, String, SessionInfo>? {
        if (expectedEpoch != currentEpoch()) return null
        val s = stateProvider()
        if (!s.isConnected || s.isGenerating || s.isListening) return null
        if (!shouldScheduleBackgroundSessionIndexing(s)) return null
        val reqHostId = s.activeHostId
        val activeClient = clientProvider() ?: return null
        if (expectedEpoch != currentEpoch() || stateProvider().activeHostId != reqHostId) return null
        val alreadyIndexed = searchIndex.getIndexedSessionIds(reqHostId)
        val candidate = s.sessions.firstOrNull { it.id != s.sessionId && it.id !in alreadyIndexed } ?: return null
        return Triple(activeClient, reqHostId, candidate)
    }

    fun schedule(
        expectedEpoch: Long,
        currentEpoch: () -> Long,
        clientProvider: () -> RedstartClient?,
        stateProvider: () -> RedstartUiState,
        additionalDirsProvider: () -> List<String>,
        mcpServersProvider: () -> List<McpServerConfig>,
    ): Boolean {
        var myGen = 0L
        val nextJob = scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY) {
            delay(INITIAL_DELAY_MS)
            var indexedCount = 0
            while (isActive && indexedCount < MAX_SESSIONS_PER_PASS) {
                val (activeClient, reqHostId, candidate) = pickNextCandidate(
                    expectedEpoch, currentEpoch, clientProvider, stateProvider,
                ) ?: break
                val fallbackCwd = stateProvider().cwd
                val ok = indexOne(
                    candidate = candidate,
                    hostId = reqHostId,
                    loadSession = {
                        activeClient.loadSessionFull(
                            candidate.id, candidate.cwd ?: fallbackCwd,
                            additionalDirsProvider(), mcpServersProvider(),
                        )
                    },
                    isStillCurrent = {
                        expectedEpoch == currentEpoch() &&
                            stateProvider().let { cur -> cur.activeHostId == reqHostId && cur.isConnected }
                    },
                    expectedEpoch = expectedEpoch,
                    expectedGen = myGen,
                )
                if (!ok) break
                indexedCount++
                delay(PER_SESSION_DELAY_MS)
            }
        }
        val replaced = synchronized(lock) {
            if (expectedEpoch != currentEpoch()) {
                nextJob.cancel()
                return false
            }
            cancelGen++
            myGen = cancelGen
            val prev = job
            job = nextJob
            activeSessionId = null
            activeEpoch = null
            messages = mutableListOf()
            prev
        }
        replaced?.cancel()
        nextJob.start()
        return true
    }

    internal suspend fun indexOne(
        candidate: SessionInfo,
        hostId: String,
        loadSession: suspend () -> Unit,
        isStillCurrent: () -> Boolean,
        expectedEpoch: Long? = null,
        expectedGen: Long? = null,
    ): Boolean {
        val myGen = expectedGen ?: synchronized(lock) { cancelGen }
        val armed = synchronized(lock) {
            if (cancelGen != myGen || !coroutineContext.isActive || !isStillCurrent()) {
                false
            } else {
                activeSessionId = candidate.id
                activeEpoch = expectedEpoch
                messages = mutableListOf()
                true
            }
        }
        if (!armed) return false
        val loadedOk = try {
            loadSession()
            true
        } catch (ce: CancellationException) {
            clearIfCurrentGen(myGen)
            throw ce
        } catch (_: Throwable) {
            false
        }
        val (staleGen, captured) = finishIfCurrentGen(myGen)
        // Never write empty or stale rows to SQLite if cancelled, disconnected, or switched hosts.
        if (staleGen || !coroutineContext.isActive || !isStillCurrent()) {
            return false
        }
        if (loadedOk) {
            searchIndex.indexSessionMessages(candidate.id, captured, hostId, title = candidate.title, cwd = candidate.cwd)
            return true
        }
        searchIndex.indexSessionMessages(candidate.id, emptyList(), hostId, title = candidate.title, cwd = candidate.cwd)
        return false
    }

    private fun clearIfCurrentGen(myGen: Long) = synchronized(lock) {
        if (cancelGen == myGen) {
            activeSessionId = null
            activeEpoch = null
            messages = mutableListOf()
        }
    }

    private fun finishIfCurrentGen(myGen: Long): Pair<Boolean, List<Pair<String, String>>> = synchronized(lock) {
        if (cancelGen != myGen) {
            true to emptyList()
        } else {
            val out = messages.toList()
            activeSessionId = null
            activeEpoch = null
            messages = mutableListOf()
            false to out
        }
    }

    private companion object {
        const val INITIAL_DELAY_MS = 5_000L
        const val PER_SESSION_DELAY_MS = 1_500L
        const val MAX_SESSIONS_PER_PASS = 5
    }
}
