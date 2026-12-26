package cc.westness.redstart

import android.app.Application
import android.content.Context
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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

    @Test
    fun sessionScopedBridgeEventsIgnoreWrongSessionForDialogsBannersAndFiles() {
        val current = RedstartUiState(sessionId = "s-active", cwd = "/repo")

        val imgEv = parsePhoneBridgeEvent(
            JSONObject(
                """{"action":"receive_file","sessionId":"s-other","cwd":"/repo","path":"shots/out.png","filename":"out.png","sizeBytes":512}""",
            ),
        ) as PhoneBridgeEvent.ReceiveFile
        assertEquals("s-other", imgEv.file.sessionId)
        assertNull(resolveInlineSharedMediaForState(current, imgEv.file))
        val afterWrongImg = applyPhoneBridgeEventToState(current, imgEv)
        assertEquals(current, afterWrongImg)
        assertNull(afterWrongImg.pendingPhoneFile)
        assertTrue(afterWrongImg.items.isEmpty())

        val apkEv = parsePhoneBridgeEvent(
            JSONObject(
                """{"action":"receive_file","sessionId":"s-other","cwd":"/repo","path":"out/app.apk","filename":"app.apk","sizeBytes":2048}""",
            ),
        ) as PhoneBridgeEvent.ReceiveFile
        assertEquals(current, applyPhoneBridgeEventToState(current, apkEv))

        val urlEv = parsePhoneBridgeEvent(
            JSONObject("""{"action":"open_url","sessionId":"s-other","url":"https://example.com"}"""),
        ) as PhoneBridgeEvent.OpenUrl
        assertEquals(current, applyPhoneBridgeEventToState(current, urlEv))

        val clipEv = parsePhoneBridgeEvent(
            JSONObject("""{"action":"copy_clipboard","sessionId":"s-other","text":"secret","label":"Token"}"""),
        ) as PhoneBridgeEvent.CopyClipboard
        assertEquals(current, applyPhoneBridgeEventToState(current, clipEv))

        val speakEv = parsePhoneBridgeEvent(
            JSONObject("""{"action":"speak","sessionId":"s-other","text":"Done elsewhere"}"""),
        ) as PhoneBridgeEvent.Speak
        assertEquals(current, applyPhoneBridgeEventToState(current, speakEv))

        val otherSuggestEv = PhoneBridgeEvent.SuggestTerminalCommand(
            PendingSuggestedTerminalCommand(
                command = "gh auth login",
                reason = "Other session",
                cwd = "/repo-other",
                sessionId = "s-other",
            ),
        )
        assertEquals(current, applyPhoneBridgeEventToState(current, otherSuggestEv))

        // Matching session applies cleanly across all five action types.
        val matchingSuggest = applyPhoneBridgeEventToState(
            current,
            PhoneBridgeEvent.SuggestTerminalCommand(otherSuggestEv.suggestion.copy(sessionId = "s-active")),
        )
        assertEquals("gh auth login", matchingSuggest.pendingSuggestedCommand?.command)
        assertEquals("s-active", matchingSuggest.pendingSuggestedCommand?.sessionId)

        val unscopedSuggest = applyPhoneBridgeEventToState(
            current,
            PhoneBridgeEvent.SuggestTerminalCommand(otherSuggestEv.suggestion.copy(sessionId = null)),
        )
        assertEquals("gh auth login", unscopedSuggest.pendingSuggestedCommand?.command)
        val matchingImg = applyPhoneBridgeEventToState(current, PhoneBridgeEvent.ReceiveFile(imgEv.file.copy(sessionId = "s-active")))
        assertEquals(1, matchingImg.items.size)
        assertEquals("shots/out.png", (matchingImg.items.first() as TimelineItem.SharedMedia).path)

        val matchingApk = applyPhoneBridgeEventToState(current, PhoneBridgeEvent.ReceiveFile(apkEv.file.copy(sessionId = "s-active")))
        assertEquals("app.apk", matchingApk.pendingPhoneFile?.filename)

        val matchingUrl = applyPhoneBridgeEventToState(current, urlEv.copy(sessionId = "s-active"))
        assertEquals("https://example.com", matchingUrl.pendingPhoneUrl)

        val matchingClip = applyPhoneBridgeEventToState(current, PhoneBridgeEvent.CopyClipboard(clipEv.clip.copy(sessionId = "s-active")))
        assertEquals("secret", matchingClip.pendingPhoneClipboard?.text)

        val matchingSpeak = applyPhoneBridgeEventToState(current, speakEv.copy(sessionId = "s-active"))
        assertEquals("Done elsewhere", matchingSpeak.bannerMessage)

        // Unscoped events (no sessionId) or states without an active session still apply.
        val unscopedUrl = applyPhoneBridgeEventToState(current, urlEv.copy(sessionId = null))
        assertEquals("https://example.com", unscopedUrl.pendingPhoneUrl)
        val noSessionUrl = applyPhoneBridgeEventToState(RedstartUiState(sessionId = null, cwd = "/repo"), urlEv)
        assertEquals("https://example.com", noSessionUrl.pendingPhoneUrl)
    }

    @Test
    fun dispatcherSuppressesTtsAndDialogsForMismatchedSessionSpeakAndReceiveFile() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE).edit().clear().commit()
        val vm = RedstartViewModel(app)
        try {
            val stateField = RedstartViewModel::class.java.getDeclaredField("_state").apply { isAccessible = true }
            @Suppress("UNCHECKED_CAST")
            val vmState = stateField.get(vm) as MutableStateFlow<RedstartUiState>
            val voiceField = RedstartViewModel::class.java.getDeclaredField("voice").apply { isAccessible = true }
            val vmVoice = voiceField.get(vm) as VoiceController

            vmState.update { it.copy(isConnected = true, sessionId = "s-active", cwd = "/repo") }
            val epoch = vm.rt.connectionEpoch.get()

            // Mismatched session speak must NOT trigger TTS or overwrite banner.
            vm.eventCoordinator.rawDispatcher.applyPhoneBridgeEvent(
                epoch,
                JSONObject("""{"action":"speak","sessionId":"s-other","text":"Background task done"}"""),
            )
            assertFalse(vmVoice.hasActiveSpeech())
            assertNull(vm.state.value.bannerMessage)

            // Mismatched session receive_file (image and APK) must NOT inject inline media or modal dialog.
            vm.eventCoordinator.rawDispatcher.applyPhoneBridgeEvent(
                epoch,
                JSONObject(
                    """{"action":"receive_file","sessionId":"s-other","cwd":"/repo","path":"shots/bg.png","filename":"bg.png","sizeBytes":128}""",
                ),
            )
            vm.eventCoordinator.rawDispatcher.applyPhoneBridgeEvent(
                epoch,
                JSONObject(
                    """{"action":"receive_file","sessionId":"s-other","cwd":"/repo","path":"out/bg.apk","filename":"bg.apk","sizeBytes":2048}""",
                ),
            )
            assertTrue(vm.state.value.items.isEmpty())
            assertNull(vm.state.value.pendingPhoneFile)

            // Matching session speak DOES enqueue TTS and update banner.
            vm.eventCoordinator.rawDispatcher.applyPhoneBridgeEvent(
                epoch,
                JSONObject("""{"action":"speak","sessionId":"s-active","text":"Active session done"}"""),
            )
            assertTrue(vmVoice.hasActiveSpeech())
            assertEquals("Active session done", vm.state.value.bannerMessage)
        } finally {
            vm.onAppBackgrounded()
        }
    }
}
