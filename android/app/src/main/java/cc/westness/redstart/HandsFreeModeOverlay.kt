package cc.westness.redstart

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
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
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.luminance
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
import androidx.core.view.WindowCompat
import kotlinx.coroutines.launch

private val DISMISS_DRAG_THRESHOLD_DP = 110.dp

private class SavedSystemBarAppearance {
    var captured: Boolean = false
    var lightStatusBars: Boolean = false
    var lightNavigationBars: Boolean = false
    var initialLightTheme: Boolean = false
}

private tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}

/**
 * Suppresses accessibility semantics and keyboard/rotary focus traversal on underlying app chrome
 * while full-screen Hands-Free Mode is active.
 */
internal fun Modifier.suppressBehindHandsFreeMode(isHandsFreeMode: Boolean): Modifier =
    if (!isHandsFreeMode) {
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
 * Top-level animated host for [HandsFreeModeOverlay], rendered above the main drawer/scaffold
 * whenever Hands-Free Mode is active.
 */
@Composable
internal fun HandsFreeModeHost(
    state: RedstartUiState,
    onCanvasTap: () -> Unit,
    onPrimaryTap: () -> Unit,
    onTogglePause: () -> Unit,
    onExit: () -> Unit,
) {
    AnimatedVisibility(
        visible = state.isHandsFreeMode,
        enter = slideInVertically(animationSpec = tween(260), initialOffsetY = { it / 3 }) + fadeIn(tween(220)),
        exit = slideOutVertically(animationSpec = tween(220), targetOffsetY = { it / 3 }) + fadeOut(tween(180)),
    ) {
        val phase = resolveHandsFreePhase(
            isConnected = state.isConnected,
            hasSession = state.sessionId != null,
            isListening = state.isListening || state.isRecordingAudioClip,
            isSpeaking = state.isSpeaking,
            isGenerating = state.isGenerating,
            hasPendingInput = hasUnresolvedInteractiveItem(state.items),
            isPaused = state.handsFreeModePaused,
        )
        HandsFreeModeOverlay(
            phase = phase,
            voiceRmsDb = state.voiceRmsDb,
            isPaused = state.handsFreeModePaused,
            agentId = state.activeAgentId,
            onCanvasTap = onCanvasTap,
            onPrimaryTap = onPrimaryTap,
            onTogglePause = onTogglePause,
            onExit = onExit,
        )
    }
}

/**
 * Full-screen Hands-Free Mode takeover built on Redstart's eyes-free voice loop.
 * Renders only a glanceable 1-2 word state indicator alongside animated audio waveforms so
 * zero chat transcripts or readable paragraphs ever distract the user.
 */
@Composable
internal fun HandsFreeModeOverlay(
    phase: HandsFreePhase,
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

    // Always render light system-bar icons over Hands-Free Mode's OLED-dark backdrop,
    // even when the app is using Light theme, and restore prior appearance on exit.
    val isLightTheme = MaterialTheme.colorScheme.background.luminance() > 0.5f
    val latestLightTheme by rememberUpdatedState(isLightTheme)
    val savedBarAppearance = remember(view) { SavedSystemBarAppearance() }

    if (!view.isInEditMode) {
        SideEffect {
            val window = view.context.findActivity()?.window ?: return@SideEffect
            val controller = WindowCompat.getInsetsController(window, view)
            if (!savedBarAppearance.captured) {
                savedBarAppearance.captured = true
                savedBarAppearance.lightStatusBars = controller.isAppearanceLightStatusBars
                savedBarAppearance.lightNavigationBars = controller.isAppearanceLightNavigationBars
                savedBarAppearance.initialLightTheme = isLightTheme
            }
            controller.isAppearanceLightStatusBars = false
            controller.isAppearanceLightNavigationBars = false
        }
    }

    DisposableEffect(view) {
        val prevKeepScreenOn = view.keepScreenOn
        view.keepScreenOn = true
        onDispose {
            view.keepScreenOn = prevKeepScreenOn
            if (!view.isInEditMode && savedBarAppearance.captured) {
                savedBarAppearance.captured = false
                val window = view.context.findActivity()?.window ?: return@onDispose
                val controller = WindowCompat.getInsetsController(window, view)
                val themeChanged = latestLightTheme != savedBarAppearance.initialLightTheme
                controller.isAppearanceLightStatusBars =
                    if (themeChanged) latestLightTheme else savedBarAppearance.lightStatusBars
                controller.isAppearanceLightNavigationBars =
                    if (themeChanged) latestLightTheme else savedBarAppearance.lightNavigationBars
            }
        }
    }

    val palette = paletteForHandsFreePhase(phase, agentId)
    val surfaces = handsFreeSurfaceColorsFor(agentId)
    val bgColor by animateColorAsState(surfaces.background, tween(320), label = "hands_free_bg")
    val surfaceColor by animateColorAsState(surfaces.surface, tween(320), label = "hands_free_surface")
    val accent by animateColorAsState(
        targetValue = palette.primary,
        animationSpec = tween(durationMillis = 320),
        label = "hands_free_overlay_accent",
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
                HandsFreeTopBar(phase = phase, accent = accent)

                val canvasInteraction = remember { MutableInteractionSource() }
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .semantics {
                            contentDescription = handsFreeCanvasContentDescription(phase)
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
                    HandsFreeModeOscilloscope(
                        phase = phase,
                        voiceRmsDb = voiceRmsDb,
                        agentId = agentId,
                        modifier = Modifier.fillMaxSize(),
                    )
                }

                HandsFreeActionDock(
                    phase = phase,
                    accent = accent,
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
