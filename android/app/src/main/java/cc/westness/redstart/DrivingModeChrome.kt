package cc.westness.redstart

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.animation.core.tween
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
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val DRIVING_ICON_MUTED = Color(0xFFC5D0E0)
private val DRIVING_LABEL_COLOR = Color(0xFFF3F6FB)

/**
 * Glanceable 1-2 word state indicator shown in Driving Mode v2.
 * Strictly capped to 1-2 short words so drivers can read state peripherally with zero transcript text.
 */
internal fun drivingPhaseLabel(phase: DrivingPhase): String = when (phase) {
    DrivingPhase.LISTENING -> "Listening"
    DrivingPhase.THINKING -> "Thinking…"
    DrivingPhase.SPEAKING -> "Speaking"
    DrivingPhase.NEEDS_INPUT -> "Needs input"
    DrivingPhase.PAUSED -> "Paused"
    DrivingPhase.READY -> "Ready"
    DrivingPhase.DISCONNECTED -> "Offline"
}

@Composable
internal fun DrivingTopBar(phase: DrivingPhase, accent: Color, surfaceColor: Color) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 12.dp, bottom = 8.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(
            modifier = Modifier
                .width(44.dp)
                .height(5.dp)
                .background(
                    color = Color.White.copy(alpha = 0.22f),
                    shape = RoundedCornerShape(3.dp),
                ),
        )
        Surface(
            shape = CircleShape,
            color = surfaceColor,
            border = BorderStroke(1.5.dp, accent.copy(alpha = 0.45f)),
            modifier = Modifier.size(52.dp),
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(
                    imageVector = drivingPhaseBadgeIcon(phase),
                    contentDescription = drivingPhaseBadgeDescription(phase),
                    tint = accent,
                    modifier = Modifier.size(26.dp),
                )
            }
        }
        Surface(
            shape = RoundedCornerShape(999.dp),
            color = surfaceColor.copy(alpha = 0.92f),
            border = BorderStroke(1.dp, accent.copy(alpha = 0.40f)),
        ) {
            AnimatedContent(
                targetState = drivingPhaseLabel(phase),
                transitionSpec = { fadeIn(tween(180)) togetherWith fadeOut(tween(140)) },
                label = "driving_state_label",
            ) { label ->
                Text(
                    text = label,
                    color = DRIVING_LABEL_COLOR,
                    fontSize = 18.sp,
                    fontWeight = FontWeight.SemiBold,
                    letterSpacing = 0.4.sp,
                    maxLines = 1,
                    softWrap = false,
                    overflow = TextOverflow.Clip,
                    modifier = Modifier.padding(horizontal = 20.dp, vertical = 7.dp),
                )
            }
        }
    }
}

@Composable
internal fun DrivingActionDock(
    phase: DrivingPhase,
    accent: Color,
    bgColor: Color,
    surfaceColor: Color,
    isPaused: Boolean,
    onTogglePause: () -> Unit,
    onPrimaryTap: () -> Unit,
    onExit: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 28.dp, vertical = 28.dp),
        horizontalArrangement = Arrangement.SpaceEvenly,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val pauseBorder = if (isPaused) accent.copy(alpha = 0.7f) else Color.White.copy(alpha = 0.14f)
        Surface(
            shape = CircleShape,
            color = surfaceColor,
            border = BorderStroke(1.5.dp, pauseBorder),
            modifier = Modifier
                .size(68.dp)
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
                    tint = if (isPaused) accent else DRIVING_ICON_MUTED,
                    modifier = Modifier.size(30.dp),
                )
            }
        }

        val primaryEnabled = phase != DrivingPhase.DISCONNECTED
        val primaryFill = if (primaryEnabled) accent else surfaceColor
        val primaryTint = if (primaryEnabled) bgColor else accent
        Surface(
            shape = CircleShape,
            color = primaryFill,
            border = BorderStroke(3.dp, accent.copy(alpha = 0.35f)),
            modifier = Modifier
                .size(88.dp)
                .semantics {
                    contentDescription = drivingPrimaryButtonDescription(phase)
                    role = Role.Button
                }
                .clickable(enabled = primaryEnabled, onClick = onPrimaryTap),
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(
                    imageVector = drivingPrimaryButtonIcon(phase),
                    contentDescription = null,
                    tint = primaryTint,
                    modifier = Modifier.size(40.dp),
                )
            }
        }

        Surface(
            shape = CircleShape,
            color = surfaceColor,
            border = BorderStroke(1.5.dp, Color.White.copy(alpha = 0.14f)),
            modifier = Modifier
                .size(68.dp)
                .semantics {
                    contentDescription = "Exit driving mode"
                    role = Role.Button
                }
                .clickable(onClick = onExit),
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(
                    imageVector = Icons.Rounded.KeyboardArrowDown,
                    contentDescription = null,
                    tint = DRIVING_ICON_MUTED,
                    modifier = Modifier.size(34.dp),
                )
            }
        }
    }
}

