package cc.westness.redstart

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import kotlinx.coroutines.channels.Channel
import uniffi.redstart_core.CoreStreamPacer
import uniffi.redstart_core.advanceStreamingLength as coreAdvanceStreamingLength

private const val NANOS_PER_SEC = 1_000_000_000.0
private const val DEFAULT_TRAIL_CHARS = 26

internal data class SmoothedStreamingSnapshot(
    val text: String,
    val isDraining: Boolean,
)

/**
 * Advances the revealed UTF-16 character count for streaming markdown text on clean word/newline
 * boundaries via `redstart-core`.
 */
internal fun advanceStreamingLength(displayed: Int, target: String, dtSecs: Double): Int =
    coreAdvanceStreamingLength(displayed.coerceAtLeast(0).toUInt(), target, dtSecs).toInt()

private suspend fun runStreamPacerFrameLoop(
    pacer: CoreStreamPacer,
    wakeChannel: Channel<Unit>,
    readStreaming: () -> Boolean,
    onDisplayedLen: (Int) -> Unit,
) {
    var lastNanos = 0L
    while (true) {
        val displayedBefore = pacer.displayedLen().toInt()
        val targetBefore = pacer.targetLen().toInt()
        val streamingBefore = readStreaming()
        if (displayedBefore >= targetBefore) {
            pacer.clearDraining()
            if (!streamingBefore) break
            wakeChannel.receive()
            lastNanos = 0L
            continue
        }
        val frameNanos = withFrameNanos { it }
        val dtSecs = if (lastNanos == 0L) {
            1.0 / 60.0
        } else {
            ((frameNanos - lastNanos).coerceAtLeast(1L)) / NANOS_PER_SEC
        }
        lastNanos = frameNanos
        val nowMs = android.os.SystemClock.uptimeMillis().coerceAtLeast(0L).toULong()
        val next = pacer.stepFrame(dtSecs, nowMs, readStreaming()).toInt()
        onDisplayedLen(next)
    }
}

/**
 * Velocity-smoothed, frame-paced word-boundary streaming text smoother backed by `CoreStreamPacer`
 * over UniFFI and Compose's `withFrameNanos`. Gently drains any remaining buffered backlog over
 * ~200 ms when `isStreaming` transitions from `true` to `false`, while immediately returning full
 * text for historical items.
 */
@Composable
internal fun rememberSmoothedStreamingState(
    text: String,
    isStreaming: Boolean,
    snapInitial: Boolean = false,
): SmoothedStreamingSnapshot {
    val latestStreaming by rememberUpdatedState(isStreaming)
    var everStreamed by remember { mutableStateOf(isStreaming) }
    val wakeChannel = remember { Channel<Unit>(Channel.CONFLATED) }
    val pacer = remember {
        val nowMs = android.os.SystemClock.uptimeMillis().coerceAtLeast(0L).toULong()
        if (snapInitial) {
            CoreStreamPacer.newSeeded(
                initialTarget = text,
                initialDisplayedU16 = text.length.coerceAtLeast(0).toUInt(),
                isStreaming = isStreaming,
                nowMs = nowMs,
            )
        } else {
            CoreStreamPacer(
                initialTarget = text,
                isStreaming = isStreaming,
                nowMs = nowMs,
            )
        }
    }
    DisposableEffect(pacer) {
        onDispose { pacer.close() }
    }
    var displayedLen by remember { mutableIntStateOf(pacer.displayedLen().toInt()) }
    var lastObservedText by remember { mutableStateOf(text) }

    if (isStreaming) {
        everStreamed = true
    }

    if (text != lastObservedText) {
        val nowMs = android.os.SystemClock.uptimeMillis().coerceAtLeast(0L).toULong()
        displayedLen = pacer.syncTarget(
            nextText = text,
            everStreamed = everStreamed,
            isStreaming = isStreaming,
            nowMs = nowMs,
        ).toInt()
        lastObservedText = text
    }

    if (!everStreamed || text.isEmpty()) {
        return SmoothedStreamingSnapshot(text = text, isDraining = false)
    }

    SideEffect {
        if (displayedLen < text.length || !isStreaming) {
            wakeChannel.trySend(Unit)
        }
    }

    LaunchedEffect(everStreamed, isStreaming) {
        runStreamPacerFrameLoop(
            pacer = pacer,
            wakeChannel = wakeChannel,
            readStreaming = { latestStreaming },
            onDisplayedLen = { displayedLen = it },
        )
    }

    val safeEnd = displayedLen.coerceIn(0, text.length)
    val drainingNow = !isStreaming && safeEnd < text.length
    val slice = if (safeEnd >= text.length) text else text.substring(0, safeEnd)
    return SmoothedStreamingSnapshot(text = slice, isDraining = drainingNow)
}

@Composable
internal fun rememberSmoothedStreamingText(text: String, isStreaming: Boolean): String =
    rememberSmoothedStreamingState(text = text, isStreaming = isStreaming).text

/**
 * Applies a smooth alpha ramp over the trailing characters of the active streaming paragraph
 * so freshly revealed words melt in without any layout shift or kerning flash.
 */
internal fun applyStreamingTailFade(
    annotated: AnnotatedString,
    baseColor: Color,
    trailChars: Int = DEFAULT_TRAIL_CHARS,
): AnnotatedString {
    val len = annotated.length
    if (len < 4 || trailChars <= 0) return annotated
    val start = (len - trailChars).coerceAtLeast(0)
    val spanLen = (len - start).coerceAtLeast(1)
    return buildAnnotatedString {
        append(annotated)
        val bands = 5
        for (band in 0 until bands) {
            val bStart = start + (spanLen * band) / bands
            val bEnd = if (band == bands - 1) len else start + (spanLen * (band + 1)) / bands
            if (bEnd <= bStart) continue
            val t = (band + 1).toFloat() / bands.toFloat()
            val alpha = (1.0f - 0.62f * t).coerceIn(0.32f, 1.0f)
            addStyle(SpanStyle(color = baseColor.copy(alpha = alpha)), bStart, bEnd)
        }
    }
}
