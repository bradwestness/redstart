package cc.westness.redstart

import android.graphics.BitmapFactory
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.redstart_core.CoreDisplayReticle
import uniffi.redstart_core.CoreVirtualDisplayList
import uniffi.redstart_core.CoreVirtualDisplaySummary
import uniffi.redstart_core.RedstartVirtualDisplayClient
import uniffi.redstart_core.VirtualDisplayEventListener
import uniffi.redstart_core.coreCloseVirtualDisplay
import uniffi.redstart_core.coreCreateVirtualDisplay
import uniffi.redstart_core.coreDeriveVdisplayWsUrl
import uniffi.redstart_core.coreFetchVirtualDisplays
import uniffi.redstart_core.coreValidateSandboxUrl
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

internal data class VirtualDisplayUiState(
    val isLoading: Boolean = false,
    val browserAvailable: Boolean = true,
    val computerUseEnabled: Boolean = false,
    val sessions: List<CoreVirtualDisplaySummary> = emptyList(),
    val activeSummary: CoreVirtualDisplaySummary? = null,
    val fingerprint: String? = null,
    val frameBitmap: ImageBitmap? = null,
    val frameWidth: Int = 1280,
    val frameHeight: Int = 800,
    val reticle: CoreDisplayReticle? = null,
    val error: String? = null,
)

internal object VirtualDisplayMath {
    fun mapTouchToViewport(
        touchX: Float,
        touchY: Float,
        boxWidth: Float,
        boxHeight: Float,
        viewportWidth: Int,
        viewportHeight: Int,
    ): Pair<Double, Double> {
        val bw = boxWidth.coerceAtLeast(1f)
        val bh = boxHeight.coerceAtLeast(1f)
        val nx = (touchX / bw).coerceIn(0f, 1f)
        val ny = (touchY / bh).coerceIn(0f, 1f)
        val vx = (nx * viewportWidth.coerceAtLeast(1)).toDouble()
        val vy = (ny * viewportHeight.coerceAtLeast(1)).toDouble()
        return vx to vy
    }

    fun normalizeUserUrl(raw: String): String? {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return null
        val lower = trimmed.lowercase()
        val candidate = if (
            lower == "about:blank" ||
            lower.startsWith("http://") ||
            lower.startsWith("https://")
        ) {
            trimmed
        } else if (trimmed.contains("://") || lower.startsWith("javascript:") || lower.startsWith("data:")) {
            trimmed
        } else {
            "https://$trimmed"
        }
        return coreValidateSandboxUrl(candidate)
    }

    fun controlModeLabel(mode: String?): String = when (mode) {
        "human_control" -> "You are in control"
        "agent_autonomous" -> "Agent controlling"
        "paused" -> "Paused"
        else -> "Disconnected"
    }
}

internal interface VirtualDisplayClientHandle {
    suspend fun connect(displayId: String, maxFps: UByte, quality: UByte)
    fun disconnect()
    fun close()
    fun setControlMode(mode: String): Boolean
    fun sendPointer(action: String, x: Double, y: Double, button: String): Boolean
    fun sendWheel(x: Double, y: Double, deltaX: Double, deltaY: Double): Boolean
    fun sendKey(key: String, down: Boolean, shift: Boolean, ctrl: Boolean, alt: Boolean, meta: Boolean): Boolean
    fun sendText(text: String): Boolean
    fun navigate(url: String): Boolean
    fun history(direction: String): Boolean
}

private class NativeVirtualDisplayClientHandle(
    private val inner: RedstartVirtualDisplayClient,
) : VirtualDisplayClientHandle {
    override suspend fun connect(displayId: String, maxFps: UByte, quality: UByte) =
        inner.connect(displayId, maxFps, quality)

    override fun disconnect() = inner.disconnect()
    override fun close() = inner.close()
    override fun setControlMode(mode: String): Boolean = inner.setControlMode(mode)
    override fun sendPointer(action: String, x: Double, y: Double, button: String): Boolean =
        inner.sendPointer(action, x, y, button)

    override fun sendWheel(x: Double, y: Double, deltaX: Double, deltaY: Double): Boolean =
        inner.sendWheel(x, y, deltaX, deltaY)

    override fun sendKey(
        key: String,
        down: Boolean,
        shift: Boolean,
        ctrl: Boolean,
        alt: Boolean,
        meta: Boolean,
    ): Boolean = inner.sendKey(key, down, shift, ctrl, alt, meta)

    override fun sendText(text: String): Boolean = inner.sendText(text)
    override fun navigate(url: String): Boolean = inner.navigate(url)
    override fun history(direction: String): Boolean = inner.history(direction)
}

