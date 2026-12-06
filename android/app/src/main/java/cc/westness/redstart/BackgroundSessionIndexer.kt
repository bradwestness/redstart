package cc.westness.redstart

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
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
    private var job: Job? = null
    private val lock = Any()

    @Volatile
    var activeSessionId: String? = null
        private set

    private var messages = mutableListOf<Pair<String, String>>()

    fun isIndexing(sessionId: String): Boolean =
        sessionId.isNotBlank() && sessionId == activeSessionId

    fun captureChunk(sessionId: String, sender: String, text: String): Boolean {
        val target = activeSessionId ?: return false
        if (sessionId != target) return false
        synchronized(lock) {
            if (activeSessionId != sessionId) return false
            ElicitationStateReducers.appendTranscriptChunk(messages, sender, text)
        }
        return true
    }

    fun cancel() {
        job?.cancel()
        job = null
        synchronized(lock) {
            activeSessionId = null
            messages = mutableListOf()
        }
    }

    fun schedule(
        clientProvider: () -> RedstartClient?,
        stateProvider: () -> RedstartUiState,
        additionalDirsProvider: () -> List<String>,
        mcpServersProvider: () -> List<McpServerConfig>,
    ) {
        job?.cancel()
        job = scope.launch(Dispatchers.IO) {
            delay(INITIAL_DELAY_MS)
            var indexedCount = 0
            while (indexedCount < MAX_SESSIONS_PER_PASS) {
                val activeClient = clientProvider() ?: break
                val s = stateProvider()
                if (!s.isConnected || s.isGenerating || s.isListening) break
                val alreadyIndexed = searchIndex.getIndexedSessionIds()
                val candidate = s.sessions.firstOrNull {
                    it.id != s.sessionId && it.id !in alreadyIndexed
                } ?: break
                val ok = indexOne(
                    activeClient,
                    candidate,
                    s.cwd,
                    additionalDirsProvider(),
                    mcpServersProvider(),
                )
                if (!ok) break
                indexedCount++
                delay(PER_SESSION_DELAY_MS)
            }
        }
    }

    private suspend fun indexOne(
        activeClient: RedstartClient,
        candidate: SessionInfo,
        fallbackCwd: String,
        additionalDirs: List<String>,
        mcpServers: List<McpServerConfig>,
    ): Boolean {
        synchronized(lock) {
            activeSessionId = candidate.id
            messages = mutableListOf()
        }
        val loadedOk = try {
            activeClient.loadSessionFull(
                candidate.id,
                candidate.cwd ?: fallbackCwd,
                additionalDirs,
                mcpServers,
            )
            true
        } catch (ce: CancellationException) {
            synchronized(lock) {
                activeSessionId = null
                messages = mutableListOf()
            }
            throw ce
        } catch (_: Throwable) {
            false
        }
        val captured = synchronized(lock) {
            val out = messages.toList()
            activeSessionId = null
            messages = mutableListOf()
            out
        }
        if (loadedOk) {
            searchIndex.indexSessionMessages(candidate.id, captured)
            return true
        }
        searchIndex.indexSessionMessages(candidate.id, emptyList())
        return false
    }

    private companion object {
        const val INITIAL_DELAY_MS = 5_000L
        const val PER_SESSION_DELAY_MS = 1_500L
        const val MAX_SESSIONS_PER_PASS = 5
    }
}
