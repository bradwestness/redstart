package cc.westness.redstart

import android.os.SystemClock
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.scale
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException

private const val ACTION_ENTER_MS = 200
private const val ACTION_EXIT_MS = 160
private const val MODE_SWAP_IN_MS = 140
private const val MODE_SWAP_OUT_MS = 100

/**
 * Right-hand composer action rail: shows a smoothly animated Stop pill above the primary
 * Send / Push-to-Talk button during active turns so voice follow-ups can be queued without
 * shifting the text field width.
 */
@Composable
internal fun ComposerActionRail(
    hasDraftContent: Boolean,
    isGenerating: Boolean,
    isListening: Boolean,
    canSend: Boolean,
    busySendMode: BusySendMode,
    pttScale: Float,
    sessionKey: String?,
    onSend: () -> Unit,
    onStopTurn: () -> Unit,
    onPttPress: () -> Boolean,
    onPttRelease: (completed: Boolean) -> Unit,
    modifier: Modifier = Modifier,
    isPttLatched: Boolean = false,
    onPttLatch: () -> Unit = {},
) {
    val latestPttPress by rememberUpdatedState(onPttPress)
    val latestPttRelease by rememberUpdatedState(onPttRelease)
    val latestPttLatch by rememberUpdatedState(onPttLatch)
    val latestIsListening by rememberUpdatedState(isListening)
    val primaryHeight by animateDpAsState(
        targetValue = if (isGenerating) 48.dp else 86.dp,
        animationSpec = tween(durationMillis = ACTION_ENTER_MS),
        label = "composer_primary_height",
    )
    val primaryRadius by animateDpAsState(
        targetValue = if (isGenerating) 14.dp else 16.dp,
        animationSpec = tween(durationMillis = ACTION_ENTER_MS),
        label = "composer_primary_radius",
    )
    val iconSize by animateDpAsState(
        targetValue = if (isGenerating) 24.dp else 31.dp,
        animationSpec = tween(durationMillis = ACTION_ENTER_MS),
        label = "composer_primary_icon_size",
    )
    val primaryBg by animateColorAsState(
        targetValue = when {
            isListening -> MaterialTheme.colorScheme.error
            canSend -> MaterialTheme.colorScheme.primary
            else -> MaterialTheme.colorScheme.surfaceVariant
        },
        animationSpec = tween(durationMillis = MODE_SWAP_IN_MS),
        label = "composer_primary_bg",
    )
    val primaryFg by animateColorAsState(
        targetValue = when {
            isListening -> MaterialTheme.colorScheme.onError
            canSend -> MaterialTheme.colorScheme.onPrimary
            else -> MaterialTheme.colorScheme.onSurfaceVariant
        },
        animationSpec = tween(durationMillis = MODE_SWAP_IN_MS),
        label = "composer_primary_fg",
    )

    Column(
        modifier = modifier.width(86.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        AnimatedVisibility(
            visible = isGenerating,
            enter = expandVertically(
                animationSpec = tween(durationMillis = ACTION_ENTER_MS),
                expandFrom = Alignment.Top,
            ) + fadeIn(tween(durationMillis = ACTION_ENTER_MS)) + scaleIn(
                initialScale = 0.92f,
                animationSpec = tween(durationMillis = ACTION_ENTER_MS),
            ),
            exit = shrinkVertically(
                animationSpec = tween(durationMillis = ACTION_EXIT_MS),
                shrinkTowards = Alignment.Top,
            ) + fadeOut(tween(durationMillis = ACTION_EXIT_MS)) + scaleOut(
                targetScale = 0.92f,
                animationSpec = tween(durationMillis = ACTION_EXIT_MS),
            ),
        ) {
            Surface(
                shape = RoundedCornerShape(12.dp),
                color = MaterialTheme.colorScheme.errorContainer,
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(bottom = 6.dp)
                    .height(34.dp)
                    .semantics {
                        contentDescription = "Stop turn"
                        role = Role.Button
                    }
                    .clickable(onClick = onStopTurn),
            ) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterHorizontally),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        imageVector = Icons.Default.Stop,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onErrorContainer,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = "Stop",
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.onErrorContainer,
                    )
                }
            }
        }

        val isSendMode = hasDraftContent && !isListening
        val actionShape = RoundedCornerShape(primaryRadius)
        val primaryModifier = if (isSendMode) {
            Modifier.fillMaxWidth().height(primaryHeight).clickable(enabled = canSend, onClick = onSend)
        } else {
            Modifier
                .fillMaxWidth()
                .height(primaryHeight)
                .scale(pttScale)
                .pttGestureInput(
                    canSend = canSend,
                    sessionKey = sessionKey,
                    isListening = { latestIsListening },
                    onPress = { latestPttPress() },
                    onRelease = { latestPttRelease(it) },
                    onLatch = { latestPttLatch() },
                )
        }

        val activeBorderColor = if (isPttLatched) {
            MaterialTheme.colorScheme.onError
        } else {
            MaterialTheme.colorScheme.primaryContainer
        }
        Surface(
            shape = actionShape,
            color = primaryBg,
            border = if (!isSendMode && isListening) BorderStroke(3.dp, activeBorderColor) else null,
            modifier = primaryModifier,
        ) {
            Box(contentAlignment = Alignment.Center) {
                PrimaryActionIcon(
                    isSendMode = isSendMode,
                    isListening = isListening,
                    isPttLatched = isPttLatched,
                    isGenerating = isGenerating,
                    busySendMode = busySendMode,
                    tint = primaryFg,
                    iconSize = iconSize,
                )
            }
        }
    }
}

