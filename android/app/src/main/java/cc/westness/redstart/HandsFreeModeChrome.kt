package cc.westness.redstart

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.VolumeUp
import androidx.compose.material.icons.rounded.CloudOff
import androidx.compose.material.icons.rounded.DirectionsCar
import androidx.compose.material.icons.rounded.GraphicEq
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Mic
import androidx.compose.material.icons.rounded.MicOff
import androidx.compose.material.icons.rounded.NotificationsActive
import androidx.compose.material.icons.rounded.Pause
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val HANDS_FREE_ICON_MUTED = Color(0xFFA8B3C5)
private val HANDS_FREE_LABEL_COLOR = Color(0xFFE6ECF5)

/**
 * Glanceable 1-2 word state indicator shown in Hands-Free Mode.
 * Strictly capped to 1-2 short words so users can read state peripherally with zero transcript text.
 */
internal fun handsFreePhaseLabel(phase: HandsFreePhase): String = when (phase) {
    HandsFreePhase.LISTENING -> "Listening"
    HandsFreePhase.THINKING -> "Thinking…"
    HandsFreePhase.SPEAKING -> "Speaking"
    HandsFreePhase.NEEDS_INPUT -> "Needs input"
    HandsFreePhase.PAUSED -> "Paused"
    HandsFreePhase.READY -> "Ready"
    HandsFreePhase.DISCONNECTED -> "Offline"
}

@Composable
internal fun HandsFreeTopBar(phase: HandsFreePhase, accent: Color) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 14.dp, bottom = 12.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(22.dp),
    ) {
        Box(
            modifier = Modifier
                .width(36.dp)
                .height(4.dp)
                .background(
                    color = Color.White.copy(alpha = 0.16f),
                    shape = RoundedCornerShape(2.dp),
                ),
        )
        AnimatedContent(
            targetState = phase,
            transitionSpec = { fadeIn(tween(240)) togetherWith fadeOut(tween(180)) },
            label = "hands_free_state_header",
        ) { currentPhase ->
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(9.dp),
            ) {
                Icon(
                    imageVector = handsFreePhaseBadgeIcon(currentPhase),
                    contentDescription = handsFreePhaseBadgeDescription(currentPhase),
                    tint = accent.copy(alpha = 0.88f),
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = handsFreePhaseLabel(currentPhase),
                    color = HANDS_FREE_LABEL_COLOR.copy(alpha = 0.90f),
                    fontSize = 17.sp,
                    fontWeight = FontWeight.Medium,
                    letterSpacing = 0.5.sp,
                    maxLines = 1,
                    softWrap = false,
                    overflow = TextOverflow.Clip,
                )
            }
        }
    }
}

@Composable
internal fun HandsFreeActionDock(
    phase: HandsFreePhase,
    accent: Color,
    surfaceColor: Color,
    isPaused: Boolean,
    onTogglePause: () -> Unit,
    onPrimaryTap: () -> Unit,
    onExit: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 36.dp, vertical = 32.dp),
        horizontalArrangement = Arrangement.SpaceEvenly,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val secondaryFill = Color.White.copy(alpha = 0.05f)
        val pauseBorder = if (isPaused) accent.copy(alpha = 0.55f) else Color.White.copy(alpha = 0.08f)
        Surface(
            shape = CircleShape,
            color = if (isPaused) lerp(surfaceColor, accent, 0.12f) else secondaryFill,
            border = BorderStroke(1.dp, pauseBorder),
            modifier = Modifier
                .size(62.dp)
                .semantics {
                    contentDescription = if (isPaused) "Resume hands-free listening" else "Pause hands-free listening"
                    role = Role.Button
                }
                .clickable(onClick = onTogglePause),
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(
                    imageVector = if (isPaused) Icons.Rounded.PlayArrow else Icons.Rounded.Pause,
                    contentDescription = null,
                    tint = if (isPaused) accent else HANDS_FREE_ICON_MUTED.copy(alpha = 0.82f),
                    modifier = Modifier.size(25.dp),
                )
            }
        }

        val primaryEnabled = phase != HandsFreePhase.DISCONNECTED
        val isActiveVoice = phase == HandsFreePhase.LISTENING || phase == HandsFreePhase.SPEAKING
        val primaryFill = when {
            !primaryEnabled -> secondaryFill
            isActiveVoice -> lerp(surfaceColor, accent, 0.18f)
            else -> lerp(surfaceColor, accent, 0.10f)
        }
        val primaryBorder = if (primaryEnabled) {
            accent.copy(alpha = if (isActiveVoice) 0.62f else 0.38f)
        } else {
            Color.White.copy(alpha = 0.10f)
        }
        val primaryTint = if (primaryEnabled) accent else accent.copy(alpha = 0.65f)
        Surface(
            shape = CircleShape,
            color = primaryFill,
            border = BorderStroke(1.5.dp, primaryBorder),
            modifier = Modifier
                .size(76.dp)
                .semantics {
                    contentDescription = handsFreePrimaryButtonDescription(phase)
                    role = Role.Button
                }
                .clickable(enabled = primaryEnabled, onClick = onPrimaryTap),
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(
                    imageVector = handsFreePrimaryButtonIcon(phase),
                    contentDescription = null,
                    tint = primaryTint,
                    modifier = Modifier.size(31.dp),
                )
            }
        }

        Surface(
            shape = CircleShape,
            color = secondaryFill,
            border = BorderStroke(1.dp, Color.White.copy(alpha = 0.08f)),
            modifier = Modifier
                .size(62.dp)
                .semantics {
                    contentDescription = "Exit hands-free mode"
                    role = Role.Button
                }
                .clickable(onClick = onExit),
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(
                    imageVector = Icons.Rounded.KeyboardArrowDown,
                    contentDescription = null,
                    tint = HANDS_FREE_ICON_MUTED.copy(alpha = 0.82f),
                    modifier = Modifier.size(28.dp),
                )
            }
        }
    }
}

