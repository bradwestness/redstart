package cc.westness.redstart

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class PhoneBridgeDialogsTest {
    @Test
    fun parsesSpeakClipboardFileAndUrlBridgeEvents() {
        val speak = parsePhoneBridgeEvent(
            JSONObject("""{"action":"speak","text":"Build is green","interrupt":true}"""),
        ) as PhoneBridgeEvent.Speak
        assertEquals("Build is green", speak.text)
        assertTrue(speak.interrupt)

        val clip = parsePhoneBridgeEvent(
            JSONObject("""{"action":"copy_clipboard","text":"ssh host","label":"SSH","sensitive":true}"""),
        ) as PhoneBridgeEvent.CopyClipboard
        assertEquals("ssh host", clip.clip.text)
        assertEquals("SSH", clip.clip.label)
        assertTrue(clip.clip.sensitive)

        val file = parsePhoneBridgeEvent(
            JSONObject("""{"action":"receive_file","cwd":"/repo","path":"out/app.apk","filename":"app.apk","sizeBytes":2048,"label":"APK"}"""),
        ) as PhoneBridgeEvent.ReceiveFile
        assertEquals("app.apk", file.file.filename)
        assertEquals(2048L, file.file.sizeBytes)

        assertNull(parsePhoneBridgeEvent(JSONObject("""{"action":"open_url","url":"javascript:alert(1)"}""")))
        assertNull(parsePhoneBridgeEvent(JSONObject("""{"action":"speak","text":"   "}""")))
    }
}