internal fun drivingPhaseBadgeIcon(phase: DrivingPhase): ImageVector = when (phase) {
    DrivingPhase.LISTENING -> Icons.Rounded.Mic
    DrivingPhase.SPEAKING -> Icons.AutoMirrored.Rounded.VolumeUp
    DrivingPhase.THINKING -> Icons.Rounded.GraphicEq
    DrivingPhase.NEEDS_INPUT -> Icons.Rounded.NotificationsActive
    DrivingPhase.PAUSED -> Icons.Rounded.MicOff
    DrivingPhase.DISCONNECTED -> Icons.Rounded.CloudOff
    DrivingPhase.READY -> Icons.Rounded.DirectionsCar
}

internal fun drivingPhaseBadgeDescription(phase: DrivingPhase): String = when (phase) {
    DrivingPhase.LISTENING -> "Driving mode listening"
    DrivingPhase.SPEAKING -> "Driving mode speaking"
    DrivingPhase.THINKING -> "Driving mode thinking"
    DrivingPhase.NEEDS_INPUT -> "Driving mode waiting for input"
    DrivingPhase.PAUSED -> "Driving mode paused"
    DrivingPhase.DISCONNECTED -> "Driving mode disconnected"
    DrivingPhase.READY -> "Driving mode ready"
}

internal fun drivingPrimaryButtonIcon(phase: DrivingPhase): ImageVector = when (phase) {
    DrivingPhase.THINKING -> Icons.Rounded.Stop
    DrivingPhase.DISCONNECTED -> Icons.Rounded.CloudOff
    DrivingPhase.PAUSED -> Icons.Rounded.MicOff
    DrivingPhase.LISTENING,
    DrivingPhase.SPEAKING,
    DrivingPhase.NEEDS_INPUT,
    DrivingPhase.READY,
    -> Icons.Rounded.Mic
}

internal fun drivingPrimaryButtonDescription(phase: DrivingPhase): String = when (phase) {
    DrivingPhase.LISTENING -> "Send voice message"
    DrivingPhase.THINKING -> "Cancel response"
    DrivingPhase.SPEAKING -> "Interrupt and speak"
    DrivingPhase.DISCONNECTED -> "Disconnected"
    DrivingPhase.NEEDS_INPUT,
    DrivingPhase.PAUSED,
    DrivingPhase.READY,
    -> "Start speaking"
}

internal fun drivingCanvasContentDescription(phase: DrivingPhase): String = when (phase) {
    DrivingPhase.LISTENING -> "Audio oscilloscope, tap to send"
    DrivingPhase.SPEAKING -> "Audio oscilloscope, tap to interrupt and speak"
    DrivingPhase.THINKING -> "Audio oscilloscope, agent thinking"
    DrivingPhase.DISCONNECTED -> "Audio oscilloscope, disconnected"
    DrivingPhase.NEEDS_INPUT,
    DrivingPhase.PAUSED,
    DrivingPhase.READY,
    -> "Audio oscilloscope, tap to speak"
}
