package cc.westness.redstart

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.Handler
import android.os.Looper
import java.util.EnumSet

internal fun buildAssistantSpeechAudioAttributes(): AudioAttributes =
    AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_ASSISTANT)
        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
        .build()

internal enum class AudioFocusMode { SESSION_TRANSIENT, TRANSIENT_MAY_DUCK }

internal enum class TransientVoiceSource { TTS, PTT }

internal interface AudioFocusBackend {
    fun requestFocus(mode: AudioFocusMode, onFocusChange: (Int) -> Unit): Boolean
    fun abandonFocus()
}

internal class AndroidAudioFocusBackend(context: Context) : AudioFocusBackend {
    private val audioManager: AudioManager? =
        context.applicationContext.getSystemService(AudioManager::class.java)
    private val mainHandler = Handler(Looper.getMainLooper())
    private val speechAttributes: AudioAttributes = buildAssistantSpeechAudioAttributes()
    private var currentRequest: AudioFocusRequest? = null

    override fun requestFocus(mode: AudioFocusMode, onFocusChange: (Int) -> Unit): Boolean {
        val manager = audioManager ?: return false
        currentRequest?.let { prev ->
            manager.abandonAudioFocusRequest(prev)
            currentRequest = null
        }
        val focusGain = when (mode) {
            AudioFocusMode.SESSION_TRANSIENT -> AudioManager.AUDIOFOCUS_GAIN_TRANSIENT
            AudioFocusMode.TRANSIENT_MAY_DUCK -> AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_MAY_DUCK
        }
        val request = AudioFocusRequest.Builder(focusGain)
            .setAudioAttributes(speechAttributes)
            .setAcceptsDelayedFocusGain(false)
            .setWillPauseWhenDucked(false)
            .setOnAudioFocusChangeListener({ change -> onFocusChange(change) }, mainHandler)
            .build()
        val granted = manager.requestAudioFocus(request) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
        if (granted) currentRequest = request
        return granted
    }

    override fun abandonFocus() {
        val manager = audioManager ?: return
        val prev = currentRequest ?: return
        currentRequest = null
        manager.abandonAudioFocusRequest(prev)
    }
}

/**
 * Coordinates Android audio focus for Redstart voice interactions:
 * - Hands-Free Mode holds [AudioManager.AUDIOFOCUS_GAIN_TRANSIENT] across the active session.
 * - Regular TTS/PTT outside Hands-Free Mode holds [AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_MAY_DUCK].
 * - Permanent or transient focus loss (e.g. incoming phone call) invokes [onFocusLost].
 */
internal class VoiceAudioFocusManager(
    private val backend: AudioFocusBackend,
    onFocusLost: (() -> Unit)? = null,
) {
    constructor(
        context: Context,
        onFocusLost: (() -> Unit)? = null,
    ) : this(AndroidAudioFocusBackend(context), onFocusLost)

    @Volatile
    var onFocusLost: (() -> Unit)? = onFocusLost
    @Volatile
    var shouldIgnoreTransientLoss: (() -> Boolean)? = null

    private enum class HeldFocus { NONE, DUCK, SESSION }

    private val lock = Any()
    private var heldFocus = HeldFocus.NONE
    private var focusGen: Long = 0L
    private var released: Boolean = false
    private val activeDuckSources = EnumSet.noneOf(TransientVoiceSource::class.java)

    val hasSessionFocus: Boolean get() = synchronized(lock) { heldFocus == HeldFocus.SESSION }
    val hasTransientDuckFocus: Boolean get() = synchronized(lock) { heldFocus == HeldFocus.DUCK }

    fun acquireSessionFocus(): Boolean = synchronized(lock) {
        if (released) return false
        activeDuckSources.clear()
        if (heldFocus == HeldFocus.SESSION) return true
        if (heldFocus == HeldFocus.DUCK) abandonLocked()
        val myGen = ++focusGen
        val granted = backend.requestFocus(AudioFocusMode.SESSION_TRANSIENT) { handleFocusChange(myGen, it) }
        if (granted) heldFocus = HeldFocus.SESSION
        granted
    }

    fun abandonSessionFocus() = synchronized(lock) {
        activeDuckSources.clear()
        if (heldFocus == HeldFocus.SESSION) abandonLocked()
    }

    fun acquireTransientDuckFocus(source: TransientVoiceSource = TransientVoiceSource.TTS): Boolean =
        synchronized(lock) {
            if (released || heldFocus == HeldFocus.SESSION) return false
            if (heldFocus == HeldFocus.DUCK) {
                activeDuckSources.add(source)
                return true
            }
            val myGen = ++focusGen
            val granted = backend.requestFocus(AudioFocusMode.TRANSIENT_MAY_DUCK) { handleFocusChange(myGen, it) }
            if (granted) {
                heldFocus = HeldFocus.DUCK
                activeDuckSources.add(source)
            }
            granted
        }

    fun abandonTransientDuckFocus(source: TransientVoiceSource? = null, stillActive: Boolean = false) {
        synchronized(lock) {
            if (heldFocus == HeldFocus.SESSION) return
            if (source != null) activeDuckSources.remove(source) else activeDuckSources.clear()
            if (heldFocus == HeldFocus.DUCK && !stillActive && activeDuckSources.isEmpty()) abandonLocked()
        }
    }

    fun release() = synchronized(lock) {
        released = true
        activeDuckSources.clear()
        if (heldFocus != HeldFocus.NONE) abandonLocked()
    }

    private fun abandonLocked() {
        focusGen++
        heldFocus = HeldFocus.NONE
        backend.abandonFocus()
    }

    private fun handleFocusChange(expectedGen: Long, focusChange: Int) {
        if (focusChange != AudioManager.AUDIOFOCUS_LOSS &&
            focusChange != AudioManager.AUDIOFOCUS_LOSS_TRANSIENT
        ) {
            return
        }
        if (focusChange == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT &&
            shouldIgnoreTransientLoss?.invoke() == true
        ) {
            return
        }
        val shouldNotify = synchronized(lock) {
            if (released || expectedGen != focusGen || heldFocus == HeldFocus.NONE) {
                false
            } else {
                activeDuckSources.clear()
                abandonLocked()
                true
            }
        }
        if (shouldNotify) onFocusLost?.invoke()
    }
}
