package cc.westness.redstart

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.redstart_core.PtyColor
import uniffi.redstart_core.PtyEventListener
import uniffi.redstart_core.PtyRow
import uniffi.redstart_core.PtyScreenSnapshot
import uniffi.redstart_core.RedstartPtyClient
import uniffi.redstart_core.coreIsSecurePtyUrl
import uniffi.redstart_core.coreResolvePtyWsUrl

private const val MAX_SUGGESTED_CMD_CHARS = 2048

data class PendingSuggestedTerminalCommand(
    val command: String,
    val reason: String? = null,
    val cwd: String? = null,
)

private fun isUnsafeSuggestedCommandCodePoint(cp: Int): Boolean = when (cp) {
    in 0x00..0x1F,
    0x7F,
    in 0x80..0x9F,
    0x00AD,
    0x034F,
    0x061C,
    in 0x200B..0x200F,
    in 0x2028..0x202E,
    in 0x2060..0x2064,
    in 0x2066..0x2069,
    0xFEFF,
    in 0xE0000..0xE007F,
    -> true
    else -> false
}

internal fun sanitizeSuggestedTerminalCommand(raw: String): String? {
    val sb = StringBuilder(raw.length.coerceAtMost(MAX_SUGGESTED_CMD_CHARS))
    var count = 0
    var i = 0
    while (i < raw.length && count < MAX_SUGGESTED_CMD_CHARS) {
        val cp = raw.codePointAt(i)
        val charCount = Character.charCount(cp)
        if (!isUnsafeSuggestedCommandCodePoint(cp)) {
            sb.appendCodePoint(cp)
            count += 1
        }
        i += charCount
    }
    return sb.toString().trim().takeIf { it.isNotEmpty() }
}


enum class PrivateShellStatus {
    INSECURE_TRANSPORT,
    CONNECTING,
    CONNECTED,
    EXITED,
    ERROR,
    DISCONNECTED,
}

data class PrivateShellUiState(
    val status: PrivateShellStatus = PrivateShellStatus.DISCONNECTED,
    val statusMessage: String = "Disconnected",
    val shell: String = "",
    val cwd: String = "",
    val fingerprint: String = "",
    val snapshot: PtyScreenSnapshot? = null,
    val exitCode: Int? = null,
    val ctrlArmed: Boolean = false,
)

