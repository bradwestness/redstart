package cc.westness.redstart

import android.media.AudioAttributes
import android.media.MediaPlayer
import android.net.Uri
import android.widget.MediaController
import android.widget.VideoView
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.delay

internal fun formatMediaMillis(ms: Int): String {
    val totalSecs = (ms.coerceAtLeast(0)) / 1000
    val mins = totalSecs / 60
    val secs = totalSecs % 60
    return String.format(Locale.US, "%d:%02d", mins, secs)
}

private fun authHeadersForMedia(token: String?): Map<String, String> =
    if (!token.isNullOrBlank()) mapOf("Authorization" to "Bearer $token") else emptyMap()

private fun releasePlayerSafely(mp: MediaPlayer?) {
    if (mp == null) return
    runCatching { mp.setOnPreparedListener(null) }
    runCatching { mp.setOnCompletionListener(null) }
    runCatching { mp.setOnErrorListener(null) }
    runCatching { mp.release() }
}

private fun cleanupVideoView(view: VideoView?, controller: MediaController?) {
    runCatching { controller?.hide() }
    if (view == null) return
    runCatching { view.setMediaController(null) }
    runCatching { view.setOnPreparedListener(null) }
    runCatching { view.setOnErrorListener(null) }
    runCatching { view.stopPlayback() }
}

private class AudioStreamController(
    private val context: android.content.Context,
    private val candidateUrls: List<String>,
    private val token: String?,
) {
    var player by mutableStateOf<MediaPlayer?>(null)
    var isPrepared by mutableStateOf(false)
    var isPlaying by mutableStateOf(false)
    var isLoading by mutableStateOf(false)
    var errorMsg by mutableStateOf<String?>(null)
    var positionMs by mutableIntStateOf(0)
    var durationMs by mutableIntStateOf(0)

    private val disposed = AtomicBoolean(false)
    private val generation = AtomicInteger(0)

    val canPlay: Boolean get() = candidateUrls.isNotEmpty()

    fun resetActive() {
        disposed.set(false)
    }

    fun dispose() {
        disposed.set(true)
        generation.incrementAndGet()
        releasePlayerSafely(player)
        player = null
    }

    fun toggle() {
        val existing = player
        if (existing != null && isPrepared) {
            togglePrepared(existing)
            return
        }
        startStreamAt(0)
    }

    fun seekTo(targetMs: Int) {
        positionMs = targetMs
        runCatching { player?.seekTo(targetMs) }
    }

    private fun togglePrepared(existing: MediaPlayer) {
        if (isPlaying) {
            runCatching { existing.pause() }
            isPlaying = false
            return
        }
        if (durationMs > 0 && positionMs >= durationMs) {
            runCatching { existing.seekTo(0) }
            positionMs = 0
        }
        runCatching { existing.start() }
        isPlaying = true
    }

    private fun fallbackOrFail(index: Int) {
        if (index + 1 < candidateUrls.size) {
            startStreamAt(index + 1)
        } else {
            isLoading = false
            errorMsg = "Audio playback unavailable"
        }
    }

    private fun startStreamAt(index: Int) {
        if (disposed.get()) return
        val url = candidateUrls.getOrNull(index) ?: return
        val gen = generation.incrementAndGet()
        val isActive = { !disposed.get() && generation.get() == gen }
        isLoading = true
        errorMsg = null
        releasePlayerSafely(player)
        player = null
        val mp = createStreamingMediaPlayer(
            isActive = isActive,
            onPrepared = { dur ->
                if (!isActive()) return@createStreamingMediaPlayer
                isLoading = false
                isPrepared = true
                durationMs = dur
                isPlaying = true
            },
            onCompleted = {
                if (!isActive()) return@createStreamingMediaPlayer
                isPlaying = false
                positionMs = durationMs
            },
            onError = { failedMp ->
                releasePlayerSafely(failedMp)
                if (!isActive()) return@createStreamingMediaPlayer
                if (player === failedMp) player = null
                isPrepared = false
                isPlaying = false
                fallbackOrFail(index)
            },
        )
        player = mp
        runCatching {
            mp.setDataSource(context, Uri.parse(url), authHeadersForMedia(token))
            mp.prepareAsync()
        }.onFailure {
            releasePlayerSafely(mp)
            if (!isActive()) return
            if (player === mp) player = null
            fallbackOrFail(index)
        }
    }
}

