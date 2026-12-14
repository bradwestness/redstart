package cc.westness.redstart

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.redstart_core.PtyColor
import uniffi.redstart_core.PtyRow
import uniffi.redstart_core.PtySpan

@RunWith(RobolectricTestRunner::class)
class PrivateShellControllerTest {
    private val testColorResolver: (PtyColor, Boolean) -> UInt? = { color, _ ->
        when (color) {
            is PtyColor.Default -> null
            is PtyColor.Rgb -> (0xFF000000u or (color.r.toUInt() shl 16) or (color.g.toUInt() shl 8) or color.b.toUInt())
            is PtyColor.Indexed -> 0xFF34D399u
        }
    }

    @Test
    fun `applyPhoneBridgeEventToState stores SuggestTerminalCommand suggestion`() {
        val suggestion = PendingSuggestedTerminalCommand(
            command = "gh auth login --web",
            reason = "Sign in to GitHub",
            cwd = "/tmp/demo",
        )
        val updated = applyPhoneBridgeEventToState(
            RedstartUiState(),
            PhoneBridgeEvent.SuggestTerminalCommand(suggestion),
        )
        assertEquals(suggestion, updated.pendingSuggestedCommand)
    }

    @Test
    fun `parseLocalSlashCommand recognizes shell aliases`() {
        assertEquals(LocalSlashAction.OpenPrivateShell(null), parseLocalSlashCommand("/shell"))
        assertEquals(LocalSlashAction.OpenPrivateShell("/tmp"), parseLocalSlashCommand("/pty /tmp"))
        assertEquals(LocalSlashAction.OpenPrivateShell(null), parseLocalSlashCommand("/terminal"))
    }

    @Test
    fun `ptyColorToComposeColor and row builder preserve spans and inverse cursor`() {
        val rgb = ptyColorToComposeColor(
            PtyColor.Rgb(10u, 20u, 30u),
            Color.White,
            darkTheme = true,
            resolveArgb = testColorResolver,
        )
        assertEquals(Color(10, 20, 30), rgb)
        val row = PtyRow(
            spans = listOf(
                PtySpan(
                    text = "a",
                    fg = PtyColor.Default,
                    bg = PtyColor.Default,
                    bold = true,
                    italic = false,
                    underline = false,
                    inverse = false,
                    isCursor = false,
                ),
                PtySpan(
                    text = "b",
                    fg = PtyColor.Default,
                    bg = PtyColor.Default,
                    bold = true,
                    italic = false,
                    underline = false,
                    inverse = false,
                    isCursor = true,
                ),
                PtySpan(
                    text = "c",
                    fg = PtyColor.Default,
                    bg = PtyColor.Default,
                    bold = true,
                    italic = false,
                    underline = false,
                    inverse = false,
                    isCursor = false,
                ),
            ),
        )
        val annotated = buildPtyRowAnnotatedString(
            row = row,
            defaultFg = Color.White,
            defaultBg = Color.Black,
            cursorBg = Color.Red,
            cursorFg = Color.Black,
            darkTheme = true,
            resolveArgb = testColorResolver,
        )
        assertEquals("abc", annotated.text)
        val cursorSpan = annotated.spanStyles.firstOrNull { it.item.background == Color.Red }
        assertNotNull(cursorSpan)
        assertEquals(1, cursorSpan!!.start)
        assertEquals(2, cursorSpan.end)
    }

    @Test
    fun `buildPtyRowAnnotatedString renders cursor on surrogate pair emoji without splitting`() {
        val row = PtyRow(
            spans = listOf(
                PtySpan(
                    text = "🚀",
                    fg = PtyColor.Default,
                    bg = PtyColor.Default,
                    bold = false,
                    italic = false,
                    underline = false,
                    inverse = false,
                    isCursor = true,
                ),
                PtySpan(
                    text = "x",
                    fg = PtyColor.Default,
                    bg = PtyColor.Default,
                    bold = false,
                    italic = false,
                    underline = false,
                    inverse = false,
                    isCursor = false,
                ),
            ),
        )
        val annotated = buildPtyRowAnnotatedString(
            row = row,
            defaultFg = Color.White,
            defaultBg = Color.Black,
            cursorBg = Color.Red,
            cursorFg = Color.Black,
            darkTheme = true,
            resolveArgb = testColorResolver,
        )
        assertEquals("🚀x", annotated.text)
        assertEquals(0x1F680, annotated.text.codePointAt(0))
        val cursorSpan = annotated.spanStyles.firstOrNull { it.item.background == Color.Red }
        assertNotNull(cursorSpan)
        assertEquals(0, cursorSpan!!.start)
        assertEquals(2, cursorSpan.end)
    }

    @Test
    fun `stripSentinelSpace handles leading and trailing sentinel`() {
        assertEquals("x", stripSentinelSpace(" x"))
        assertEquals("x", stripSentinelSpace("x "))
        assertEquals(" ", stripSentinelSpace("  "))
    }

    @Test
    fun `applyPrivateShellReconnecting preserves terminal screen and metadata`() {
        val initial = PrivateShellUiState(
            status = PrivateShellStatus.CONNECTED,
            statusMessage = "Connected",
            shell = "zsh",
            cwd = "/var/home/brad/source/repos/redstart",
            fingerprint = "A1B2-C3D4",
            foregroundProcess = "cargo",
            ctrlArmed = true,
        )
        val reconnecting = applyPrivateShellReconnecting(
            prev = initial,
            attempt = 2,
            reason = "WebSocket closed",
        )
        assertEquals(PrivateShellStatus.RECONNECTING, reconnecting.status)
        assertEquals(2, reconnecting.reconnectAttempt)
        assertEquals("Reconnecting shell · attempt 2 (WebSocket closed)", reconnecting.statusMessage)
        assertEquals("zsh", reconnecting.shell)
        assertEquals("/var/home/brad/source/repos/redstart", reconnecting.cwd)
        assertEquals("A1B2-C3D4", reconnecting.fingerprint)
        assertEquals("cargo", reconnecting.foregroundProcess)
    }
}
