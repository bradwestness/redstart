package cc.westness.redstart

import android.content.Context
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

internal val LocalNudgeAnchors = compositionLocalOf<NudgeAnchorRegistry?> { null }
internal val LocalNudgeController = compositionLocalOf<FeatureNudgeController?> { null }

@Composable
internal fun rememberFeatureNudgeController(
    wsUrl: String,
    token: String?,
    isConnected: Boolean = false,
): FeatureNudgeController {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val latestUrl by rememberUpdatedState(wsUrl)
    val latestToken by rememberUpdatedState(token)
    val store = remember(context) {
        runCatching {
            context.applicationContext.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE)
        }.getOrNull()
    }
    val controller = remember(store, scope) {
        FeatureNudgeController(
            store = store,
            scope = scope,
            pushPrefs = { patch ->
                val url = latestUrl.trim()
                if (url.isNotEmpty()) FleetApiClient.pushSyncedPrefs(url, latestToken, patch)
            },
        )
    }
    val syncState by FeatureNudgeStore.hostSyncState.collectAsState()
    LaunchedEffect(syncState, wsUrl, isConnected) {
        val trimmed = wsUrl.trim()
        if (!isConnected || trimmed.isEmpty()) {
            controller.resetSyncState()
            return@LaunchedEffect
        }
        val matchesHost = syncState.synced &&
            (syncState.hostUrl.isEmpty() || syncState.hostUrl == trimmed)
        if (matchesHost) {
            controller.reloadFromLocalCache(markSynced = true)
        } else {
            controller.resetSyncState()
        }
    }
    LaunchedEffect(wsUrl, isConnected) {
        val trimmed = wsUrl.trim()
        if (!isConnected || trimmed.isEmpty()) return@LaunchedEffect
        val cur = FeatureNudgeStore.hostSyncState.value
        if (cur.synced && (cur.hostUrl.isEmpty() || cur.hostUrl == trimmed)) return@LaunchedEffect
        delay(2_600L)
        controller.markSyncFallbackReady()
    }
    return controller
}

internal fun Modifier.nudgeAnchor(id: NudgeId): Modifier = composed {
    val registry = LocalNudgeAnchors.current
    val token = remember { Any() }
    DisposableEffect(registry, id, token) {
        onDispose { registry?.remove(id, token) }
    }
    if (registry == null) {
        this
    } else {
        this.onGloballyPositioned { coords ->
            if (coords.isAttached) {
                registry.update(id, coords.boundsInRoot(), token)
            } else {
                registry.remove(id, token)
            }
        }
    }
}

internal fun timelineContainsDiagram(items: List<TimelineItem>): Boolean = items.any { item ->
    item is TimelineItem.Chat &&
        item.sender == "Agent" &&
        (item.body.contains("```mermaid", ignoreCase = true) || item.body.contains("<svg", ignoreCase = true))
}

@Composable
private fun TrackDiscoveredNudgeUsage(
    state: RedstartUiState,
    controller: FeatureNudgeController,
) {
    LaunchedEffect(state.isHandsFreeMode) {
        if (state.isHandsFreeMode) controller.markUsed(NudgeId.HANDS_FREE_MODE)
    }
    LaunchedEffect(state.queuedPrompts.isNotEmpty()) {
        if (state.queuedPrompts.isNotEmpty()) controller.markUsed(NudgeId.PROMPT_QUEUE)
    }
    LaunchedEffect(state.pendingResources.isNotEmpty()) {
        if (state.pendingResources.isNotEmpty()) controller.markUsed(NudgeId.FILE_MENTIONS)
    }
    LaunchedEffect(state.fleet.isOpen, state.showHostManager) {
        if (state.fleet.isOpen || state.showHostManager) controller.markUsed(NudgeId.HOST_SWITCHER)
    }
    LaunchedEffect(state.composerDraft) {
        val trimmed = state.composerDraft.trimStart()
        if (trimmed.startsWith("/") && trimmed.length >= 2) {
            controller.markUsed(NudgeId.SLASH_COMMANDS)
        } else if (FILE_MENTION_PATTERN.containsMatchIn(state.composerDraft)) {
            controller.markUsed(NudgeId.FILE_MENTIONS)
        }
    }
}