private sealed interface PtyCommand {
    class SendInput(val bytes: ByteArray) : PtyCommand
    class Resize(val cols: UShort, val rows: UShort) : PtyCommand
}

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
    private var outboundJob: Job? = null

    @Volatile
    private var outboundChannel: Channel<PtyCommand>? = null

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
        val channel = Channel<PtyCommand>(capacity = OUTBOUND_CHANNEL_CAPACITY)
        val listener = createListener(myEpoch, cols, rows, channel)
        val next = RedstartPtyClient(
            url = ptyUrl,
            token = token?.takeIf { it.isNotBlank() },
            cols = cols,
            rows = rows,
            cwd = initialCwd?.takeIf { it.isNotBlank() },
            listener = listener,
        )
        client = next
        outboundChannel = channel
        val connected = CompletableDeferred<Boolean>()
        connectJob = scope.launch(Dispatchers.IO) {
            runCatching { next.connect() }
                .onSuccess { connected.complete(true) }
                .onFailure { err ->
                    connected.complete(false)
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
        outboundJob = scope.launch(Dispatchers.IO) {
            if (!connected.await()) return@launch
            for (cmd in channel) {
                if (connectEpoch.get() != myEpoch) break
                when (cmd) {
                    is PtyCommand.SendInput -> runCatching { next.sendInput(cmd.bytes) }
                    is PtyCommand.Resize -> runCatching { next.resize(cmd.cols, cmd.rows) }
                }
            }
        }
    }

    private fun createListener(
        myEpoch: Long,
        handshakeCols: UShort,
        handshakeRows: UShort,
        channel: Channel<PtyCommand>,
    ): PtyEventListener = object : PtyEventListener {
        override fun onConnected(shell: String, cwd: String, fingerprint: String) {
            if (connectEpoch.get() != myEpoch) return
            _uiState.update {
                it.copy(
                    status = PrivateShellStatus.CONNECTED,
                    statusMessage = "Connected",
                    shell = shell,
                    cwd = cwd,
                    fingerprint = fingerprint,
                    exitCode = null,
                )
            }
            val curCols = lastCols
            val curRows = lastRows
            if (curCols != handshakeCols || curRows != handshakeRows) {
                channel.trySend(PtyCommand.Resize(curCols, curRows))
            }
        }

        override fun onScreenUpdated(snapshot: PtyScreenSnapshot) {
            if (connectEpoch.get() != myEpoch) return
            _uiState.update { it.copy(snapshot = snapshot) }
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
                )
            }
        }

        override fun onClosed() {
            if (connectEpoch.get() != myEpoch) return
            _uiState.update { prev ->
                if (prev.status == PrivateShellStatus.CONNECTED || prev.status == PrivateShellStatus.CONNECTING) {
                    prev.copy(status = PrivateShellStatus.DISCONNECTED, statusMessage = "Disconnected")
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
        if (text.isEmpty()) return
        val armed = _uiState.value.ctrlArmed
        if (sendBytes(applyCtrlModifier(text, armed)) && armed) {
            _uiState.update { it.copy(ctrlArmed = false) }
        }
    }

    fun sendBytes(bytes: ByteArray): Boolean {
        if (bytes.isEmpty() || _uiState.value.status != PrivateShellStatus.CONNECTED) return false
        val channel = outboundChannel ?: return false
        if (!channel.trySend(PtyCommand.SendInput(bytes)).isSuccess) return false
        if ((_uiState.value.snapshot?.scrollbackOffset ?: 0u) > 0u) {
            setScrollback(0u)
        }
        return true
    }

    fun resize(cols: UShort, rows: UShort) {
        if (cols == lastCols && rows == lastRows) return
        lastCols = cols
        lastRows = rows
        outboundChannel?.trySend(PtyCommand.Resize(cols, rows))
    }

    fun setScrollback(offset: UInt) {
        val active = client ?: return
        val snap = runCatching { active.setScrollback(offset) }.getOrNull() ?: return
        _uiState.update { it.copy(snapshot = snap) }
    }

    fun disconnect() {
        connectEpoch.incrementAndGet()
        connectJob?.cancel()
        connectJob = null
        outboundJob?.cancel()
        outboundJob = null
        outboundChannel?.close()
        outboundChannel = null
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
        private const val OUTBOUND_CHANNEL_CAPACITY = 64
    }
}

internal fun applyCtrlModifier(text: String, ctrlArmed: Boolean): ByteArray {
    if (!ctrlArmed || text.isEmpty()) return text.toByteArray(Charsets.UTF_8)
    val first = text[0]
    val ctrlByte: Byte? = when (first) {
        in 'a'..'z' -> (first.code - 'a'.code + 1).toByte()
        in 'A'..'Z' -> (first.code - 'A'.code + 1).toByte()
        '@' -> 0x00
        '[' -> 0x1B
        '\\' -> 0x1C
        ']' -> 0x1D
        '^' -> 0x1E
        '_' -> 0x1F
        '?' -> 0x7F
        else -> null
    }
    if (ctrlByte == null) return text.toByteArray(Charsets.UTF_8)
    val rest = if (text.length > 1) text.substring(1).toByteArray(Charsets.UTF_8) else ByteArray(0)
    return byteArrayOf(ctrlByte) + rest
}

internal fun ptyColorToComposeColor(color: PtyColor, fallback: Color, darkTheme: Boolean): Color = when (color) {
    is PtyColor.Default -> fallback
    is PtyColor.Rgb -> Color(color.r.toInt(), color.g.toInt(), color.b.toInt())
    is PtyColor.Indexed -> ansi256ToColor(color.idx.toInt(), darkTheme)
}

private val ANSI_16_DARK = longArrayOf(
    0xFF1C212B, 0xFFF87171, 0xFF34D399, 0xFFFBBF24, 0xFF60A5FA, 0xFFC084FC, 0xFF22D3EE, 0xFFE6EDF3,
    0xFF6B7280, 0xFFFCA5A5, 0xFF6EE7B7, 0xFFFDE68A, 0xFF93C5FD, 0xFFD8B4FE, 0xFF67E8F9, 0xFFFFFFFF,
)

private val ANSI_16_LIGHT = longArrayOf(
    0xFF1F2937, 0xFFDC2626, 0xFF059669, 0xFFB45309, 0xFF2563EB, 0xFF7C3AED, 0xFF0891B2, 0xFF181C24,
    0xFF6B7280, 0xFFEF4444, 0xFF10B981, 0xFFD97706, 0xFF3B82F6, 0xFF8B5CF6, 0xFF06B6D4, 0xFF111827,
)

internal fun ansi256ToColor(idx: Int, darkTheme: Boolean): Color {
    val clamped = idx.coerceIn(0, 255)
    if (clamped < 16) {
        val palette = if (darkTheme) ANSI_16_DARK else ANSI_16_LIGHT
        return Color(palette[clamped])
    }
    if (clamped < 232) {
        val c = clamped - 16
        val r = c / 36
        val g = (c % 36) / 6
        val b = c % 6
        fun level(v: Int): Int = if (v == 0) 0 else 55 + v * 40
        return Color(level(r), level(g), level(b))
    }
    val gray = 8 + (clamped - 232) * 10
    return Color(gray, gray, gray)
}

internal fun buildPtyRowAnnotatedString(
    row: PtyRow,
    defaultFg: Color,
    defaultBg: Color,
    cursorBg: Color,
    cursorFg: Color,
    darkTheme: Boolean,
): AnnotatedString = buildAnnotatedString {
    for (span in row.spans) {
        val baseStyle = buildPtySpanStyle(span, defaultFg, defaultBg, darkTheme)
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
    span: uniffi.redstart_core.PtySpan,
    defaultFg: Color,
    defaultBg: Color,
    darkTheme: Boolean,
): SpanStyle {
    val rawFg = ptyColorToComposeColor(span.fg, defaultFg, darkTheme)
    val rawBg = ptyColorToComposeColor(span.bg, defaultBg, darkTheme)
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

