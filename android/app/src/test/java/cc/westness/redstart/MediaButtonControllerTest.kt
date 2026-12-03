package cc.westness.redstart

import android.view.KeyEvent
import org.junit.Assert.assertEquals
import org.junit.Test

class MediaButtonControllerTest {
    @Test
    fun tapInterruptsSpeakingFirst() {
        assertEquals(
            MediaButtonAction.INTERRUPT_SPEAKING,
            resolveMediaButtonAction(
                keyCode = KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE,
                isSpeaking = true,
                isListening = false,
            ),
        )
    }

    @Test
    fun tapStopsListeningWhenRecording() {
        assertEquals(
            MediaButtonAction.STOP_LISTENING,
            resolveMediaButtonAction(
                keyCode = KeyEvent.KEYCODE_HEADSETHOOK,
                isSpeaking = false,
                isListening = true,
            ),
        )
    }

    @Test
    fun tapStartsListeningWhenIdle() {
        assertEquals(
            MediaButtonAction.START_LISTENING,
            resolveMediaButtonAction(
                keyCode = KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE,
                isSpeaking = false,
                isListening = false,
            ),
        )
    }

    @Test
    fun stopKeyCancelsAndUnrelatedKeysIgnored() {
        assertEquals(
            MediaButtonAction.CANCEL_OR_STOP,
            resolveMediaButtonAction(
                keyCode = KeyEvent.KEYCODE_MEDIA_STOP,
                isSpeaking = false,
                isListening = false,
            ),
        )
        assertEquals(
            MediaButtonAction.IGNORE,
            resolveMediaButtonAction(
                keyCode = KeyEvent.KEYCODE_VOLUME_UP,
                isSpeaking = false,
                isListening = false,
            ),
        )
    }
}