@Composable
internal fun RedstartNudgeOverlayHost(
    state: RedstartUiState,
    controller: FeatureNudgeController,
    anchorRegistry: NudgeAnchorRegistry,
    hasActiveOverlay: Boolean,
    onTriggerServerUpdate: (String) -> Unit = {},
    onTipsDisabledNotice: () -> Unit,
) {
    TrackDiscoveredNudgeUsage(state = state, controller = controller)
    val availableServerUpdate = rememberAvailableServerUpdate(state = state)

    val nudgePrefs by controller.prefs.collectAsState()
    val hasPending = remember(state.items) {
        ElicitationReplyHelper.hasPendingElicitation(state.items) ||
            state.items.any { it is TimelineItem.Permission && it.resolvedLabel == null }
    }
    val hasDiagram = remember(state.items) { timelineContainsDiagram(state.items) }
    val hasDraftOrAttachments = state.composerDraft.isNotBlank() ||
        state.pendingImages.isNotEmpty() ||
        state.pendingResources.isNotEmpty()
    val evalCtx = NudgeEvaluationContext(
        isConnected = state.isConnected,
        isGenerating = state.isGenerating,
        isHandsFreeMode = state.isHandsFreeMode,
        isListening = state.isListening || state.isRecordingAudioClip,
        hasActiveOverlay = hasActiveOverlay ||
            hasBlockingUiStateOverlay(state) ||
            anchorRegistry.hasRegisteredOverlay,
        hasPendingInteraction = hasPending,
        hasDraftText = hasDraftOrAttachments,
        hasWorkspaceFiles = state.workspaceFiles.isNotEmpty(),
        hasSlashCommands = state.slashCommands.isNotEmpty(),
        itemCount = state.items.size,
        hasDiagramItem = hasDiagram,
        dirtyGitFileCount = state.gitStatus?.files?.size ?: 0,
        availableAnchors = anchorRegistry.availableIds(),
        availableServerUpdate = availableServerUpdate,
        isUpdatingServer = state.isUpdatingServer,
        hasMultipleHosts = state.savedHosts.size > 1 ||
            state.fleet.trustedPeers.isNotEmpty() ||
            state.fleet.healthHosts.size > 1 ||
            state.discoveredHosts.size > 1,
    )
    FeatureNudgeCoachMarkHost(
        prefs = nudgePrefs,
        evalContext = evalCtx,
        anchorRegistry = anchorRegistry,
        lastDismissedAtMs = controller.lastDismissedAtMs,
        onDismiss = { controller.dismiss(it) },
        onDismissUpdateVersion = { controller.dismissUpdateVersion(it) },
        onTriggerServerUpdate = onTriggerServerUpdate,
        onDisableTips = {
            controller.setTipsEnabled(false)
            onTipsDisabledNotice()
        },
    )
}

private val FILE_MENTION_PATTERN = Regex("(^|\\s)@[\\w./-]+")

@Composable
private fun rememberCooldownTick(lastDismissedAtMs: Long): Int {
    var cooldownTick by remember(lastDismissedAtMs) { mutableIntStateOf(0) }
    LaunchedEffect(lastDismissedAtMs) {
        if (lastDismissedAtMs > 0L) {
            val remaining = (NUDGE_DISMISS_COOLDOWN_MS - (System.currentTimeMillis() - lastDismissedAtMs))
                .coerceAtLeast(0L)
            if (remaining > 0L) {
                delay(remaining + 50L)
                cooldownTick++
            }
        }
    }
    return cooldownTick
}

private fun resolveEffectiveEvalContext(
    evalContext: NudgeEvaluationContext,
    anchorRegistry: NudgeAnchorRegistry,
    lastDismissedAtMs: Long,
    cooldownTick: Int,
    containerWidthPx: Int,
    containerHeightPx: Int,
): NudgeEvaluationContext {
    val visibleAnchors = evalContext.availableAnchors.filterTo(LinkedHashSet()) { id ->
        anchorRegistry.resolveRect(id, containerWidthPx, containerHeightPx) != null
    }
    val nowMs = if (cooldownTick == 0) {
        evalContext.nowMs
    } else {
        maxOf(
            evalContext.nowMs,
            System.currentTimeMillis(),
            lastDismissedAtMs + NUDGE_DISMISS_COOLDOWN_MS,
        )
    }
    return evalContext.copy(availableAnchors = visibleAnchors, nowMs = nowMs)
}

