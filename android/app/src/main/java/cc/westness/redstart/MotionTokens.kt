package cc.westness.redstart

import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.Dp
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
