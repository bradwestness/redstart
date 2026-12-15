package cc.westness.redstart

import androidx.compose.runtime.Composable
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
import kotlin.math.exp
import kotlin.math.floor
import kotlin.math.roundToInt

private const val BASE_CHARS_PER_SEC = 95.0
private const val MIN_CHARS_PER_SEC = 42.0
private const val FLOOR_CHARS_PER_SEC = 28.0
private const val BACKLOG_GAIN_PER_SEC = 7.5
private const val MAX_CHARS_PER_SEC = 2400.0
private const val MAX_SINGLE_WORD_SCAN = 24
private const val MIN_FRAME_DT_SECS = 1.0 / 240.0
private const val MAX_FRAME_DT_SECS = 0.08
private const val ARRIVAL_GAP_MIN_SECS = 0.015
private const val ARRIVAL_GAP_MAX_SECS = 0.75
private const val ARRIVAL_EMA_ALPHA = 0.28
private const val ACTIVE_ARRIVAL_WINDOW_MS = 350L
private const val CUSHION_SECS = 0.14
private const val MIN_CUSHION_CHARS = 6.0
private const val MAX_CUSHION_CHARS = 48.0
private const val RATE_ACCEL_K = 12.0
private const val RATE_DECEL_K = 6.5
private const val MAX_CARRY_DEBT = 16.0
private const val DRAIN_TARGET_SECS = 0.2
private const val DRAIN_MAX_MS = 260L
private const val DRAIN_MIN_CHARS_PER_SEC = 220.0
private const val NANOS_PER_SEC = 1_000_000_000.0
private const val DEFAULT_TRAIL_CHARS = 26

internal data class StreamPacerState(
    var displayedLen: Int = 0,
    var carry: Double = 0.0,
    var currentRate: Double = BASE_CHARS_PER_SEC,
    var emaArrivalRate: Double = 0.0,
    var lastTargetLen: Int = 0,
    var lastArrivalTsMs: Long = 0L,
    var draining: Boolean = false,
    var drainStartedMs: Long = 0L,
)

internal data class SmoothedStreamingSnapshot(
    val text: String,
    val isDraining: Boolean,
)

private fun snapForwardToWordBoundary(target: String, rawNext: Int): Int {
    val total = target.length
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

internal fun recordStreamArrival(pacer: StreamPacerState, targetLen: Int, nowMs: Long) {
    if (targetLen <= pacer.lastTargetLen) return
    val added = targetLen - pacer.lastTargetLen
    if (pacer.lastArrivalTsMs > 0L && nowMs > pacer.lastArrivalTsMs) {
        val gapSecs = ((nowMs - pacer.lastArrivalTsMs) / 1000.0)
            .coerceIn(ARRIVAL_GAP_MIN_SECS, ARRIVAL_GAP_MAX_SECS)
        val instantRate = (added / gapSecs).coerceIn(MIN_CHARS_PER_SEC, MAX_CHARS_PER_SEC)
        pacer.emaArrivalRate = if (pacer.emaArrivalRate == 0.0) {
            instantRate
        } else {
            pacer.emaArrivalRate * (1.0 - ARRIVAL_EMA_ALPHA) + instantRate * ARRIVAL_EMA_ALPHA
        }
    }
    pacer.lastTargetLen = targetLen
    pacer.lastArrivalTsMs = nowMs
}

private fun computeTargetRate(
    pacer: StreamPacerState,
    backlog: Int,
    nowMs: Long,
    isStreaming: Boolean,
): Double {
    if (!isStreaming) {
        if (!pacer.draining) {
            pacer.draining = true
            pacer.drainStartedMs = nowMs
        }
        val elapsedSecs = ((nowMs - pacer.drainStartedMs).coerceAtLeast(0L)) / 1000.0
        val remainingSecs = (DRAIN_TARGET_SECS - elapsedSecs).coerceAtLeast(0.03)
        return (backlog / remainingSecs).coerceIn(DRAIN_MIN_CHARS_PER_SEC, MAX_CHARS_PER_SEC)
    }
    pacer.draining = false
    val recentlyArrived = pacer.lastArrivalTsMs > 0L &&
        (nowMs - pacer.lastArrivalTsMs) < ACTIVE_ARRIVAL_WINDOW_MS
    val base = if (pacer.emaArrivalRate > 0.0) {
        pacer.emaArrivalRate.coerceAtLeast(MIN_CHARS_PER_SEC)
    } else {
        BASE_CHARS_PER_SEC
    }
    if (!recentlyArrived) {
        return (backlog * BACKLOG_GAIN_PER_SEC).coerceIn(BASE_CHARS_PER_SEC, MAX_CHARS_PER_SEC)
    }
    val cushion = (base * CUSHION_SECS).coerceIn(MIN_CUSHION_CHARS, MAX_CUSHION_CHARS)
    val excess = backlog - cushion
    if (excess >= 0.0) {
        return (base + excess * BACKLOG_GAIN_PER_SEC).coerceIn(MIN_CHARS_PER_SEC, MAX_CHARS_PER_SEC)
    }
    val fillRatio = (backlog / cushion).coerceIn(0.0, 1.0)
    return (base * (0.45 + 0.55 * fillRatio)).coerceAtLeast(FLOOR_CHARS_PER_SEC)
}

/**
 * Advances `pacer` using fractional character credit, EMA arrival-rate cushion,
 * slew-limited velocity smoothing, and word-boundary snapping with overshoot debt accounting.
 */
internal fun stepStreamPacer(
    pacer: StreamPacerState,
    target: String,
    dtSecs: Double,
    nowMs: Long,
    isStreaming: Boolean,
): Int {
    val total = target.length
    if (total == 0) {
        pacer.displayedLen = 0
        pacer.carry = 0.0
        pacer.draining = false
        return 0
    }
    if (pacer.displayedLen > total) {
        pacer.displayedLen = total
        pacer.carry = 0.0
    }
    if (pacer.displayedLen >= total) {
        pacer.carry = 0.0
        pacer.draining = false
        return total
    }
    if (!isStreaming && pacer.draining && (nowMs - pacer.drainStartedMs) >= DRAIN_MAX_MS) {
        pacer.displayedLen = total
        pacer.carry = 0.0
        pacer.draining = false
        return total
    }

    val backlog = total - pacer.displayedLen
    val safeDt = dtSecs.coerceIn(MIN_FRAME_DT_SECS, MAX_FRAME_DT_SECS)
    val targetRate = computeTargetRate(pacer, backlog, nowMs, isStreaming)
    val accelK = if (targetRate > pacer.currentRate) RATE_ACCEL_K else RATE_DECEL_K
    val blend = 1.0 - exp(-accelK * safeDt)
    pacer.currentRate += (targetRate - pacer.currentRate) * blend

    pacer.carry += pacer.currentRate * safeDt
    val wholeChars = floor(pacer.carry).toInt()
    if (wholeChars < 1) return pacer.displayedLen
    pacer.carry -= wholeChars.toDouble()

    val rawNext = (pacer.displayedLen + wholeChars).coerceAtMost(total)
    val snapped = snapForwardToWordBoundary(target, rawNext)
    val overshoot = snapped - rawNext
    if (overshoot > 0) {
        pacer.carry = (pacer.carry - overshoot.toDouble()).coerceAtLeast(-MAX_CARRY_DEBT)
    }
    pacer.displayedLen = snapped
    if (pacer.displayedLen >= total) {
        pacer.carry = 0.0
        pacer.draining = false
    }
    return pacer.displayedLen
}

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
    return snapForwardToWordBoundary(target, rawNext)
}

