package cc.westness.redstart

import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.redstart_core.PtyEventListener
import uniffi.redstart_core.RedstartPtyClient
import uniffi.redstart_core.coreIsSecurePtyUrl
import uniffi.redstart_core.coreResolvePtyWsUrl

internal class PrivateShellController(
    private val baseWsUrl: String,
    private val token: String?,
    private val initialCwd: String?,
    private val scope: CoroutineScope,
    private val tabsGateway: PrivateShellTabsGateway = PrivateShellTabsApi,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val mainDispatcher: CoroutineDispatcher = Dispatchers.Main,
    private val resolvePtyWsUrl: (String) -> String = ::coreResolvePtyWsUrl,
    private val isSecurePtyUrl: (String) -> Boolean = ::coreIsSecurePtyUrl,
    private val clientFactory: (
        url: String,
        token: String?,
        cols: UShort,
        rows: UShort,
        cwd: String?,
        listener: PtyEventListener,
    ) -> PrivateShellClientHandle = { url, tok, cols, rows, cwd, listener ->
        RedstartPtyClientHandle(RedstartPtyClient(url, tok, cols, rows, cwd, listener))
    },
) {
    private val _uiState = MutableStateFlow(PrivateShellUiState())
    val uiState: StateFlow<PrivateShellUiState> = _uiState.asStateFlow()

    private val stateLock = Any()
    private val connectEpoch = AtomicLong(0L)

    @Volatile
    private var client: PrivateShellClientHandle? = null
    private var connectJob: Job? = null

    @Volatile
    private var lastCols: UShort = DEFAULT_PTY_COLS

    @Volatile
    private var lastRows: UShort = DEFAULT_PTY_ROWS

    fun connect(cols: UShort? = null, rows: UShort? = null) {
        if (cols != null) lastCols = cols
        if (rows != null) lastRows = rows
        val myEpoch = beginOperation(sendCloseOnPrior = true)
        launchTracked(myEpoch) {
            connectForEpoch(
                myEpoch = myEpoch,
                label = null,
                persistent = true,
                resumeSessionId = null,
                resumeToken = null,
            )
        }
    }

    fun connectOrAttachInitialTab(
        cols: UShort? = null,
        rows: UShort? = null,
        preferredSessionId: String? = null,
    ) {
        if (cols != null) lastCols = cols
        if (rows != null) lastRows = rows
        val myEpoch = beginOperation(sendCloseOnPrior = false)
        val ptyUrl = resolvePtyWsUrl(baseWsUrl.trim())
        if (!isSecurePtyUrl(ptyUrl)) {
            _uiState.value = PrivateShellUiState(
                status = PrivateShellStatus.INSECURE_TRANSPORT,
                statusMessage = "HTTPS/WSS required",
            )
            return
        }
        _uiState.update {
            it.copy(status = PrivateShellStatus.CONNECTING, statusMessage = "Checking tabs…")
        }
        launchTracked(myEpoch) {
            val existing = tabsGateway.fetchTabs(baseWsUrl, token).orEmpty()
            if (connectEpoch.get() != myEpoch) return@launchTracked
            _uiState.update { it.copy(tabs = existing) }
            val targetSessionId = preferredSessionId?.takeIf { it.isNotBlank() } ?: _uiState.value.activeSessionId
            val preferred = selectPreferredPtyTab(existing, targetSessionId)
            val handoff = preferred?.let {
                tabsGateway.requestHandoff(baseWsUrl, token, it.sessionId)
            }
            if (connectEpoch.get() != myEpoch) return@launchTracked
            connectForEpoch(
                myEpoch = myEpoch,
                label = null,
                persistent = true,
                resumeSessionId = handoff?.sessionId,
                resumeToken = handoff?.resumeToken,
            )
        }
    }

    fun createNewTab() {
        val myEpoch = beginOperation(sendCloseOnPrior = false)
        _uiState.update {
            it.copy(activeSessionId = null, activeTabLabel = "", programStatus = null, statusDetail = null)
        }
        launchTracked(myEpoch) {
            connectForEpoch(
                myEpoch = myEpoch,
                label = null,
                persistent = true,
                resumeSessionId = null,
                resumeToken = null,
            )
        }
    }

    fun switchToTab(sessionId: String) {
        if (sessionId == _uiState.value.activeSessionId && _uiState.value.status == PrivateShellStatus.CONNECTED) {
            return
        }
        val myEpoch = beginOperation(sendCloseOnPrior = false)
        _uiState.update {
            it.copy(
                status = PrivateShellStatus.CONNECTING,
                statusMessage = "Attaching tab…",
                programStatus = null,
                statusDetail = null,
            )
        }
        launchTracked(myEpoch) {
            attachTabForEpoch(myEpoch, sessionId)
        }
    }

    private suspend fun attachTabForEpoch(myEpoch: Long, sessionId: String) {
        val handoff = tabsGateway.requestHandoff(baseWsUrl, token, sessionId)
        if (connectEpoch.get() != myEpoch) return
        if (handoff == null) {
            refreshTabsNow()
            if (connectEpoch.get() != myEpoch) return
            _uiState.update {
                it.copy(status = PrivateShellStatus.ERROR, statusMessage = "Tab unavailable")
            }
            return
        }
        connectForEpoch(
            myEpoch = myEpoch,
            label = null,
            persistent = true,
            resumeSessionId = handoff.sessionId,
            resumeToken = handoff.resumeToken,
        )
    }

    fun renameTab(sessionId: String, rawLabel: String) {
        scope.launch(ioDispatcher) {
            tabsGateway.renameTab(baseWsUrl, token, sessionId, rawLabel)
            refreshTabsNow()
        }
    }

    fun closeTab(sessionId: String, onAllClosed: () -> Unit) {
        if (sessionId == _uiState.value.activeSessionId) {
            closeActiveTabOrDismiss(onAllClosed)
            return
        }
        scope.launch(ioDispatcher) {
            tabsGateway.closeTab(baseWsUrl, token, sessionId)
            refreshTabsNow()
        }
    }

    fun closeActiveTabOrDismiss(onAllClosed: () -> Unit) {
        val closingId = _uiState.value.activeSessionId
        val myEpoch = beginOperation(sendCloseOnPrior = true)
        _uiState.update {
            it.copy(
                activeSessionId = null,
                activeTabLabel = "",
                programStatus = null,
                statusDetail = null,
            )
        }
        launchTracked(myEpoch) {
            if (!closingId.isNullOrBlank()) {
                tabsGateway.closeTab(baseWsUrl, token, closingId)
            }
            if (connectEpoch.get() != myEpoch) return@launchTracked
            val fetched = tabsGateway.fetchTabs(baseWsUrl, token).orEmpty()
            if (connectEpoch.get() != myEpoch) return@launchTracked
            val remaining = if (closingId.isNullOrBlank()) {
                fetched
            } else {
                fetched.filter { it.sessionId != closingId }
            }
            _uiState.update { it.copy(tabs = remaining) }
            val next = remaining.firstOrNull()
            if (next != null) {
                attachTabForEpoch(myEpoch, next.sessionId)
            } else {
                withContext(mainDispatcher) {
                    if (connectEpoch.get() == myEpoch) {
                        onAllClosed()
                    }
                }
            }
        }
    }

    fun refreshTabs() {
        scope.launch(ioDispatcher) { refreshTabsNow() }
    }

    private fun refreshTabsNow() {
        val fetched = tabsGateway.fetchTabs(baseWsUrl, token) ?: return
        _uiState.update { it.copy(tabs = fetched) }
    }

    private suspend fun connectForEpoch(
        myEpoch: Long,
        label: String?,
        persistent: Boolean,
        resumeSessionId: String?,
        resumeToken: String?,
    ) {
        val ptyUrl = resolvePtyWsUrl(baseWsUrl.trim())
        if (!isSecurePtyUrl(ptyUrl)) {
            if (connectEpoch.get() == myEpoch) {
                _uiState.value = PrivateShellUiState(
                    status = PrivateShellStatus.INSECURE_TRANSPORT,
                    statusMessage = "HTTPS/WSS required",
                )
            }
            return
        }
        val initialCols = lastCols
        val initialRows = lastRows
        if (connectEpoch.get() != myEpoch) return
        _uiState.update { prev ->
            PrivateShellUiState(
                status = PrivateShellStatus.CONNECTING,
                statusMessage = "Handshaking E2EE…",
                tabs = prev.tabs,
                activeSessionId = resumeSessionId ?: prev.activeSessionId,
                persistent = persistent,
            )
        }
        val next = clientFactory(
            ptyUrl,
            token?.takeIf { it.isNotBlank() },
            initialCols,
            initialRows,
            initialCwd?.takeIf { it.isNotBlank() },
            createListener(myEpoch),
        )
        val (installed, replaced) = installClientForEpoch(myEpoch, next)
        if (!installed) {
            closeClientHandle(next, sendExplicitClose = false)
            return
        }
        closeClientHandle(replaced, sendExplicitClose = false)
        if (!isActiveClient(myEpoch, next)) return
        syncInitialResize(next, initialCols, initialRows)
        if (!isActiveClient(myEpoch, next)) return
        runCatching {
            next.connectTab(label, persistent, resumeSessionId, resumeToken)
        }.onFailure { err ->
            if (isActiveClient(myEpoch, next)) {
                _uiState.update {
                    it.copy(
                        status = PrivateShellStatus.ERROR,
                        statusMessage = err.message ?: "Connection failed",
                    )
                }
            }
        }
    }

    private fun installClientForEpoch(
        myEpoch: Long,
        next: PrivateShellClientHandle,
    ): Pair<Boolean, PrivateShellClientHandle?> = synchronized(stateLock) {
        if (connectEpoch.get() != myEpoch) {
            false to null
        } else {
            val prior = client
            client = next
            true to prior
        }
    }

    private fun isActiveClient(myEpoch: Long, handle: PrivateShellClientHandle): Boolean =
        connectEpoch.get() == myEpoch && client === handle

    private fun syncInitialResize(
        handle: PrivateShellClientHandle,
        initialCols: UShort,
        initialRows: UShort,
    ) {
        val latestCols = lastCols
        val latestRows = lastRows
        if (latestCols != initialCols || latestRows != initialRows) {
            runCatching { handle.updateSizeNow(latestCols, latestRows) }
        }
    }

    private fun createListener(myEpoch: Long): PtyEventListener = createEpochGuardedPtyListener(
        isCurrentEpoch = { connectEpoch.get() == myEpoch },
        updateState = { transform -> _uiState.update(transform) },
        onTabAttachedRefresh = ::refreshTabs,
    )

    fun toggleCtrl() {
        _uiState.update { it.copy(ctrlArmed = !it.ctrlArmed) }
    }

    fun sendTypedText(text: String) {
        if (text.isEmpty() || _uiState.value.status != PrivateShellStatus.CONNECTED) return
        val active = client ?: return
        val armed = _uiState.value.ctrlArmed
        val sent = runCatching { active.sendTextNow(text, armed) }.getOrDefault(false)
        if (sent && armed) {
            _uiState.update { it.copy(ctrlArmed = false) }
        }
    }

    fun sendBytes(bytes: ByteArray): Boolean {
        if (bytes.isEmpty() || _uiState.value.status != PrivateShellStatus.CONNECTED) return false
        val active = client ?: return false
        return runCatching { active.sendBytesNow(bytes) }.getOrDefault(false)
    }

    fun resize(cols: UShort, rows: UShort) {
        lastCols = cols
        lastRows = rows
        val active = client ?: return
        runCatching { active.updateSizeNow(cols, rows) }
    }

    fun setScrollback(offset: UInt) {
        val active = client ?: return
        val snap = runCatching { active.setScrollback(offset) }.getOrNull() ?: return
        _uiState.update { it.copy(snapshot = snap) }
    }

    fun reconnectNow() {
        val active = client
        if (_uiState.value.status == PrivateShellStatus.RECONNECTING && active != null) {
            runCatching { active.reconnectNow() }
        }
    }

    fun detachAndKeepRunning() {
        beginOperation(sendCloseOnPrior = false)
    }

    fun disconnect() {
        beginOperation(sendCloseOnPrior = true)
    }

    private fun beginOperation(sendCloseOnPrior: Boolean): Long {
        val (myEpoch, prevJob, prevClient) = synchronized(stateLock) {
            val nextEpoch = connectEpoch.incrementAndGet()
            val oldJob = connectJob
            connectJob = null
            val oldClient = client
            client = null
            Triple(nextEpoch, oldJob, oldClient)
        }
        prevJob?.cancel()
        closeClientHandle(prevClient, sendCloseOnPrior)
        return myEpoch
    }

    private fun launchTracked(myEpoch: Long, block: suspend () -> Unit) {
        val job = scope.launch(ioDispatcher) { block() }
        val stale = synchronized(stateLock) {
            if (connectEpoch.get() == myEpoch) {
                connectJob = job
                false
            } else {
                true
            }
        }
        if (stale) job.cancel()
    }

    private fun closeClientHandle(handle: PrivateShellClientHandle?, sendExplicitClose: Boolean) {
        if (handle == null) return
        if (sendExplicitClose) {
            runCatching { handle.disconnect() }
        } else {
            runCatching { handle.detach() }
        }
        runCatching { handle.close() }
    }

    companion object {
        val DEFAULT_PTY_COLS: UShort = 80u
        val DEFAULT_PTY_ROWS: UShort = 24u
    }
}
