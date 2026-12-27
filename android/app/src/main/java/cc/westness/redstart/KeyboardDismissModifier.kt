package cc.westness.redstart

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.input.pointer.PointerEvent
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.changedToDownIgnoreConsumed
import androidx.compose.ui.input.pointer.changedToUpIgnoreConsumed
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController

@Stable
internal class ComposerKeyboardDismissState(
    private val onDismiss: () -> Unit,
) {
    var isComposerFocused by mutableStateOf(false)
    var composerBoundsInRoot by mutableStateOf<Rect?>(null)

    fun dismiss() {
        onDismiss()
    }
}

internal fun hasComposerKeyboardBlockingOverlay(
    uiState: RedstartUiState,
    modals: RedstartModalState,
    drawerOpeningOrOpen: Boolean,
): Boolean = modals.hasAnyOverlay(
    drawerOpen = drawerOpeningOrOpen,
    isConnected = uiState.isConnected,
    hasCwd = uiState.cwd.isNotBlank(),
) || listOf(
    uiState.showHostManager,
    uiState.showConnectionEditor,
    uiState.pendingAuthPrompt != null,
    uiState.errorDialogMessage != null,
    uiState.pendingPairingConfirmation != null,
    uiState.pendingTriggerConfirmation != null,
    uiState.pendingHumanOps.isNotEmpty(),
    uiState.pendingMcpReconnect != null,
    uiState.pendingPhoneUrl != null,
    uiState.pendingPhoneClipboard != null,
    uiState.pendingPhoneFile != null,
    uiState.pendingSuggestedCommand != null,
).any { it }

@Composable
internal fun rememberComposerKeyboardDismissState(hasAnyOverlay: Boolean): ComposerKeyboardDismissState {
    val focusManager = LocalFocusManager.current
    val keyboardController = LocalSoftwareKeyboardController.current
    val currentFocusManager by rememberUpdatedState(focusManager)
    val currentKeyboardController by rememberUpdatedState(keyboardController)
    val state = remember {
        ComposerKeyboardDismissState {
            currentFocusManager.clearFocus(force = true)
            currentKeyboardController?.hide()
        }
    }
    LaunchedEffect(hasAnyOverlay) {
        if (hasAnyOverlay && state.isComposerFocused) {
            state.dismiss()
        }
    }
    return state
}

internal fun shouldDismissKeyboardForPointerDown(
    composerFocused: Boolean,
    pointerInRoot: Offset,
    composerBoundsInRoot: Rect?,
): Boolean {
    if (!composerFocused) return false
    return composerBoundsInRoot == null || !composerBoundsInRoot.contains(pointerInRoot)
}

private class OutsideGestureTracker {
    var downOutsidePos: Offset? = null
    var dismissedThisGesture: Boolean = false

    fun onInitialPass(
        event: PointerEvent,
        rootOffset: Offset,
        touchSlopSq: Float,
        state: ComposerKeyboardDismissState,
    ) {
        val freshDown = event.changes.firstOrNull { it.changedToDownIgnoreConsumed() }
        if (freshDown != null) {
            val downInRoot = freshDown.position + rootOffset
            val outside = shouldDismissKeyboardForPointerDown(
                composerFocused = state.isComposerFocused,
                pointerInRoot = downInRoot,
                composerBoundsInRoot = state.composerBoundsInRoot,
            )
            downOutsidePos = if (outside) downInRoot else null
            dismissedThisGesture = false
        }
        val anchor = downOutsidePos ?: return
        if (dismissedThisGesture) return
        val dragged = event.changes.any { c ->
            c.pressed && ((c.position + rootOffset) - anchor).getDistanceSquared() > touchSlopSq
        }
        if (dragged) {
            dismissedThisGesture = true
            if (state.isComposerFocused) state.dismiss()
        }
    }

    fun onFinalPass(event: PointerEvent, state: ComposerKeyboardDismissState) {
        if (downOutsidePos == null || event.changes.any { it.pressed }) return
        val shouldDismiss = !dismissedThisGesture && state.isComposerFocused
        downOutsidePos = null
        dismissedThisGesture = false
        if (shouldDismiss) state.dismiss()
    }
}

@Composable
internal fun Modifier.dismissKeyboardOnOutsidePointer(
    state: ComposerKeyboardDismissState,
): Modifier {
    val currentState by rememberUpdatedState(state)
    var rootOffset by remember { mutableStateOf(Offset.Zero) }
    return this
        .onGloballyPositioned { coords ->
            rootOffset = coords.positionInRoot()
        }
        .pointerInput(Unit) {
            val touchSlopSq = viewConfiguration.touchSlop * viewConfiguration.touchSlop
            awaitPointerEventScope {
                val tracker = OutsideGestureTracker()
                while (true) {
                    val initial = awaitPointerEvent(PointerEventPass.Initial)
                    tracker.onInitialPass(initial, rootOffset, touchSlopSq, currentState)
                    val finalEvent = awaitPointerEvent(PointerEventPass.Final)
                    tracker.onFinalPass(finalEvent, currentState)
                }
            }
        }
}

internal fun Modifier.trackComposerKeyboardBounds(
    state: ComposerKeyboardDismissState,
): Modifier = onGloballyPositioned { coords ->
    state.composerBoundsInRoot = coords.boundsInRoot()
}

/**
 * Arms a focusable field only when the user explicitly taps inside it while [enabled] is true,
 * preventing automatic focus transfer (e.g. when opening a navigation drawer) from popping up
 * the software keyboard unprompted.
 */
private suspend fun androidx.compose.ui.input.pointer.AwaitPointerEventScope.awaitCleanTapRelease(
    pointerId: androidx.compose.ui.input.pointer.PointerId,
    startPos: Offset,
    touchSlop: Float,
): Boolean {
    var cleanTap = true
    while (true) {
        val next = awaitPointerEvent(PointerEventPass.Initial)
        val tracked = next.changes.firstOrNull { it.id == pointerId } ?: return false
        if (next.changes.size > 1 || (tracked.position - startPos).getDistance() > touchSlop) cleanTap = false
        if (tracked.changedToUpIgnoreConsumed() || !tracked.pressed) {
            return cleanTap && tracked.changedToUpIgnoreConsumed()
        }
    }
}

@Composable
internal fun Modifier.armFocusOnTap(
    enabled: Boolean,
    armed: Boolean,
    onArm: () -> Unit,
): Modifier {
    val currentArmed by rememberUpdatedState(armed)
    val currentOnArm by rememberUpdatedState(onArm)
    return pointerInput(enabled) {
        if (!enabled) return@pointerInput
        awaitPointerEventScope {
            while (true) {
                val event = awaitPointerEvent(PointerEventPass.Initial)
                val down = event.changes.firstOrNull { it.changedToDownIgnoreConsumed() } ?: continue
                if (!currentArmed && awaitCleanTapRelease(down.id, down.position, viewConfiguration.touchSlop)) {
                    currentOnArm()
                }
            }
        }
    }
}