internal fun handsFreePhaseBadgeIcon(phase: HandsFreePhase): ImageVector = when (phase) {
    HandsFreePhase.LISTENING -> Icons.Rounded.Mic
    HandsFreePhase.SPEAKING -> Icons.AutoMirrored.Rounded.VolumeUp
    HandsFreePhase.THINKING -> Icons.Rounded.GraphicEq
    HandsFreePhase.NEEDS_INPUT -> Icons.Rounded.NotificationsActive
    HandsFreePhase.PAUSED -> Icons.Rounded.MicOff
    HandsFreePhase.DISCONNECTED -> Icons.Rounded.CloudOff
    HandsFreePhase.READY -> Icons.Rounded.DirectionsCar
}

internal fun handsFreePhaseBadgeDescription(phase: HandsFreePhase): String = when (phase) {
    HandsFreePhase.LISTENING -> "Hands-free mode listening"
    HandsFreePhase.SPEAKING -> "Hands-free mode speaking"
    HandsFreePhase.THINKING -> "Hands-free mode thinking"
    HandsFreePhase.NEEDS_INPUT -> "Hands-free mode waiting for input"
    HandsFreePhase.PAUSED -> "Hands-free mode paused"
    HandsFreePhase.DISCONNECTED -> "Hands-free mode disconnected"
    HandsFreePhase.READY -> "Hands-free mode ready"
}

internal fun handsFreePrimaryButtonIcon(phase: HandsFreePhase): ImageVector = when (phase) {
    HandsFreePhase.THINKING -> Icons.Rounded.Stop
    HandsFreePhase.DISCONNECTED -> Icons.Rounded.CloudOff
    HandsFreePhase.PAUSED -> Icons.Rounded.MicOff
    HandsFreePhase.LISTENING,
    HandsFreePhase.SPEAKING,
    HandsFreePhase.NEEDS_INPUT,
    HandsFreePhase.READY,
    -> Icons.Rounded.Mic
}

internal fun handsFreePrimaryButtonDescription(phase: HandsFreePhase): String = when (phase) {
    HandsFreePhase.LISTENING -> "Send voice message"
    HandsFreePhase.THINKING -> "Cancel response"
    HandsFreePhase.SPEAKING -> "Interrupt and speak"
    HandsFreePhase.DISCONNECTED -> "Disconnected"
    HandsFreePhase.NEEDS_INPUT,
    HandsFreePhase.PAUSED,
    HandsFreePhase.READY,
    -> "Start speaking"
}

internal fun handsFreeCanvasContentDescription(phase: HandsFreePhase): String = when (phase) {
    HandsFreePhase.LISTENING -> "Audio oscilloscope, tap to send"
    HandsFreePhase.SPEAKING -> "Audio oscilloscope, tap to interrupt and speak"
    HandsFreePhase.THINKING -> "Audio oscilloscope, agent thinking"
    HandsFreePhase.DISCONNECTED -> "Audio oscilloscope, disconnected"
    HandsFreePhase.NEEDS_INPUT,
    HandsFreePhase.PAUSED,
    HandsFreePhase.READY,
    -> "Audio oscilloscope, tap to speak"
}