@Composable
internal fun WorkspaceAudioPlayerBody(
    target: WorkspaceMediaTarget,
    mediaCtx: WorkspaceMediaContext,
) {
    val context = LocalContext.current
    val candidateUrls = remember(mediaCtx.wsUrl, target.fetchCwd, target.fetchPath) {
        buildWorkspaceRawMediaUrls(mediaCtx.wsUrl, target.fetchCwd, target.fetchPath)
    }
    val controller = remember(candidateUrls, mediaCtx.token) {
        AudioStreamController(context.applicationContext, candidateUrls, mediaCtx.token)
    }

    DisposableEffect(controller) {
        controller.resetActive()
        onDispose { controller.dispose() }
    }

    LaunchedEffect(controller.isPlaying, controller.player) {
        while (controller.isPlaying) {
            val mp = controller.player ?: break
            controller.positionMs = runCatching { mp.currentPosition }.getOrDefault(controller.positionMs)
            delay(250L)
        }
    }

    WorkspaceAudioControlsRow(
        isLoading = controller.isLoading,
        isPlaying = controller.isPlaying,
        isPrepared = controller.isPrepared,
        canPlay = controller.canPlay,
        positionMs = controller.positionMs,
        durationMs = controller.durationMs,
        badgeLabel = target.badgeLabel,
        errorMsg = controller.errorMsg,
        onToggle = controller::toggle,
        onSeek = controller::seekTo,
    )
}

internal fun createStreamingMediaPlayer(
    isActive: () -> Boolean,
    onPrepared: (Int) -> Unit,
    onCompleted: () -> Unit,
    onError: (MediaPlayer) -> Unit,
): MediaPlayer = MediaPlayer().apply {
    setAudioAttributes(
        AudioAttributes.Builder()
            .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
            .setUsage(AudioAttributes.USAGE_MEDIA)
            .build(),
    )
    setOnPreparedListener { ready ->
        if (!isActive()) {
            releasePlayerSafely(ready)
            return@setOnPreparedListener
        }
        val duration = runCatching {
            ready.start()
            ready.duration.coerceAtLeast(0)
        }.getOrNull()
        if (duration != null) {
            onPrepared(duration)
        } else {
            onError(ready)
        }
    }
    setOnCompletionListener { ready ->
        if (!isActive()) {
            releasePlayerSafely(ready)
            return@setOnCompletionListener
        }
        onCompleted()
    }
    setOnErrorListener { ready, _, _ ->
        if (!isActive()) {
            releasePlayerSafely(ready)
            return@setOnErrorListener true
        }
        onError(ready)
        true
    }
}

@Composable
private fun WorkspaceAudioControlsRow(
    isLoading: Boolean,
    isPlaying: Boolean,
    isPrepared: Boolean,
    canPlay: Boolean,
    positionMs: Int,
    durationMs: Int,
    badgeLabel: String,
    errorMsg: String?,
    onToggle: () -> Unit,
    onSeek: (Int) -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 10.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            FilledTonalIconButton(
                onClick = onToggle,
                enabled = !isLoading && canPlay,
                modifier = Modifier.size(38.dp),
            ) {
                if (isLoading) {
                    CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
                } else {
                    Icon(
                        imageVector = if (isPlaying) Icons.Default.Pause else Icons.Default.PlayArrow,
                        contentDescription = if (isPlaying) "Pause audio" else "Play audio",
                    )
                }
            }
            @Suppress("DEPRECATION")
            Slider(
                value = if (durationMs > 0) (positionMs.toFloat() / durationMs).coerceIn(0f, 1f) else 0f,
                onValueChange = { frac ->
                    if (isPrepared && durationMs > 0) {
                        onSeek((frac * durationMs).toInt().coerceIn(0, durationMs))
                    }
                },
                enabled = isPrepared && durationMs > 0,
                modifier = Modifier.weight(1f),
            )
            Text(
                text = if (durationMs > 0) {
                    "${formatMediaMillis(positionMs)} / ${formatMediaMillis(durationMs)}"
                } else {
                    badgeLabel
                },
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        errorMsg?.let { msg ->
            Text(
                text = msg,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.error,
            )
        }
    }
}