internal interface VirtualDisplayBridge {
    fun fetchDisplays(baseWsUrl: String, token: String?): CoreVirtualDisplayList?
    fun createDisplay(baseWsUrl: String, token: String?, initialUrl: String): CoreVirtualDisplaySummary?
    fun closeDisplay(baseWsUrl: String, token: String?, displayId: String): Boolean
    fun deriveWsUrl(baseWsUrl: String): String?
    fun createClient(
        wsUrl: String,
        token: String?,
        listener: VirtualDisplayEventListener,
    ): VirtualDisplayClientHandle
    fun decodeBitmap(imageBytes: ByteArray): ImageBitmap?
}

internal object DefaultVirtualDisplayBridge : VirtualDisplayBridge {
    override fun fetchDisplays(baseWsUrl: String, token: String?): CoreVirtualDisplayList? =
        coreFetchVirtualDisplays(baseWsUrl, token)

    override fun createDisplay(
        baseWsUrl: String,
        token: String?,
        initialUrl: String,
    ): CoreVirtualDisplaySummary? = coreCreateVirtualDisplay(baseWsUrl, token, initialUrl, null, null)

    override fun closeDisplay(baseWsUrl: String, token: String?, displayId: String): Boolean =
        coreCloseVirtualDisplay(baseWsUrl, token, displayId)

    override fun deriveWsUrl(baseWsUrl: String): String? = coreDeriveVdisplayWsUrl(baseWsUrl)

    override fun createClient(
        wsUrl: String,
        token: String?,
        listener: VirtualDisplayEventListener,
    ): VirtualDisplayClientHandle =
        NativeVirtualDisplayClientHandle(RedstartVirtualDisplayClient(wsUrl, token, listener))

    override fun decodeBitmap(imageBytes: ByteArray): ImageBitmap? =
        BitmapFactory.decodeByteArray(imageBytes, 0, imageBytes.size)?.asImageBitmap()
}

private class PendingDisplayFrame(
    val gen: Long,
    val width: Int,
    val height: Int,
    val seq: UInt,
    val imageBytes: ByteArray,
)

