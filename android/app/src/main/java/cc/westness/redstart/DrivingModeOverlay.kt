package cc.westness.redstart

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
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
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.hideFromAccessibility
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

private val DRIVING_ICON_MUTED = Color(0xFFC5D0E0)
private val DISMISS_DRAG_THRESHOLD_DP = 110.dp

/**
 * Suppresses accessibility semantics and keyboard/rotary focus traversal on underlying app chrome
 * while full-screen Driving Mode is active.
 */
internal fun Modifier.suppressBehindDrivingMode(isDrivingMode: Boolean): Modifier =
    if (!isDrivingMode) {
        this
    } else {
        this
            .clearAndSetSemantics { hideFromAccessibility() }
            .focusProperties {
                canFocus = false
                onEnter = { cancelFocusChange() }
            }
    }

/**
 * Top-level animated host for [DrivingModeOverlay], rendered above the main drawer/scaffold
 * whenever Driving Mode is active.
 */
@Composable
internal fun DrivingModeHost(
    state: RedstartUiState,
    onCanvasTap: () -> Unit,
    onPrimaryTap: () -> Unit,
    onTogglePause: () -> Unit,
    onExit: () -> Unit,
) {
    AnimatedVisibility(
        visible = state.isDrivingMode,
        enter = slideInVertically(animationSpec = tween(260), initialOffsetY = { it / 3 }) + fadeIn(tween(220)),
        exit = slideOutVertically(animationSpec = tween(220), targetOffsetY = { it / 3 }) + fadeOut(tween(180)),
    ) {
        val phase = resolveDrivingPhase(
            isConnected = state.isConnected,
            hasSession = state.sessionId != null,
            isListening = state.isListening || state.isRecordingAudioClip,
            isSpeaking = state.isSpeaking,
            isGenerating = state.isGenerating,
            hasPendingInput = hasUnresolvedInteractiveItem(state.items),
            isPaused = state.drivingModePaused,
        )
        DrivingModeOverlay(
            phase = phase,
            voiceRmsDb = state.voiceRmsDb,
            isPaused = state.drivingModePaused,
            agentId = state.activeAgentId,
            onCanvasTap = onCanvasTap,
            onPrimaryTap = onPrimaryTap,
            onTogglePause = onTogglePause,
            onExit = onExit,
        )
    }
}

/**
 * Full-screen, zero-text Driving Mode takeover built on Redstart's hands-free voice loop.
 * Deliberately renders zero readable text so nothing tempts the driver to look away from the road.
 */
@Composable
internal fun DrivingModeOverlay(
    phase: DrivingPhase,
    voiceRmsDb: Float,
    isPaused: Boolean,
    onCanvasTap: () -> Unit,
    onPrimaryTap: () -> Unit,
    onTogglePause: () -> Unit,
    onExit: () -> Unit,
    modifier: Modifier = Modifier,
    agentId: String? = null,
) {
    val view = LocalView.current
    val haptics = LocalHapticFeedback.current
    val focusManager = LocalFocusManager.current
    val keyboardController = LocalSoftwareKeyboardController.current
    val scope = rememberCoroutineScope()
    val density = LocalDensity.current
    val dismissThresholdPx = with(density) { DISMISS_DRAG_THRESHOLD_DP.toPx() }
    val dragOffsetY = remember { Animatable(0f) }
    val latestOnExit by rememberUpdatedState(onExit)

    LaunchedEffect(Unit) {
        focusManager.clearFocus(force = true)
        keyboardController?.hide()
    }

    BackHandler(enabled = true) {
        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
        latestOnExit()
    }

    DisposableEffect(view) {
        val prevKeepScreenOn = view.keepScreenOn
        view.keepScreenOn = true
        onDispose {
            view.keepScreenOn = prevKeepScreenOn
        }
    }

    val palette = paletteForDrivingPhase(phase, agentId)
    val surfaces = drivingSurfaceColorsFor(agentId)
    val bgColor by animateColorAsState(surfaces.background, tween(320), label = "driving_bg")
    val surfaceColor by animateColorAsState(surfaces.surface, tween(320), label = "driving_surface")
    val accent by animateColorAsState(
        targetValue = palette.primary,
        animationSpec = tween(durationMillis = 320),
        label = "driving_overlay_accent",
    )

    // Stationary full-screen opaque backdrop prevents underlying chat text or TopAppBar touches
    // from bleeding through during drag-to-dismiss without injecting an unlabeled clickable node.
    Box(
        modifier = modifier
            .fillMaxSize()
            .background(bgColor)
            .pointerInput(Unit) {
                awaitPointerEventScope {
                    while (true) {
                        awaitPointerEvent(PointerEventPass.Main)
                    }
                }
            },
    ) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .graphicsLayer {
                    translationY = dragOffsetY.value
                    val progress = (dragOffsetY.value / (dismissThresholdPx * 2.2f)).coerceIn(0f, 0.45f)
                    alpha = 1f - progress
                }
                .pointerInput(dismissThresholdPx) {
                    var dragPx = 0f
                    detectVerticalDragGestures(
                        onDragStart = { dragPx = dragOffsetY.value },
                        onDragEnd = {
                            val finalOffset = dragPx
                            if (finalOffset >= dismissThresholdPx) {
                                haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                                latestOnExit()
                            } else {
                                dragPx = 0f
                                scope.launch {
                                    dragOffsetY.animateTo(
                                        targetValue = 0f,
                                        animationSpec = spring(stiffness = Spring.StiffnessMediumLow),
                                    )
                                }
                            }
                        },
                        onDragCancel = {
                            dragPx = 0f
                            scope.launch {
                                dragOffsetY.animateTo(
                                    targetValue = 0f,
                                    animationSpec = spring(stiffness = Spring.StiffnessMediumLow),
                                )
                            }
                        },
                        onVerticalDrag = { _, dragAmount ->
                            dragPx = (dragPx + dragAmount).coerceAtLeast(0f)
                            val target = dragPx
                            scope.launch { dragOffsetY.snapTo(target) }
                        },
                    )
                },
        ) {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .statusBarsPadding()
                    .navigationBarsPadding(),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                DrivingTopBar(phase = phase, accent = accent, surfaceColor = surfaceColor)

                val canvasInteraction = remember { MutableInteractionSource() }
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .semantics {
                            contentDescription = drivingCanvasContentDescription(phase)
                            role = Role.Button
                        }
                        .clickable(
                            interactionSource = canvasInteraction,
                            indication = null,
                            onClick = {
                                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                                onCanvasTap()
                            },
                        ),
                    contentAlignment = Alignment.Center,
                ) {
                    DrivingModeOscilloscope(
                        phase = phase,
                        voiceRmsDb = voiceRmsDb,
                        agentId = agentId,
                        modifier = Modifier.fillMaxSize(),
                    )
                }

                DrivingActionDock(
                    phase = phase,
                    accent = accent,
                    bgColor = bgColor,
                    surfaceColor = surfaceColor,
                    isPaused = isPaused,
                    onTogglePause = {
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        onTogglePause()
                    },
                    onPrimaryTap = {
                        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                        onPrimaryTap()
                    },
                    onExit = {
                        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                        onExit()
                    },
                )
            }
        }
    }
}

