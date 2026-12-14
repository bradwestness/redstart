package cc.westness.redstart

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.redstart_core.PtyColor
import uniffi.redstart_core.PtyEventListener
import uniffi.redstart_core.PtyRow
import uniffi.redstart_core.PtyScreenSnapshot
import uniffi.redstart_core.PtySpan
import uniffi.redstart_core.RedstartPtyClient
import uniffi.redstart_core.coreIsSecurePtyUrl
import uniffi.redstart_core.corePtyColorToArgb
import uniffi.redstart_core.coreResolvePtyWsUrl

data class PendingSuggestedTerminalCommand(
    val command: String,
    val reason: String? = null,
    val cwd: String? = null,
)

enum class PrivateShellStatus {
    INSECURE_TRANSPORT,
    CONNECTING,
    CONNECTED,
    RECONNECTING,
    EXITED,
    ERROR,
    DISCONNECTED,
}

data class PrivateShellUiState(
    val status: PrivateShellStatus = PrivateShellStatus.DISCONNECTED,
    val statusMessage: String = "Disconnected",
    val reconnectAttempt: Int = 0,
    val shell: String = "",
    val cwd: String = "",
    val fingerprint: String = "",
    val snapshot: PtyScreenSnapshot? = null,
    val foregroundProcess: String? = null,
    val exitCode: Int? = null,
    val ctrlArmed: Boolean = false,
)