private fun syncObservedTarget(
    pacer: StreamPacerState,
    prevText: String,
    nextText: String,
    displayedLen: Int,
    everStreamed: Boolean,
    isStreaming: Boolean,
): Int {
    val nowMs = android.os.SystemClock.uptimeMillis()
    val prevDisplayed = displayedLen.coerceIn(0, prevText.length)
    val diverged = nextText.length < prevDisplayed ||
        !nextText.startsWith(prevText.substring(0, prevDisplayed))
    val postTurnSilentSync = !isStreaming && !pacer.draining && prevDisplayed >= prevText.length
    if (diverged || !everStreamed || postTurnSilentSync) {
        pacer.displayedLen = nextText.length
        pacer.carry = 0.0
        pacer.draining = false
        pacer.lastTargetLen = nextText.length
        return nextText.length
    }
    recordStreamArrival(pacer, nextText.length, nowMs)
    return displayedLen
}

private suspend fun runStreamPacerFrameLoop(
    pacer: StreamPacerState,
    wakeChannel: Channel<Unit>,
    readTarget: () -> String,
    readStreaming: () -> Boolean,
    onDisplayedLen: (Int) -> Unit,
) {
    var lastNanos = 0L
    while (true) {
        val targetBefore = readTarget()
        val streamingBefore = readStreaming()
        if (pacer.displayedLen >= targetBefore.length) {
            pacer.draining = false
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
        val target = readTarget()
        val streamingNow = readStreaming()
        if (pacer.displayedLen > target.length) {
            pacer.displayedLen = target.length
            pacer.carry = 0.0
            onDisplayedLen(target.length)
        } else if (pacer.displayedLen < target.length) {
            val next = stepStreamPacer(
                pacer = pacer,
                target = target,
                dtSecs = dtSecs,
                nowMs = android.os.SystemClock.uptimeMillis(),
                isStreaming = streamingNow,
            )
            onDisplayedLen(next)
        }
    }
}

/**
 * Velocity-smoothed, frame-paced word-boundary streaming text smoother backed by Compose's
 * `withFrameNanos`. Gently drains any remaining buffered backlog over ~200 ms when `isStreaming`
 * transitions from `true` to `false`, while immediately returning full text for historical items.
 */
@Composable
internal fun rememberSmoothedStreamingState(
    text: String,
    isStreaming: Boolean,
): SmoothedStreamingSnapshot {
    val latestTarget by rememberUpdatedState(text)
    val latestStreaming by rememberUpdatedState(isStreaming)
    var everStreamed by remember { mutableStateOf(isStreaming) }
    val wakeChannel = remember { Channel<Unit>(Channel.CONFLATED) }
    val pacer = remember {
        val initialLen = if (isStreaming) {
            advanceStreamingLength(0, text, 1.0 / 60.0)
        } else {
            text.length
        }
        StreamPacerState(
            displayedLen = initialLen,
            lastTargetLen = text.length,
            lastArrivalTsMs = android.os.SystemClock.uptimeMillis(),
        )
    }
    var displayedLen by remember { mutableIntStateOf(pacer.displayedLen) }
    var lastObservedText by remember { mutableStateOf(text) }

    if (isStreaming) {
        everStreamed = true
    }

    if (text != lastObservedText) {
        displayedLen = syncObservedTarget(
            pacer = pacer,
            prevText = lastObservedText,
            nextText = text,
            displayedLen = displayedLen,
            everStreamed = everStreamed,
            isStreaming = isStreaming,
        )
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
            readTarget = { latestTarget },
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
