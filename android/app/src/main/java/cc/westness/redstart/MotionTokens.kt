package cc.westness.redstart

import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.FiniteAnimationSpec
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameMillis
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import kotlinx.coroutines.channels.Channel
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp

/**
 * Shared Redstart motion timings and transitions aligned with the Web UI CSS tokens
 * (`--rs-dur-fast: 140ms`, `--rs-dur-med: 180ms`, `--rs-dur-panel: 220ms`).
 */
internal object RedstartMotion {
    const val DUR_FAST_MS: Int = 140
    const val DUR_MED_MS: Int = 180
    const val DUR_PANEL_MS: Int = 220

    fun panelEnter(): EnterTransition =
        expandVertically(
            animationSpec = tween(DUR_MED_MS, easing = FastOutSlowInEasing),
            expandFrom = Alignment.Bottom,
        ) + fadeIn(tween(DUR_MED_MS, easing = FastOutSlowInEasing))

    fun panelExit(): ExitTransition =
        shrinkVertically(
            animationSpec = tween(DUR_FAST_MS, easing = FastOutSlowInEasing),
            shrinkTowards = Alignment.Bottom,
        ) + fadeOut(tween(DUR_FAST_MS, easing = FastOutSlowInEasing))

    fun expandEnter(): EnterTransition =
        expandVertically(
            animationSpec = tween(DUR_MED_MS, easing = FastOutSlowInEasing),
            expandFrom = Alignment.Top,
        ) + fadeIn(tween(DUR_FAST_MS, easing = FastOutSlowInEasing))

    fun expandExit(): ExitTransition =
        shrinkVertically(
            animationSpec = tween(DUR_FAST_MS, easing = FastOutSlowInEasing),
            shrinkTowards = Alignment.Top,
        ) + fadeOut(tween(DUR_FAST_MS, easing = FastOutSlowInEasing))

    fun pillEnter(): EnterTransition =
        fadeIn(tween(DUR_MED_MS, easing = FastOutSlowInEasing)) +
            slideInVertically(tween(DUR_MED_MS, easing = FastOutSlowInEasing)) { it / 2 } +
            scaleIn(initialScale = 0.94f, animationSpec = tween(DUR_MED_MS, easing = FastOutSlowInEasing))

    fun pillExit(): ExitTransition =
        fadeOut(tween(DUR_FAST_MS, easing = FastOutSlowInEasing)) +
            slideOutVertically(tween(DUR_FAST_MS, easing = FastOutSlowInEasing)) { it / 2 } +
            scaleOut(targetScale = 0.94f, animationSpec = tween(DUR_FAST_MS, easing = FastOutSlowInEasing))

    fun fadeEnter(): EnterTransition = fadeIn(tween(DUR_MED_MS, easing = FastOutSlowInEasing))
    fun fadeExit(): ExitTransition = fadeOut(tween(DUR_FAST_MS, easing = FastOutSlowInEasing))

    fun itemFadeInSpec(): FiniteAnimationSpec<Float> = tween(DUR_MED_MS, easing = FastOutSlowInEasing)
    fun itemFadeOutSpec(): FiniteAnimationSpec<Float> = tween(DUR_FAST_MS, easing = FastOutSlowInEasing)
    fun itemPlacementSpec(): FiniteAnimationSpec<IntOffset> = tween(DUR_MED_MS, easing = FastOutSlowInEasing)
}

@Composable
internal fun rememberStreamingCaretAlpha(active: Boolean): Float {
    if (!active) return 0f
    val transition = rememberInfiniteTransition(label = "streaming_caret")
    val alpha by transition.animateFloat(
        initialValue = 0.9f,
        targetValue = 0.18f,
        animationSpec = infiniteRepeatable(
            animation = tween(durationMillis = 525, easing = FastOutSlowInEasing),
            repeatMode = RepeatMode.Reverse,
        ),
        label = "streaming_caret_alpha",
    )
    return alpha
}

internal fun AnnotatedString.withStreamingCaret(color: Color, alpha: Float): AnnotatedString {
    if (alpha <= 0f) return this
    var end = length
    while (end > 0 && this[end - 1].isWhitespace()) {
        end -= 1
    }
    return buildAnnotatedString {
        if (end > 0) append(this@withStreamingCaret.subSequence(0, end))
        // Use narrow no-break space (\u202F) + word joiner (\u2060) so the caret stays glued to
        // the preceding glyph and never widows onto an empty line at the right margin.
        withStyle(SpanStyle(color = color.copy(alpha = alpha), fontFamily = FontFamily.Monospace)) {
            append("\u202F\u2060▎")
        }
    }
}

private data class TokenFadeRun(
    val startIdx: Int,
    val endIdx: Int,
    val startedAtMs: Long,
)

