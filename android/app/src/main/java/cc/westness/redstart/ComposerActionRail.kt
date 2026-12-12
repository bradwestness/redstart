package cc.westness.redstart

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
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material.icons.rounded.DirectionsCar
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.scale
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp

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
    onEnterHandsFreeMode: () -> Unit = {},
) {
    val latestPttPress by rememberUpdatedState(onPttPress)
    val latestPttRelease by rememberUpdatedState(onPttRelease)
    val latestPttLatch by rememberUpdatedState(onPttLatch)
    val latestEnterHandsFreeMode by rememberUpdatedState(onEnterHandsFreeMode)
    val latestIsListening by rememberUpdatedState(isListening)
    var handsFreeSwipeProgress by remember { mutableFloatStateOf(0f) }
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
                .semantics(mergeDescendants = true) {
                    role = Role.Button
                    if (canSend) {
                        customActions = listOf(
                            CustomAccessibilityAction("Enter hands-free mode") {
                                latestEnterHandsFreeMode()
                                true
                            },
                        )
                    }
                }
                .pttGestureInput(
                    canSend = canSend,
                    sessionKey = sessionKey,
                    callbacks = PttGestureCallbacks(
                        isListening = { latestIsListening },
                        onPress = { latestPttPress() },
                        onRelease = { latestPttRelease(it) },
                        onLatch = { latestPttLatch() },
                        onHandsFreeSwipeProgress = { handsFreeSwipeProgress = it },
                        onEnterHandsFreeMode = { latestEnterHandsFreeMode() },
                    ),
                )
        }

        val activeBorderColor = if (isPttLatched) {
            MaterialTheme.colorScheme.onError
        } else {
            MaterialTheme.colorScheme.primaryContainer
        }
        Box(contentAlignment = Alignment.TopCenter) {
            Surface(
                shape = actionShape,
                color = primaryBg,
                border = if (!isSendMode && isListening) BorderStroke(3.dp, activeBorderColor) else null,
                modifier = primaryModifier
                    .nudgeAnchor(NudgeId.HANDS_FREE_MODE)
                    .nudgeAnchor(NudgeId.PROMPT_QUEUE),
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
            if (!isSendMode && handsFreeSwipeProgress > 0.01f) {
                HandsFreeSwipeHintPill(progress = handsFreeSwipeProgress)
            }
        }
    }
}

@Composable
private fun HandsFreeSwipeHintPill(progress: Float) {
    val clamped = progress.coerceIn(0f, 1f)
    Surface(
        shape = CircleShape,
        color = MaterialTheme.colorScheme.primaryContainer,
        border = BorderStroke(1.5.dp, MaterialTheme.colorScheme.primary),
        modifier = Modifier
            .size(40.dp)
            .graphicsLayer {
                translationY = -(24.dp.toPx() + 34.dp.toPx() * clamped)
                alpha = (0.35f + 0.65f * clamped).coerceIn(0f, 1f)
                val s = 0.84f + 0.24f * clamped
                scaleX = s
                scaleY = s
            },
    ) {
        Box(contentAlignment = Alignment.Center) {
            Icon(
                imageVector = Icons.Rounded.DirectionsCar,
                contentDescription = "Swipe up for hands-free mode",
                tint = MaterialTheme.colorScheme.onPrimaryContainer,
                modifier = Modifier.size(22.dp),
            )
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