@Composable
private fun DrivingTopBar(phase: DrivingPhase, accent: Color, surfaceColor: Color) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 12.dp, bottom = 8.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(16.dp),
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
    }
}

@Composable
private fun DrivingActionDock(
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

private fun drivingPhaseBadgeIcon(phase: DrivingPhase): ImageVector = when (phase) {
    DrivingPhase.LISTENING -> Icons.Rounded.Mic
    DrivingPhase.SPEAKING -> Icons.AutoMirrored.Rounded.VolumeUp
    DrivingPhase.THINKING -> Icons.Rounded.GraphicEq
    DrivingPhase.NEEDS_INPUT -> Icons.Rounded.NotificationsActive
    DrivingPhase.PAUSED -> Icons.Rounded.MicOff
    DrivingPhase.DISCONNECTED -> Icons.Rounded.CloudOff
    DrivingPhase.READY -> Icons.Rounded.DirectionsCar
}

private fun drivingPhaseBadgeDescription(phase: DrivingPhase): String = when (phase) {
    DrivingPhase.LISTENING -> "Driving mode listening"
    DrivingPhase.SPEAKING -> "Driving mode speaking"
    DrivingPhase.THINKING -> "Driving mode thinking"
    DrivingPhase.NEEDS_INPUT -> "Driving mode waiting for input"
    DrivingPhase.PAUSED -> "Driving mode paused"
    DrivingPhase.DISCONNECTED -> "Driving mode disconnected"
    DrivingPhase.READY -> "Driving mode ready"
}

private fun drivingPrimaryButtonIcon(phase: DrivingPhase): ImageVector = when (phase) {
    DrivingPhase.THINKING -> Icons.Rounded.Stop
    DrivingPhase.DISCONNECTED -> Icons.Rounded.CloudOff
    DrivingPhase.PAUSED -> Icons.Rounded.MicOff
    DrivingPhase.LISTENING,
    DrivingPhase.SPEAKING,
    DrivingPhase.NEEDS_INPUT,
    DrivingPhase.READY,
    -> Icons.Rounded.Mic
}

private fun drivingPrimaryButtonDescription(phase: DrivingPhase): String = when (phase) {
    DrivingPhase.LISTENING -> "Send voice message"
    DrivingPhase.THINKING -> "Cancel response"
    DrivingPhase.SPEAKING -> "Interrupt and speak"
    DrivingPhase.DISCONNECTED -> "Disconnected"
    DrivingPhase.NEEDS_INPUT,
    DrivingPhase.PAUSED,
    DrivingPhase.READY,
    -> "Start speaking"
}

private fun drivingCanvasContentDescription(phase: DrivingPhase): String = when (phase) {
    DrivingPhase.LISTENING -> "Audio oscilloscope, tap to send"
    DrivingPhase.SPEAKING -> "Audio oscilloscope, tap to interrupt and speak"
    DrivingPhase.THINKING -> "Audio oscilloscope, agent thinking"
    DrivingPhase.DISCONNECTED -> "Audio oscilloscope, disconnected"
    DrivingPhase.NEEDS_INPUT,
    DrivingPhase.PAUSED,
    DrivingPhase.READY,
    -> "Audio oscilloscope, tap to speak"
}
