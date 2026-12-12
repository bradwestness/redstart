package cc.westness.redstart

import android.media.AudioManager
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class VoiceAudioFocusManagerTest {
    private class FakeAudioFocusBackend(
        var grantRequests: Boolean = true,
    ) : AudioFocusBackend {
        val requests = mutableListOf<AudioFocusMode>()
        var abandonCount: Int = 0
        val listeners = mutableListOf<(Int) -> Unit>()

        override fun requestFocus(mode: AudioFocusMode, onFocusChange: (Int) -> Unit): Boolean {
            requests += mode
            listeners += onFocusChange
            return grantRequests
        }

        override fun abandonFocus() {
            abandonCount += 1
        }
    }

    @Test
    fun sessionFocusEnterPauseUnpauseExitAndIdempotency() {
        val backend = FakeAudioFocusBackend()
        val focus = VoiceAudioFocusManager(backend)

        // Enter Hands-Free Mode (idempotent on duplicate call)
        assertTrue(focus.acquireSessionFocus())
        assertTrue(focus.hasSessionFocus)
        assertTrue(focus.acquireSessionFocus())
        assertEquals(listOf(AudioFocusMode.SESSION_TRANSIENT), backend.requests)
        assertEquals(0, backend.abandonCount)

        // Pause Hands-Free Mode (idempotent on duplicate abandon)
        focus.abandonSessionFocus()
        assertFalse(focus.hasSessionFocus)
        focus.abandonSessionFocus()
        assertEquals(1, backend.abandonCount)

        // Unpause Hands-Free Mode re-acquires session focus
        assertTrue(focus.acquireSessionFocus())
        assertTrue(focus.hasSessionFocus)
        assertEquals(
            listOf(AudioFocusMode.SESSION_TRANSIENT, AudioFocusMode.SESSION_TRANSIENT),
            backend.requests,
        )

        // Exit Hands-Free Mode abandons session focus
        focus.abandonSessionFocus()
        assertFalse(focus.hasSessionFocus)
        assertEquals(2, backend.abandonCount)
    }

    @Test
    fun transientDuckFocusTracksTtsAndPttWithoutPrematureAbandon() {
        val backend = FakeAudioFocusBackend()
        val focus = VoiceAudioFocusManager(backend)

        // TTS starts speaking -> acquires TRANSIENT_MAY_DUCK
        assertTrue(focus.acquireTransientDuckFocus(TransientVoiceSource.TTS))
        assertTrue(focus.hasTransientDuckFocus)
        assertEquals(listOf(AudioFocusMode.TRANSIENT_MAY_DUCK), backend.requests)

        // PTT starts while TTS is active -> no redundant focus request
        assertTrue(focus.acquireTransientDuckFocus(TransientVoiceSource.PTT))
        assertEquals(1, backend.requests.size)

        // TTS stops while PTT is still listening -> focus stays held
        focus.abandonTransientDuckFocus(TransientVoiceSource.TTS)
        assertTrue(focus.hasTransientDuckFocus)
        assertEquals(0, backend.abandonCount)

        // stillActive guard also keeps focus held
        focus.abandonTransientDuckFocus(TransientVoiceSource.PTT, stillActive = true)
        assertTrue(focus.hasTransientDuckFocus)
        assertEquals(0, backend.abandonCount)

        // Once PTT also finishes -> focus abandoned cleanly
        focus.abandonTransientDuckFocus(TransientVoiceSource.PTT, stillActive = false)
        assertFalse(focus.hasTransientDuckFocus)
        assertEquals(1, backend.abandonCount)

        // Extra abandon is an idempotent no-op
        focus.abandonTransientDuckFocus(TransientVoiceSource.TTS)
        assertEquals(1, backend.abandonCount)
    }

    @Test
    fun sessionFocusSupersedesDuckFocusAndBlocksDuckMutationsWhileHeld() {
        val backend = FakeAudioFocusBackend()
        val focus = VoiceAudioFocusManager(backend)

        assertTrue(focus.acquireTransientDuckFocus(TransientVoiceSource.TTS))
        assertTrue(focus.hasTransientDuckFocus)

        // Entering Hands-Free Mode replaces duck focus with full session transient focus
        assertTrue(focus.acquireSessionFocus())
        assertTrue(focus.hasSessionFocus)
        assertFalse(focus.hasTransientDuckFocus)
        assertEquals(
            listOf(AudioFocusMode.TRANSIENT_MAY_DUCK, AudioFocusMode.SESSION_TRANSIENT),
            backend.requests,
        )
        assertEquals(1, backend.abandonCount)

        // Duck acquire/abandon are strict no-ops while session focus is active
        assertFalse(focus.acquireTransientDuckFocus(TransientVoiceSource.TTS))
        assertFalse(focus.acquireTransientDuckFocus(TransientVoiceSource.PTT))
        focus.abandonTransientDuckFocus(TransientVoiceSource.TTS)
        focus.abandonTransientDuckFocus(TransientVoiceSource.PTT)
        focus.abandonTransientDuckFocus()
        assertTrue(focus.hasSessionFocus)
        assertEquals(2, backend.requests.size)
        assertEquals(1, backend.abandonCount)

        focus.abandonSessionFocus()
        assertFalse(focus.hasSessionFocus)
        assertEquals(2, backend.abandonCount)
    }

    @Test
    fun focusLossNotifiesCallbackIgnoresCanDuckAndDropsStaleListeners() {
        val backend = FakeAudioFocusBackend()
        var lossCount = 0
        val focus = VoiceAudioFocusManager(backend) { lossCount += 1 }

        assertTrue(focus.acquireSessionFocus())
        val firstListener = backend.listeners.last()

        // AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK is ignored
        firstListener(AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK)
        assertEquals(0, lossCount)
        assertTrue(focus.hasSessionFocus)
        assertEquals(0, backend.abandonCount)

        // Incoming phone call (AUDIOFOCUS_LOSS_TRANSIENT) pauses & notifies once
        firstListener(AudioManager.AUDIOFOCUS_LOSS_TRANSIENT)
        assertEquals(1, lossCount)
        assertFalse(focus.hasSessionFocus)
        assertEquals(1, backend.abandonCount)

        // Duplicate delivery on the same revoked listener is ignored
        firstListener(AudioManager.AUDIOFOCUS_LOSS)
        assertEquals(1, lossCount)

        // Re-acquire duck focus, then simulate permanent AUDIOFOCUS_LOSS
        assertTrue(focus.acquireTransientDuckFocus(TransientVoiceSource.TTS))
        val secondListener = backend.listeners.last()
        // Stale first listener still ignored
        firstListener(AudioManager.AUDIOFOCUS_LOSS)
        assertEquals(1, lossCount)
        assertTrue(focus.hasTransientDuckFocus)

        secondListener(AudioManager.AUDIOFOCUS_LOSS)
        assertEquals(2, lossCount)
        assertFalse(focus.hasTransientDuckFocus)
        assertEquals(2, backend.abandonCount)
    }

    @Test
    fun releaseAbandonsActiveFocusAndPreventsFurtherRequests() {
        val backend = FakeAudioFocusBackend()
        var lossCount = 0
        val focus = VoiceAudioFocusManager(backend) { lossCount += 1 }

        assertTrue(focus.acquireSessionFocus())
        val listener = backend.listeners.last()

        focus.release()
        assertFalse(focus.hasSessionFocus)
        assertEquals(1, backend.abandonCount)

        // Idempotent second release & post-release callbacks/acquires are ignored
        focus.release()
        assertEquals(1, backend.abandonCount)
        listener(AudioManager.AUDIOFOCUS_LOSS)
        assertEquals(0, lossCount)
        assertFalse(focus.acquireSessionFocus())
        assertFalse(focus.acquireTransientDuckFocus(TransientVoiceSource.TTS))
        assertEquals(1, backend.requests.size)
    }

    @Test
    fun deniedFocusRequestDoesNotMarkHeldOrAbandon() {
        val backend = FakeAudioFocusBackend(grantRequests = false)
        val focus = VoiceAudioFocusManager(backend)

        assertFalse(focus.acquireSessionFocus())
        assertFalse(focus.hasSessionFocus)
        assertFalse(focus.acquireTransientDuckFocus(TransientVoiceSource.PTT))
        assertFalse(focus.hasTransientDuckFocus)

        focus.abandonSessionFocus()
        focus.abandonTransientDuckFocus(TransientVoiceSource.PTT)
        focus.release()
        assertEquals(0, backend.abandonCount)
    }

    @Test
    fun transientLossIgnoredWhileOwnSpeechRecognizerActiveButPermanentLossStillTriggers() {
        val backend = FakeAudioFocusBackend()
        var lossCount = 0
        var listening = true
        val focus = VoiceAudioFocusManager(backend) { lossCount += 1 }
        focus.shouldIgnoreTransientLoss = { listening }

        assertTrue(focus.acquireSessionFocus())
        val listener = backend.listeners.last()

        // Transient loss caused by our own SpeechRecognizer process must NOT pause Hands-Free Mode.
        listener(AudioManager.AUDIOFOCUS_LOSS_TRANSIENT)
        assertTrue(focus.hasSessionFocus)
        assertEquals(0, lossCount)
        assertEquals(0, backend.abandonCount)

        // Permanent loss still abandons focus and notifies even while listening.
        listener(AudioManager.AUDIOFOCUS_LOSS)
        assertFalse(focus.hasSessionFocus)
        assertEquals(1, lossCount)
        assertEquals(1, backend.abandonCount)

        // Once no longer listening, transient loss (e.g. incoming phone call) triggers focus loss.
        listening = false
        assertTrue(focus.acquireSessionFocus())
        backend.listeners.last()(AudioManager.AUDIOFOCUS_LOSS_TRANSIENT)
        assertFalse(focus.hasSessionFocus)
        assertEquals(2, lossCount)
    }
}