private fun Modifier.pttGestureInput(
    canSend: Boolean,
    sessionKey: String?,
    isListening: () -> Boolean,
    onPress: () -> Boolean,
    onRelease: (Boolean) -> Unit,
    onLatch: () -> Unit,
): Modifier = pointerInput(canSend, sessionKey) {
    awaitEachGesture {
        awaitFirstDown(requireUnconsumed = false)
        if (!canSend) return@awaitEachGesture
        if (isListening()) {
            if (waitForUpOrCancellation() != null) onRelease(true)
            return@awaitEachGesture
        }
        val downAt = SystemClock.uptimeMillis()
        val started = onPress()
        val up = try {
            waitForUpOrCancellation()
        } catch (ce: CancellationException) {
            if (started) onRelease(false)
            throw ce
        }
        if (started) {
            val heldMs = SystemClock.uptimeMillis() - downAt
            when (resolvePttRelease(false, up != null, heldMs)) {
                PttReleaseAction.STOP_AND_SEND -> onRelease(true)
                PttReleaseAction.LATCH_LISTENING -> onLatch()
                PttReleaseAction.CANCEL -> onRelease(false)
            }
        }
    }
}

@Composable
private fun PrimaryActionIcon(
    isSendMode: Boolean,
    isListening: Boolean,
    isPttLatched: Boolean,
    isGenerating: Boolean,
    busySendMode: BusySendMode,
    tint: androidx.compose.ui.graphics.Color,
    iconSize: androidx.compose.ui.unit.Dp,
) {
    val visualState = when {
        isSendMode -> 0
        isListening && isPttLatched -> 1
        else -> 2
    }
    AnimatedContent(
        targetState = visualState,
        transitionSpec = {
            (fadeIn(tween(MODE_SWAP_IN_MS)) + scaleIn(initialScale = 0.86f, animationSpec = tween(MODE_SWAP_IN_MS)))
                .togetherWith(
                    fadeOut(tween(MODE_SWAP_OUT_MS)) + scaleOut(targetScale = 0.86f, animationSpec = tween(MODE_SWAP_OUT_MS)),
                )
        },
        label = "composer_primary_mode",
    ) { modeState ->
        when (modeState) {
            0 -> Icon(
                imageVector = Icons.AutoMirrored.Filled.Send,
                contentDescription = when {
                    !isGenerating -> "Send"
                    busySendMode == BusySendMode.INTERRUPT -> "Interrupt and steer"
                    else -> "Queue follow-up"
                },
                tint = tint,
                modifier = Modifier.size(iconSize),
            )
            1 -> Icon(
                imageVector = Icons.Default.Stop,
                contentDescription = "Stop recording and send",
                tint = tint,
                modifier = Modifier.size(iconSize),
            )
            else -> Icon(
                imageVector = Icons.Default.Mic,
                contentDescription = when {
                    isListening -> "Release to send"
                    isGenerating -> "Hold to queue voice follow-up"
                    else -> "Hold to talk"
                },
                tint = tint,
                modifier = Modifier.size(iconSize),
            )
        }
    }
}
