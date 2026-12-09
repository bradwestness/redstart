package cc.westness.redstart

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import kotlin.math.roundToInt

private const val BASE_CHARS_PER_SEC = 95.0
private const val BACKLOG_GAIN_PER_SEC = 7.5
private const val MAX_CHARS_PER_SEC = 2400.0
private const val MAX_SINGLE_WORD_SCAN = 24
private const val MIN_FRAME_DT_SECS = 1.0 / 120.0
private const val MAX_FRAME_DT_SECS = 0.08
private const val NANOS_PER_SEC = 1_000_000_000.0
private const val DEFAULT_TRAIL_CHARS = 26

/**
 * Advances the revealed character count for streaming markdown text on clean word/newline
 * boundaries with adaptive catch-up speed proportional to remaining backlog.
 */
internal fun advanceStreamingLength(displayed: Int, target: String, dtSecs: Double): Int {
    val total = target.length
    if (total == 0) return 0
    val clamped = displayed.coerceIn(0, total)
    if (clamped >= total) return total

    val backlog = total - clamped
    val safeDt = dtSecs.coerceIn(MIN_FRAME_DT_SECS, MAX_FRAME_DT_SECS)
    val rate = (BASE_CHARS_PER_SEC + backlog * BACKLOG_GAIN_PER_SEC).coerceAtMost(MAX_CHARS_PER_SEC)
    val step = (rate * safeDt).roundToInt().coerceAtLeast(1)
    val rawNext = (clamped + step).coerceAtMost(total)
    if (rawNext >= total) return total

    val scanLimit = (rawNext + MAX_SINGLE_WORD_SCAN).coerceAtMost(total)
    for (i in rawNext until scanLimit) {
        val ch = target[i]
        if (ch == ' ' || ch == '\n' || ch == '\t') {
            return i + 1
        }
    }
    return rawNext
}

/**
 * Frame-paced word-boundary streaming text smoother backed by Compose's `withFrameNanos`.
 * Immediately flushes the full text whenever `isStreaming` becomes `false` or if the text
 * shrinks/replaces cleanly.
 */
@Composable
internal fun rememberSmoothedStreamingText(text: String, isStreaming: Boolean): String {
    if (!isStreaming || text.isEmpty()) return text

    val latestTarget by rememberUpdatedState(text)
    var displayedLen by remember {
        mutableIntStateOf(advanceStreamingLength(0, text, 1.0 / 60.0))
    }

    if (displayedLen > text.length) {
        displayedLen = text.length
    }

    LaunchedEffect(isStreaming) {
        var lastNanos = 0L
        while (true) {
            val frameNanos = withFrameNanos { it }
            val dtSecs = if (lastNanos == 0L) {
                1.0 / 60.0
            } else {
                ((frameNanos - lastNanos).coerceAtLeast(1L)) / NANOS_PER_SEC
            }
            lastNanos = frameNanos
            val target = latestTarget
            if (displayedLen > target.length) {
                displayedLen = target.length
            } else if (displayedLen < target.length) {
                displayedLen = advanceStreamingLength(displayedLen, target, dtSecs)
            }
        }
    }

    val safeEnd = displayedLen.coerceIn(0, text.length)
    return if (safeEnd >= text.length) text else text.substring(0, safeEnd)
}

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
        // Quantize into 5 soft alpha bands to keep SpanStyle allocations tiny and crisp.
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