internal class VirtualDisplayController(
    private val baseWsUrl: String,
    private val token: String?,
    parentScope: CoroutineScope,
    private val bridge: VirtualDisplayBridge = DefaultVirtualDisplayBridge,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val decodeDispatcher: CoroutineDispatcher = Dispatchers.Default,
) {
    private val _uiState = MutableStateFlow(VirtualDisplayUiState(isLoading = true))
    val uiState: StateFlow<VirtualDisplayUiState> = _uiState.asStateFlow()

    private val controllerJob = SupervisorJob(parentScope.coroutineContext[Job])
    private val controllerScope = CoroutineScope(parentScope.coroutineContext + controllerJob)

    private val disposed = AtomicBoolean(false)
    private val connectGen = AtomicLong(0L)
    private val clientLock = Any()
    private var client: VirtualDisplayClientHandle? = null

    private val sessionOpJob = AtomicReference<Job?>(null)
    private val connectJob = AtomicReference<Job?>(null)
    private val reticleClearJob = AtomicReference<Job?>(null)
    private val frameChannel = Channel<PendingDisplayFrame>(Channel.CONFLATED)

    init {
        startFrameDecoder()
    }

    private fun startFrameDecoder() {
        controllerScope.launch(decodeDispatcher) {
            var lastGen = -1L
            var lastSeq = -1L
            for (pending in frameChannel) {
                if (disposed.get() || pending.gen != connectGen.get()) continue
                val seqLong = pending.seq.toLong()
                if (pending.gen == lastGen && seqLong < lastSeq) continue
                val bmp = bridge.decodeBitmap(pending.imageBytes) ?: continue
                if (disposed.get() || pending.gen != connectGen.get()) continue
                lastGen = pending.gen
                lastSeq = seqLong
                _uiState.update {
                    it.copy(
                        frameBitmap = bmp,
                        frameWidth = pending.width,
                        frameHeight = pending.height,
                    )
                }
            }
        }
    }

    private fun replaceSessionOp(block: suspend CoroutineScope.() -> Unit) {
        if (disposed.get()) return
        val job = controllerScope.launch(block = block)
        sessionOpJob.getAndSet(job)?.cancel()
    }

    private fun currentClient(): VirtualDisplayClientHandle? = synchronized(clientLock) { client }

    fun refreshAndAttach(preferredDisplayId: String? = null) {
        replaceSessionOp { runRefreshAndAttach(preferredDisplayId) }
    }

    fun refreshSessionsOnChange(preferredDisplayId: String? = null) {
        replaceSessionOp {
            val activeId = _uiState.value.activeSummary?.id
            if (currentClient() == null || activeId == null) {
                runRefreshAndAttach(preferredDisplayId)
                return@replaceSessionOp
            }
            val list = withContext(ioDispatcher) { bridge.fetchDisplays(baseWsUrl, token) }
            if (disposed.get() || list == null) return@replaceSessionOp
            _uiState.update {
                it.copy(
                    browserAvailable = list.browserAvailable,
                    computerUseEnabled = list.computerUseEnabled,
                    sessions = list.sessions,
                )
            }
            if (list.sessions.none { it.id == activeId }) {
                val next = preferredDisplayId?.let { id -> list.sessions.firstOrNull { it.id == id } }
                    ?: list.sessions.lastOrNull()
                if (next != null) attach(next.id) else {
                    disconnectClient()
                    _uiState.update { it.copy(activeSummary = null, frameBitmap = null, fingerprint = null) }
                }
            }
        }
    }

    private suspend fun runRefreshAndAttach(preferredDisplayId: String?) {
        _uiState.update { it.copy(isLoading = true, error = null) }
        val list = withContext(ioDispatcher) {
            bridge.fetchDisplays(baseWsUrl, token)
        }
        if (disposed.get()) return
        if (list == null) {
            _uiState.update {
                it.copy(
                    isLoading = false,
                    error = "Could not load virtual displays (check HTTPS/Tailscale connection & Desktop capability).",
                )
            }
            return
        }
        val target = preferredDisplayId?.let { id -> list.sessions.firstOrNull { it.id == id } }
            ?: list.sessions.lastOrNull()
        _uiState.update {
            it.copy(
                isLoading = false,
                browserAvailable = list.browserAvailable,
                computerUseEnabled = list.computerUseEnabled,
                sessions = list.sessions,
            )
        }
        if (target != null) {
            attach(target.id)
        } else {
            disconnectClient()
            _uiState.update { it.copy(activeSummary = null, frameBitmap = null, fingerprint = null) }
        }
    }

    fun launchNew(initialUrl: String? = null) {
        replaceSessionOp {
            _uiState.update { it.copy(isLoading = true, error = null) }
            val created = withContext(ioDispatcher) {
                bridge.createDisplay(baseWsUrl, token, initialUrl ?: "about:blank")
            }
            if (disposed.get()) return@replaceSessionOp
            if (created == null) {
                _uiState.update {
                    it.copy(
                        isLoading = false,
                        error = "Failed launching sandboxed virtual browser on host.",
                    )
                }
                return@replaceSessionOp
            }
            runRefreshAndAttach(created.id)
        }
    }

    fun attach(displayId: String) {
        if (disposed.get()) return
        disconnectClient()
        if (disposed.get()) return
        val wsUrl = bridge.deriveWsUrl(baseWsUrl)
        if (wsUrl == null) {
            _uiState.update {
                it.copy(error = "Virtual Browser requires encrypted wss:// (Tailscale HTTPS) or localhost.")
            }
            return
        }
        val myGen = connectGen.incrementAndGet()
        val listener = buildListener(myGen)
        val nextClient = bridge.createClient(wsUrl, token, listener)
        val installed = synchronized(clientLock) {
            if (disposed.get() || connectGen.get() != myGen) {
                false
            } else {
                client?.let { prev ->
                    prev.disconnect()
                    prev.close()
                }
                client = nextClient
                true
            }
        }
        if (!installed) {
            nextClient.disconnect()
            nextClient.close()
            return
        }
        val job = controllerScope.launch {
            runCatching { nextClient.connect(displayId, 8u, 72u) }
                .onFailure { err ->
                    if (!disposed.get() && myGen == connectGen.get()) {
                        _uiState.update {
                            it.copy(error = err.message ?: "Virtual display connection failed")
                        }
                    }
                }
        }
        connectJob.getAndSet(job)?.cancel()
    }

    private fun buildListener(myGen: Long): VirtualDisplayEventListener = object : VirtualDisplayEventListener {
        override fun onConnected(fingerprint: String, summary: CoreVirtualDisplaySummary) {
            if (disposed.get() || myGen != connectGen.get()) return
            _uiState.update {
                it.copy(
                    activeSummary = summary,
                    fingerprint = fingerprint,
                    frameWidth = summary.width.toInt(),
                    frameHeight = summary.height.toInt(),
                    error = null,
                )
            }
        }

        override fun onFrame(width: UShort, height: UShort, seq: UInt, mimeType: String, imageBytes: ByteArray) {
            if (disposed.get() || myGen != connectGen.get()) return
            frameChannel.trySend(
                PendingDisplayFrame(
                    gen = myGen,
                    width = width.toInt(),
                    height = height.toInt(),
                    seq = seq,
                    imageBytes = imageBytes,
                ),
            )
        }

        override fun onStateChanged(summary: CoreVirtualDisplaySummary) {
            if (disposed.get() || myGen != connectGen.get()) return
            _uiState.update { it.copy(activeSummary = summary) }
        }

        override fun onReticle(reticle: CoreDisplayReticle) {
            if (disposed.get() || myGen != connectGen.get()) return
            _uiState.update { it.copy(reticle = reticle) }
            val clearJob = controllerScope.launch {
                delay(reticle.expiresMs.toLong().coerceIn(400L, 4000L))
                if (!disposed.get() && myGen == connectGen.get()) {
                    _uiState.update { it.copy(reticle = null) }
                }
            }
            reticleClearJob.getAndSet(clearJob)?.cancel()
        }

        override fun onError(message: String) {
            if (disposed.get() || myGen != connectGen.get()) return
            _uiState.update { it.copy(error = message) }
        }

        override fun onClosed(reason: String) {
            if (disposed.get() || myGen != connectGen.get()) return
            _uiState.update {
                it.copy(activeSummary = null, frameBitmap = null, fingerprint = null, error = reason)
            }
        }
    }

    fun setControlMode(mode: String) {
        currentClient()?.setControlMode(mode)
    }

    fun sendClick(x: Double, y: Double) {
        currentClient()?.sendPointer("click", x, y, "left")
    }

    fun sendScroll(x: Double, y: Double, deltaX: Double, deltaY: Double) {
        currentClient()?.sendWheel(x, y, deltaX, deltaY)
    }

    fun navigate(rawUrl: String): Boolean {
        val safe = VirtualDisplayMath.normalizeUserUrl(rawUrl)
        if (safe == null) {
            _uiState.update { it.copy(error = "Only http://, https://, and about:blank URLs are allowed.") }
            return false
        }
        val active = _uiState.value.activeSummary
        if (active == null) {
            launchNew(safe)
            return true
        }
        val activeClient = currentClient()
        if (active.controlMode != "human_control") {
            activeClient?.setControlMode("human_control")
        }
        activeClient?.navigate(safe)
        return true
    }

    fun history(direction: String) {
        currentClient()?.history(direction)
    }

    fun sendText(text: String) {
        if (text.isNotEmpty()) currentClient()?.sendText(text)
    }

    fun sendKey(key: String) {
        val activeClient = currentClient() ?: return
        activeClient.sendKey(key, down = true, shift = false, ctrl = false, alt = false, meta = false)
        activeClient.sendKey(key, down = false, shift = false, ctrl = false, alt = false, meta = false)
    }

    fun destroyActive() {
        val id = _uiState.value.activeSummary?.id ?: return
        disconnectClient()
        replaceSessionOp {
            withContext(ioDispatcher) {
                bridge.closeDisplay(baseWsUrl, token, id)
            }
            if (!disposed.get()) runRefreshAndAttach(null)
        }
    }

    fun dispose() {
        if (!disposed.compareAndSet(false, true)) return
        sessionOpJob.getAndSet(null)?.cancel()
        disconnectClient()
        frameChannel.close()
        controllerJob.cancel()
    }

    private fun disconnectClient() {
        connectGen.incrementAndGet()
        connectJob.getAndSet(null)?.cancel()
        reticleClearJob.getAndSet(null)?.cancel()
        val prev = synchronized(clientLock) {
            val existing = client
            client = null
            existing
        }
        prev?.disconnect()
        prev?.close()
    }
}
