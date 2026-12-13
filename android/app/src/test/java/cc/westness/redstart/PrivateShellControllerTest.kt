package cc.westness.redstart

import androidx.compose.ui.graphics.Color
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.redstart_core.PtyColor
import uniffi.redstart_core.PtyRow
import uniffi.redstart_core.PtySpan

@RunWith(RobolectricTestRunner::class)
class PrivateShellControllerTest {
    @Test
    fun `applyCtrlModifier maps ascii control chords and passes through normal text`() {
        assertArrayEquals(byteArrayOf(0x03), applyCtrlModifier("c", ctrlArmed = true))
        assertArrayEquals(byteArrayOf(0x04), applyCtrlModifier("D", ctrlArmed = true))
        assertArrayEquals(byteArrayOf(0x0C), applyCtrlModifier("l", ctrlArmed = true))
        assertArrayEquals(byteArrayOf(0x1A), applyCtrlModifier("z", ctrlArmed = true))
        assertArrayEquals(byteArrayOf(0x1B), applyCtrlModifier("[", ctrlArmed = true))
        assertArrayEquals("hello".toByteArray(), applyCtrlModifier("hello", ctrlArmed = false))
    }

    @Test
    fun `parsePhoneBridgeEvent sanitizes suggest_terminal_command control chars and bidi`() {
        val raw = JSONObject().apply {
            put("action", "suggest_terminal_command")
            put("command", "  gh auth login\r\nrm -rf /\u001B[31m\u202E  ")
            put("reason", "Sign in to GitHub\nprivately")
            put("cwd", "/tmp/demo\r\n")
        }
        val ev = parsePhoneBridgeEvent(raw) as? PhoneBridgeEvent.SuggestTerminalCommand
        assertNotNull(ev)
        assertEquals("gh auth loginrm -rf /[31m", ev!!.suggestion.command)
        assertEquals("Sign in to GitHubprivately", ev.suggestion.reason)
        assertEquals("/tmp/demo", ev.suggestion.cwd)

        val controlOnly = JSONObject().apply {
            put("action", "suggest_terminal_command")
            put("command", "\r\n\t\u001B")
        }
        assertNull(parsePhoneBridgeEvent(controlOnly))
    }

    @Test
    fun `parseLocalSlashCommand recognizes shell aliases`() {
        assertEquals(LocalSlashAction.OpenPrivateShell(null), parseLocalSlashCommand("/shell"))
        assertEquals(LocalSlashAction.OpenPrivateShell("/tmp"), parseLocalSlashCommand("/pty /tmp"))
        assertEquals(LocalSlashAction.OpenPrivateShell(null), parseLocalSlashCommand("/terminal"))
    }

    @Test
    fun `ptyColorToComposeColor and row builder preserve spans and inverse cursor`() {
        val rgb = ptyColorToComposeColor(PtyColor.Rgb(10u, 20u, 30u), Color.White, darkTheme = true)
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
        )
        assertEquals("abc", annotated.text)
        val cursorSpan = annotated.spanStyles.firstOrNull { it.item.background == Color.Red }
        assertNotNull(cursorSpan)
        assertEquals(1, cursorSpan!!.start)
        assertEquals(2, cursorSpan.end)
    }

    @Test
    fun `parsePhoneBridgeEvent maps JSON null reason and cwd to Kotlin null`() {
        val raw = JSONObject().apply {
            put("action", "suggest_terminal_command")
            put("command", "ls -la")
            put("reason", JSONObject.NULL)
            put("cwd", JSONObject.NULL)
        }
        val ev = parsePhoneBridgeEvent(raw) as? PhoneBridgeEvent.SuggestTerminalCommand
        assertNotNull(ev)
        assertEquals("ls -la", ev!!.suggestion.command)
        assertNull(ev.suggestion.reason)
        assertNull(ev.suggestion.cwd)

        val nullCmd = JSONObject().apply {
            put("action", "suggest_terminal_command")
            put("command", JSONObject.NULL)
        }
        assertNull(parsePhoneBridgeEvent(nullCmd))
    }

    @Test
    fun `sanitizeSuggestedTerminalCommand strips invisible format and Unicode tag characters`() {
        val tagChar = String(Character.toChars(0xE0001))
        val raw = "echo\u200B \uFEFFhi\u00AD\u034F\u2060${tagChar}ok"
        assertEquals("echo hiok", sanitizeSuggestedTerminalCommand(raw))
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
        )
        assertEquals("🚀x", annotated.text)
        assertEquals(0x1F680, annotated.text.codePointAt(0))
        val cursorSpan = annotated.spanStyles.firstOrNull { it.item.background == Color.Red }
        assertNotNull(cursorSpan)
        assertEquals(0, cursorSpan!!.start)
        assertEquals(2, cursorSpan.end)
    }

    @Test
    fun `normalizeTerminalNewlines and stripSentinelSpace handle CRLF and leading or trailing sentinel`() {
        assertEquals("a\rb\rc", normalizeTerminalNewlines("a\r\nb\nc"))
        assertEquals("x", stripSentinelSpace(" x"))
        assertEquals("x", stripSentinelSpace("x "))
        assertEquals(" ", stripSentinelSpace("  "))
    }
}