@Composable
internal fun WorkspaceVideoPlayerBody(
    target: WorkspaceMediaTarget,
    mediaCtx: WorkspaceMediaContext,
) {
    val candidateUrls = remember(mediaCtx.wsUrl, target.fetchCwd, target.fetchPath) {
        buildWorkspaceRawMediaUrls(mediaCtx.wsUrl, target.fetchCwd, target.fetchPath)
    }
    var urlIndex by remember(candidateUrls, mediaCtx.token) { mutableIntStateOf(0) }
    val streamUrl = candidateUrls.getOrNull(urlIndex)
    var playingInline by remember(candidateUrls, mediaCtx.token) { mutableStateOf(false) }
    var videoError by remember(candidateUrls, mediaCtx.token) { mutableStateOf(false) }

    if (!playingInline || streamUrl == null) {
        WorkspaceVideoPlaceholder(
            fileName = target.fileName,
            hasError = videoError,
            enabled = candidateUrls.isNotEmpty(),
            onPlay = {
                urlIndex = 0
                videoError = false
                playingInline = true
            },
        )
        return
    }

    val disposed = remember(candidateUrls, mediaCtx.token) { AtomicBoolean(false) }
    var viewRef by remember(candidateUrls, mediaCtx.token) { mutableStateOf<VideoView?>(null) }
    var controllerRef by remember(candidateUrls, mediaCtx.token) { mutableStateOf<MediaController?>(null) }
    DisposableEffect(candidateUrls, mediaCtx.token) {
        disposed.set(false)
        onDispose {
            disposed.set(true)
            cleanupVideoView(viewRef, controllerRef)
            viewRef = null
            controllerRef = null
        }
    }

    val headers = remember(mediaCtx.token) { authHeadersForMedia(mediaCtx.token) }

    AndroidView(
        factory = { ctx ->
            VideoView(ctx).apply {
                val controller = MediaController(ctx)
                controller.setAnchorView(this)
                setMediaController(controller)
                controllerRef = controller
                setOnErrorListener { _, _, _ ->
                    if (disposed.get()) return@setOnErrorListener true
                    if (urlIndex + 1 < candidateUrls.size) {
                        val nextIdx = urlIndex + 1
                        urlIndex = nextIdx
                        runCatching { setVideoURI(Uri.parse(candidateUrls[nextIdx]), headers) }
                    } else {
                        videoError = true
                        playingInline = false
                    }
                    true
                }
                setOnPreparedListener { mp ->
                    if (disposed.get()) return@setOnPreparedListener
                    runCatching { mp.start() }
                }
                runCatching { setVideoURI(Uri.parse(streamUrl), headers) }
                viewRef = this
            }
        },
        onRelease = { view ->
            disposed.set(true)
            cleanupVideoView(view, controllerRef)
            if (viewRef === view) viewRef = null
            controllerRef = null
        },
        modifier = Modifier
            .fillMaxWidth()
            .height(240.dp)
            .padding(8.dp)
            .clip(RoundedCornerShape(8.dp))
            .background(Color.Black),
    )
}

@Composable
private fun WorkspaceVideoPlaceholder(
    fileName: String,
    hasError: Boolean,
    enabled: Boolean,
    onPlay: () -> Unit,
) {
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .height(140.dp)
            .padding(8.dp)
            .clip(RoundedCornerShape(8.dp))
            .background(Color(0xFF0A0E17))
            .clickable(enabled = enabled, onClick = onPlay),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Surface(
                shape = CircleShape,
                color = MaterialTheme.colorScheme.primary.copy(alpha = 0.2f),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.6f)),
                modifier = Modifier.size(48.dp),
            ) {
                Box(contentAlignment = Alignment.Center) {
                    Icon(
                        imageVector = Icons.Default.PlayArrow,
                        contentDescription = "Play video $fileName",
                        tint = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.size(28.dp),
                    )
                }
            }
            Text(
                text = if (hasError) "Playback failed — tap to retry" else "Tap to play $fileName",
                style = MaterialTheme.typography.labelSmall,
                color = Color(0xFFCBD5E1),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}