internal class PrivateShellController(
    private val baseWsUrl: String,
    private val token: String?,
    private val initialCwd: String?,
    private val scope: CoroutineScope,
) {
    private val _uiState = MutableStateFlow(PrivateShellUiState())
    val uiState: StateFlow<PrivateShellUiState> = _uiState.asStateFlow()

    private val connectEpoch = AtomicLong(0L)

    @Volatile
    private var client: RedstartPtyClient? = null
    private var connectJob: Job? = null

    @Volatile
    private var lastCols: UShort = DEFAULT_PTY_COLS

    @Volatile
    private var lastRows: UShort = DEFAULT_PTY_ROWS

    fun connect(cols: UShort = lastCols, rows: UShort = lastRows) {
        disconnect()
        val myEpoch = connectEpoch.incrementAndGet()
        lastCols = cols
        lastRows = rows
        val ptyUrl = coreResolvePtyWsUrl(baseWsUrl.trim())
        if (!coreIsSecurePtyUrl(ptyUrl)) {
            _uiState.value = PrivateShellUiState(
                status = PrivateShellStatus.INSECURE_TRANSPORT,
                statusMessage = "HTTPS/WSS required",
            )
            return
        }
        _uiState.value = PrivateShellUiState(
            status = PrivateShellStatus.CONNECTING,
            statusMessage = "Handshaking E2EE…",
        )
        val next = RedstartPtyClient(
            url = ptyUrl,
            token = token?.takeIf { it.isNotBlank() },
            cols = cols,
            rows = rows,
            cwd = initialCwd?.takeIf { it.isNotBlank() },
            listener = createListener(myEpoch),
        )
        client = next
        connectJob = scope.launch(Dispatchers.IO) {
            runCatching { next.connect() }
                .onFailure { err ->
                    if (connectEpoch.get() == myEpoch && client === next) {
                        _uiState.update {
                            it.copy(
                                status = PrivateShellStatus.ERROR,
                                statusMessage = err.message ?: "Connection failed",
                            )
                        }
                    }
                }
        }
    }

    private fun createListener(myEpoch: Long): PtyEventListener = object : PtyEventListener {
        override fun onConnected(shell: String, cwd: String, fingerprint: String) {
            if (connectEpoch.get() != myEpoch) return
            _uiState.update {
                it.copy(
                    status = PrivateShellStatus.CONNECTED,
                    statusMessage = "Connected",
                    reconnectAttempt = 0,
                    shell = shell,
                    cwd = cwd,
                    fingerprint = fingerprint,
                    exitCode = null,
                )
            }
        }

        override fun onReconnecting(attempt: UInt, reason: String) {
            if (connectEpoch.get() != myEpoch) return
            val attemptNum = attempt.toInt().coerceAtLeast(1)
            _uiState.update { prev ->
                applyPrivateShellReconnecting(prev, attemptNum, reason)
            }
        }

        override fun onScreenUpdated(snapshot: PtyScreenSnapshot) {
            if (connectEpoch.get() != myEpoch) return
            _uiState.update { it.copy(snapshot = snapshot) }
        }

        override fun onForegroundProcessChanged(process: String?) {
            if (connectEpoch.get() != myEpoch) return
            _uiState.update { it.copy(foregroundProcess = process?.takeIf { p -> p.isNotBlank() }) }
        }

        override fun onExited(exitCode: Int) {
            if (connectEpoch.get() != myEpoch) return
            _uiState.update {
                it.copy(
                    status = PrivateShellStatus.EXITED,
                    statusMessage = "Exited ($exitCode)",
                    exitCode = exitCode,
                )
            }
        }

        override fun onError(message: String) {
            if (connectEpoch.get() != myEpoch) return
            _uiState.update {
                it.copy(
                    status = PrivateShellStatus.ERROR,
                    statusMessage = message,
                    foregroundProcess = null,
                )
            }
        }

        override fun onClosed() {
            if (connectEpoch.get() != myEpoch) return
            _uiState.update { prev ->
                if (
                    prev.status == PrivateShellStatus.CONNECTED ||
                    prev.status == PrivateShellStatus.CONNECTING ||
                    prev.status == PrivateShellStatus.RECONNECTING
                ) {
                    prev.copy(
                        status = PrivateShellStatus.DISCONNECTED,
                        statusMessage = "Disconnected",
                        reconnectAttempt = 0,
                        foregroundProcess = null,
                    )
                } else {
                    prev
                }
            }
        }
    }

    fun toggleCtrl() {
        _uiState.update { it.copy(ctrlArmed = !it.ctrlArmed) }
    }

    fun sendTypedText(text: String) {
        if (text.isEmpty() || _uiState.value.status != PrivateShellStatus.CONNECTED) return
        val armed = _uiState.value.ctrlArmed
        val sent = client?.sendTextNow(text, armed) ?: false
        if (sent && armed) {
            _uiState.update { it.copy(ctrlArmed = false) }
        }
    }

    fun sendBytes(bytes: ByteArray): Boolean {
        if (bytes.isEmpty() || _uiState.value.status != PrivateShellStatus.CONNECTED) return false
        return client?.sendBytesNow(bytes) ?: false
    }

    fun resize(cols: UShort, rows: UShort) {
        lastCols = cols
        lastRows = rows
        client?.updateSizeNow(cols, rows)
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

    fun disconnect() {
        connectEpoch.incrementAndGet()
        connectJob?.cancel()
        connectJob = null
        val prev = client
        client = null
        if (prev != null) {
            runCatching { prev.disconnect() }
            runCatching { prev.close() }
        }
    }

    companion object {
        val DEFAULT_PTY_COLS: UShort = 80u
        val DEFAULT_PTY_ROWS: UShort = 24u
    }
}

internal fun PrivateShellUiState.hasRunningForegroundJob(): Boolean =
    (status == PrivateShellStatus.CONNECTED || status == PrivateShellStatus.RECONNECTING) &&
        !foregroundProcess.isNullOrBlank()

internal fun PrivateShellStatus.showsStatusBanner(): Boolean = when (this) {
    PrivateShellStatus.RECONNECTING,
    PrivateShellStatus.EXITED,
    PrivateShellStatus.ERROR,
    PrivateShellStatus.DISCONNECTED,
    -> true
    else -> false
}

internal fun applyPrivateShellReconnecting(
    prev: PrivateShellUiState,
    attempt: Int,
    reason: String,
): PrivateShellUiState {
    val cleanReason = reason.trim().take(80)
    val suffix = if (cleanReason.isNotEmpty() && !cleanReason.equals("Connection interrupted", ignoreCase = true)) {
        " ($cleanReason)"
    } else {
        ""
    }
    return prev.copy(
        status = PrivateShellStatus.RECONNECTING,
        reconnectAttempt = attempt,
        statusMessage = "Reconnecting shell · attempt $attempt$suffix",
    )
}

internal fun ptyColorToComposeColor(
    color: PtyColor,
    fallback: Color,
    darkTheme: Boolean,
    resolveArgb: (PtyColor, Boolean) -> UInt? = ::corePtyColorToArgb,
): Color = resolveArgb(color, darkTheme)?.let { Color(it.toLong() and 0xFFFFFFFFL) } ?: fallback

internal fun buildPtyRowAnnotatedString(
    row: PtyRow,
    defaultFg: Color,
    defaultBg: Color,
    cursorBg: Color,
    cursorFg: Color,
    darkTheme: Boolean,
    resolveArgb: (PtyColor, Boolean) -> UInt? = ::corePtyColorToArgb,
): AnnotatedString = buildAnnotatedString {
    for (span in row.spans) {
        val baseStyle = buildPtySpanStyle(span, defaultFg, defaultBg, darkTheme, resolveArgb)
        val style = if (span.isCursor) {
            baseStyle.copy(color = cursorFg, background = cursorBg)
        } else {
            baseStyle
        }
        pushStyle(style)
        append(span.text)
        pop()
    }
}

private fun buildPtySpanStyle(
    span: PtySpan,
    defaultFg: Color,
    defaultBg: Color,
    darkTheme: Boolean,
    resolveArgb: (PtyColor, Boolean) -> UInt?,
): SpanStyle {
    val rawFg = ptyColorToComposeColor(span.fg, defaultFg, darkTheme, resolveArgb)
    val rawBg = ptyColorToComposeColor(span.bg, defaultBg, darkTheme, resolveArgb)
    val fg = if (span.inverse) rawBg else rawFg
    val bg = if (span.inverse) rawFg else rawBg
    return SpanStyle(
        color = fg,
        background = if (bg == defaultBg) Color.Unspecified else bg,
        fontWeight = if (span.bold) FontWeight.Bold else null,
        fontStyle = if (span.italic) FontStyle.Italic else null,
        textDecoration = if (span.underline) TextDecoration.Underline else null,
    )
}