private const val STREAM_TOKEN_FADE_MS = 140L
private const val STREAM_TOKEN_FADE_MIN_ALPHA = 0.22f
private const val STREAM_BLOCK_REVEAL_MS = 160
private const val STREAM_BLOCK_MIN_ALPHA = 0.15f
private const val TIMELINE_ITEM_REVEAL_MS = 240

private fun applyTokenFadeRuns(
    annotated: AnnotatedString,
    runs: List<TokenFadeRun>,
    nowMs: Long,
    textColor: Color,
): AnnotatedString {
    if (runs.isEmpty()) return annotated
    return buildAnnotatedString {
        append(annotated)
        for (run in runs) {
            val s = run.startIdx.coerceIn(0, length)
            val e = run.endIdx.coerceIn(s, length)
            if (e <= s) continue
            val t = ((nowMs - run.startedAtMs).toFloat() / STREAM_TOKEN_FADE_MS.toFloat()).coerceIn(0f, 1f)
            val eased = FastOutSlowInEasing.transform(t)
            val alpha = STREAM_TOKEN_FADE_MIN_ALPHA + (1f - STREAM_TOKEN_FADE_MIN_ALPHA) * eased
            addStyle(SpanStyle(color = textColor.copy(alpha = alpha)), s, e)
        }
    }
}

@Composable
internal fun rememberStreamingTextFade(
    annotated: AnnotatedString,
    isStreaming: Boolean,
    textColor: Color,
): AnnotatedString {
    val runs = remember { mutableStateListOf<TokenFadeRun>() }
    var lastLen by remember { mutableIntStateOf(annotated.length) }
    var frameNowMs by remember { mutableLongStateOf(0L) }
    val wakeChannel = remember { Channel<Unit>(Channel.CONFLATED) }

    if (!isStreaming) {
        if (runs.isNotEmpty()) runs.clear()
        lastLen = annotated.length
        return annotated
    }

    val curLen = annotated.length
    if (curLen > lastLen) {
        val now = android.os.SystemClock.uptimeMillis()
        runs.add(TokenFadeRun(startIdx = lastLen, endIdx = curLen, startedAtMs = now))
        if (runs.size > 12) runs.removeAt(0)
        frameNowMs = now
    } else if (curLen < lastLen) {
        runs.clear()
    }
    lastLen = curLen

    SideEffect {
        if (runs.isNotEmpty()) wakeChannel.trySend(Unit)
    }
    LaunchedEffect(isStreaming) {
        while (true) {
            if (runs.isEmpty()) {
                wakeChannel.receive()
                continue
            }
            withFrameMillis {
                val now = android.os.SystemClock.uptimeMillis()
                frameNowMs = now
                runs.removeAll { now - it.startedAtMs >= STREAM_TOKEN_FADE_MS }
            }
        }
    }

    return applyTokenFadeRuns(annotated, runs, frameNowMs, textColor)
}

@Composable
internal fun StreamingBlockReveal(
    animateEntrance: Boolean,
    content: @Composable () -> Unit,
) {
    if (!animateEntrance) {
        content()
        return
    }
    val progress = remember { Animatable(0f) }
    LaunchedEffect(Unit) {
        progress.animateTo(1f, tween(STREAM_BLOCK_REVEAL_MS, easing = FastOutSlowInEasing))
    }
    Box(
        modifier = Modifier.graphicsLayer {
            val p = progress.value
            alpha = STREAM_BLOCK_MIN_ALPHA + (1f - STREAM_BLOCK_MIN_ALPHA) * p
            translationY = (1f - p) * 6f
        },
    ) {
        content()
    }
}

@Composable
internal fun TimelineItemReveal(
    animateEntrance: Boolean,
    content: @Composable () -> Unit,
) {
    if (!animateEntrance) {
        content()
        return
    }
    val progress = remember { Animatable(0f) }
    LaunchedEffect(Unit) {
        progress.animateTo(1f, tween(TIMELINE_ITEM_REVEAL_MS, easing = FastOutSlowInEasing))
    }
    Box(
        modifier = Modifier.graphicsLayer {
            val p = progress.value
            alpha = p
            translationY = (1f - p) * 16f
        },
    ) {
        content()
    }
}

@Composable
internal fun RotatingChevron(
    expanded: Boolean,
    contentDescription: String,
    tint: Color,
    size: Dp = 18.dp,
) {
    val rotation by animateFloatAsState(
        targetValue = if (expanded) 180f else 0f,
        animationSpec = tween(RedstartMotion.DUR_MED_MS, easing = FastOutSlowInEasing),
        label = "chevron_rotation",
    )
    Icon(
        imageVector = Icons.Default.KeyboardArrowDown,
        contentDescription = contentDescription,
        tint = tint,
        modifier = Modifier
            .size(size)
            .rotate(rotation),
    )
}