@Suppress("LongParameterList")
@Composable
internal fun FeatureNudgeCoachMarkHost(
    prefs: NudgePrefsSnapshot,
    evalContext: NudgeEvaluationContext,
    anchorRegistry: NudgeAnchorRegistry,
    lastDismissedAtMs: Long,
    onDismiss: (NudgeId) -> Unit,
    onDisableTips: () -> Unit,
    onDismissUpdateVersion: (String) -> Unit = {},
    onTriggerServerUpdate: (String) -> Unit = {},
) {
    val cooldownTick = rememberCooldownTick(lastDismissedAtMs)
    var containerWidthPx by remember { mutableIntStateOf(0) }
    var containerHeightPx by remember { mutableIntStateOf(0) }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .onSizeChanged { sz ->
                containerWidthPx = sz.width
                containerHeightPx = sz.height
            },
    ) {
        if (containerWidthPx <= 0 || containerHeightPx <= 0) return@Box

        val anchorVersion = anchorRegistry.version
        val effectiveContext = remember(
            evalContext,
            lastDismissedAtMs,
            cooldownTick,
            anchorVersion,
            containerWidthPx,
            containerHeightPx,
        ) {
            resolveEffectiveEvalContext(
                evalContext = evalContext,
                anchorRegistry = anchorRegistry,
                lastDismissedAtMs = lastDismissedAtMs,
                cooldownTick = cooldownTick,
                containerWidthPx = containerWidthPx,
                containerHeightPx = containerHeightPx,
            )
        }
        val activeCoachMark = remember(prefs, effectiveContext, lastDismissedAtMs) {
            FeatureNudgeStore.selectNextActiveCoachMark(prefs, effectiveContext, lastDismissedAtMs)
        } ?: return@Box
        val anchorRect = anchorRegistry.resolveRect(
            activeCoachMark.anchorId,
            containerWidthPx,
            containerHeightPx,
        ) ?: return@Box

        var cardHeightPx by remember { mutableIntStateOf(0) }
        var settled by remember(activeCoachMark.key) { mutableStateOf(false) }

        LaunchedEffect(activeCoachMark.key) {
            delay(350L)
            settled = true
        }
        if (!settled) return@Box

        val density = LocalDensity.current
        val marginPx = with(density) { 12.dp.roundToPx() }
        val gapPx = with(density) { 10.dp.roundToPx() }
        val maxCardWidthPx = with(density) { 300.dp.roundToPx() }
        val estCardHeightPx = if (cardHeightPx > 0) cardHeightPx else with(density) { 136.dp.roundToPx() }

        val topInsetPx = WindowInsets.safeDrawing.getTop(density)
        val bottomInsetPx = WindowInsets.safeDrawing.getBottom(density)
        val primaryColor = MaterialTheme.colorScheme.primary
        val placement = computeNudgePlacement(
            anchorRect = anchorRect,
            containerWidthPx = containerWidthPx,
            containerHeightPx = containerHeightPx,
            maxCardWidthPx = maxCardWidthPx,
            estCardHeightPx = estCardHeightPx,
            marginPx = marginPx,
            gapPx = gapPx,
            topInsetPx = topInsetPx,
            bottomInsetPx = bottomInsetPx,
        )

        // Non-blocking subtle spotlight ring around the live anchor bounds.
        Canvas(modifier = Modifier.fillMaxSize()) {
            val pad = 4.dp.toPx()
            val radius = 12.dp.toPx()
            drawRoundRect(
                color = primaryColor.copy(alpha = 0.55f),
                topLeft = Offset(anchorRect.left - pad, anchorRect.top - pad),
                size = Size(anchorRect.width + pad * 2, anchorRect.height + pad * 2),
                cornerRadius = CornerRadius(radius, radius),
                style = Stroke(width = 2.dp.toPx()),
            )
        }

        val dismissActive: () -> Unit = {
            when (activeCoachMark) {
                is ActiveCoachMark.FeatureTip -> onDismiss(activeCoachMark.spec.id)
                is ActiveCoachMark.ServerUpdate -> onDismissUpdateVersion(activeCoachMark.info.latestVersion)
            }
        }
        val primaryAction: () -> Unit = {
            when (activeCoachMark) {
                is ActiveCoachMark.FeatureTip -> onDismiss(activeCoachMark.spec.id)
                is ActiveCoachMark.ServerUpdate -> onTriggerServerUpdate(activeCoachMark.info.latestVersion)
            }
        }
        val secondaryAction: () -> Unit = {
            when (activeCoachMark) {
                is ActiveCoachMark.FeatureTip -> onDisableTips()
                is ActiveCoachMark.ServerUpdate -> onDismissUpdateVersion(activeCoachMark.info.latestVersion)
            }
        }

        FeatureNudgeTooltipCard(
            coachMark = activeCoachMark,
            placement = placement,
            onCardHeightMeasured = { cardHeightPx = it },
            onDismiss = dismissActive,
            onPrimaryAction = primaryAction,
            onSecondaryAction = secondaryAction,
        )
    }
}
