package cc.westness.redstart

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.collectIsDraggedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowDownward
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.LocalRedstartTokens
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

@Composable
internal fun ChatTimelinePane(
    state: RedstartUiState,
    vm: RedstartViewModel,
    scope: CoroutineScope,
    modifier: Modifier = Modifier,
) {
    val fullLastUserIdx = remember(state.items) {
        state.items.indexOfLast { it is TimelineItem.Chat && it.sender == "You" }
    }
    val allDisplayEntries = remember(state.items, state.isGenerating, fullLastUserIdx) {
        groupTimelineItems(state.items, state.isGenerating, fullLastUserIdx)
    }
    var windowStartIndex by remember(state.sessionId, state.sessionRenderRevision) {
        mutableIntStateOf(initialDisplayEntryStartIndex(allDisplayEntries.size))
    }
    val windowed = remember(allDisplayEntries, windowStartIndex) {
        sliceDisplayEntriesWindow(allDisplayEntries, windowStartIndex)
    }
    val displayEntries = windowed.visibleEntries
    val hiddenCount = windowed.hiddenEntryCount
    val totalRowCount = displayEntries.size + (if (hiddenCount > 0) 1 else 0)

    val listState = remember(state.sessionId, state.sessionRenderRevision) {
        LazyListState(firstVisibleItemIndex = (totalRowCount - 1).coerceAtLeast(0))
    }
    var isPinnedToBottom by remember(state.sessionId, state.sessionRenderRevision) { mutableStateOf(true) }
    var programmaticScrollDepth by remember(state.sessionId, state.sessionRenderRevision) { mutableIntStateOf(0) }
    var pendingAnchor by remember(state.sessionId, state.sessionRenderRevision) {
        mutableStateOf<LoadEarlierAnchor?>(null)
    }
    val isAtBottom by remember(listState) { derivedStateOf { listState.isScrolledToBottom() } }
    val isUserDragging by listState.interactionSource.collectIsDraggedAsState()
    val currentOnUserExpand = rememberUpdatedState {
        if (state.isGenerating || !isAtBottom) {
            isPinnedToBottom = false
        }
    }
    val expansionState = remember(state.sessionId) {
        TimelineExpansionState(
            onUserExpand = { currentOnUserExpand.value() },
        )
    }
    var unseenUpdates by remember(state.sessionRenderRevision) { mutableIntStateOf(0) }

    val adjustDepth: (Int) -> Unit = { delta ->
        programmaticScrollDepth = (programmaticScrollDepth + delta).coerceAtLeast(0)
    }
    RestoreLoadEarlierAnchorEffect(
        windowStartIndex = windowed.windowStartIndex,
        displayEntries = displayEntries,
        hiddenCount = hiddenCount,
        pendingAnchor = pendingAnchor,
        listState = listState,
        onConsumeAnchor = { pendingAnchor = null },
        onProgrammaticDepthDelta = adjustDepth,
    )
    TimelineAutoScrollEffects(
        state = state,
        listState = listState,
        allItems = state.items,
        displayEntriesCount = displayEntries.size,
        lastUserIdx = fullLastUserIdx,
        totalRowCount = totalRowCount,
        isAtBottom = isAtBottom,
        isPinnedToBottom = isPinnedToBottom,
        isUserDragging = isUserDragging,
        programmaticScrollDepth = programmaticScrollDepth,
        onProgrammaticDepthDelta = adjustDepth,
        onPinnedChange = { isPinnedToBottom = it },
        onResetUnseen = { unseenUpdates = 0 },
        onAddUnseen = { delta -> unseenUpdates += delta },
    )

    Box(modifier = modifier.fillMaxWidth()) {
        when {
            state.items.isEmpty() && state.isLoadingSession -> ConversationLoadingShimmer()
            state.items.isEmpty() && state.isConnected -> ConnectedEmptyConversation(state.hostName, state.cwd)
            else -> TimelineEntriesList(
                state = state,
                vm = vm,
                listState = listState,
                expansionState = expansionState,
                displayEntries = displayEntries,
                allItems = state.items,
                lastUserIdx = fullLastUserIdx,
                hiddenCount = hiddenCount,
                onLoadEarlier = {
                    isPinnedToBottom = false
                    pendingAnchor = captureLoadEarlierAnchor(listState)
                    windowStartIndex = (windowed.windowStartIndex - LOAD_EARLIER_DISPLAY_STEP).coerceAtLeast(0)
                },
            )
        }
        JumpToLatestPill(
            visible = (!isPinnedToBottom || !isAtBottom) && totalRowCount > 0,
            unseenUpdates = unseenUpdates,
            onClick = {
                isPinnedToBottom = true
                unseenUpdates = 0
                scope.launch { scrollTimelineToAbsoluteBottom(listState, totalRowCount, animate = true, adjustDepth) }
            },
            modifier = Modifier.align(Alignment.BottomCenter).padding(bottom = 10.dp),
        )
    }
}

@Suppress("LongParameterList")
@Composable
private fun TimelineAutoScrollEffects(
    state: RedstartUiState,
    listState: LazyListState,
    allItems: List<TimelineItem>,
    displayEntriesCount: Int,
    lastUserIdx: Int,
    totalRowCount: Int,
    isAtBottom: Boolean,
    isPinnedToBottom: Boolean,
    isUserDragging: Boolean,
    programmaticScrollDepth: Int,
    onProgrammaticDepthDelta: (Int) -> Unit,
    onPinnedChange: (Boolean) -> Unit,
    onResetUnseen: () -> Unit,
    onAddUnseen: (Int) -> Unit,
) {
    var prevItemCount by remember(state.sessionRenderRevision) { mutableIntStateOf(allItems.size) }
    var prevLastUserId by remember(state.sessionRenderRevision) {
        mutableStateOf(allItems.getOrNull(lastUserIdx)?.id)
    }
    TimelineUserScrollEffect(
        sessionKey = state.sessionId to state.sessionRenderRevision,
        listState = listState,
        isUserDragging = isUserDragging,
        isAtBottom = isAtBottom,
        programmaticScrollDepth = programmaticScrollDepth,
        onPinnedChange = onPinnedChange,
        onResetUnseen = onResetUnseen,
    )
    TimelineLayoutPinEffect(
        listState = listState,
        isPinnedToBottom = isPinnedToBottom,
        isUserDragging = isUserDragging,
        totalRowCount = totalRowCount,
        onProgrammaticDepthDelta = onProgrammaticDepthDelta,
        isStreaming = state.isGenerating,
    )
    LaunchedEffect(listState, state.sessionRenderRevision) {
        onPinnedChange(true)
        onResetUnseen()
        prevItemCount = allItems.size
        prevLastUserId = allItems.getOrNull(lastUserIdx)?.id
        scrollTimelineToAbsoluteBottom(listState, totalRowCount, animate = false, onProgrammaticDepthDelta)
    }
    val lastItemTail = timelineItemTailSignature(allItems.lastOrNull())
    val currentLastUserId = allItems.getOrNull(lastUserIdx)?.id
    LaunchedEffect(displayEntriesCount, allItems.size, lastItemTail, state.isGenerating, currentLastUserId) {
        val userSentNewPrompt = currentLastUserId != null && currentLastUserId != prevLastUserId
        if (userSentNewPrompt) {
            prevLastUserId = currentLastUserId
            onPinnedChange(true)
            onResetUnseen()
        }
        val itemsAdded = allItems.size > prevItemCount
        if (itemsAdded && (!isPinnedToBottom || !isAtBottom)) {
            onAddUnseen(allItems.size - prevItemCount)
        }
        prevItemCount = allItems.size
        val deferToSmoothDamper = state.isGenerating &&
            !userSentNewPrompt &&
            !itemsAdded &&
            listState.shouldSmoothFollowStreamingBottom()
        if (isPinnedToBottom && !isUserDragging && !listState.isScrollInProgress && !deferToSmoothDamper) {
            scrollTimelineToAbsoluteBottom(listState, totalRowCount, animate = false, onProgrammaticDepthDelta)
        }
    }
}

@Composable
private fun ConnectedEmptyConversation(hostName: String, cwd: String) {
    Column(
        modifier = Modifier.fillMaxSize().padding(24.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(text = "Connected to $hostName", style = MaterialTheme.typography.titleMedium)
        Text(
            text = cwd,
            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(top = 4.dp),
        )
        Text(
            text = "Hold the mic button to talk, or type below.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(top = 12.dp),
        )
    }
}

@Suppress("LongParameterList")
@Composable
private fun TimelineEntriesList(
    state: RedstartUiState,
    vm: RedstartViewModel,
    listState: LazyListState,
    expansionState: TimelineExpansionState,
    displayEntries: List<TimelineDisplayEntry>,
    allItems: List<TimelineItem>,
    lastUserIdx: Int,
    hiddenCount: Int,
    onLoadEarlier: () -> Unit,
) {
    val seenEntryKeys = remember(state.sessionRenderRevision) {
        displayEntries.map { it.stableKey }.toMutableSet()
    }
    remember(state.sessionRenderRevision, state.snapshotSeedRevision) {
        seenEntryKeys.addAll(displayEntries.map { it.stableKey })
        state.snapshotSeedRevision
    }
    val lastVisibleId = allItems.lastOrNull()?.id
    val loadMedia: suspend (String, String) -> ByteArray? = { mediaCwd, mediaPath ->
        WorkspaceClient.fetchRawMedia(state.url, state.token?.ifBlank { null }, mediaCwd, mediaPath)
    }
    CompositionLocalProvider(LocalTimelineExpansionState provides expansionState) {
        LazyColumn(
            state = listState,
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(top = 6.dp, bottom = 12.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp, Alignment.Bottom),
        ) {
            if (hiddenCount > 0) {
                item(key = "load_earlier") {
                    Box(modifier = Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                        TextButton(onClick = onLoadEarlier) {
                            Text("Load earlier ($hiddenCount hidden)")
                        }
                    }
                }
            }
            items(displayEntries.size, key = { idx -> displayEntries[idx].stableKey }) { dIdx ->
                val entry = displayEntries[dIdx]
                val isFreshLiveEntry = remember(entry.stableKey, state.sessionRenderRevision) {
                    !state.isLoadingSession && seenEntryKeys.add(entry.stableKey)
                }
                val tokens = LocalRedstartTokens.current
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .animateItem(
                            fadeInSpec = if (state.isLoadingSession) null else RedstartMotion.itemFadeInSpec(),
                            placementSpec = RedstartMotion.itemPlacementSpec(),
                            fadeOutSpec = RedstartMotion.itemFadeOutSpec(),
                        ),
                    contentAlignment = Alignment.TopCenter,
                ) {
                    Box(modifier = Modifier.widthIn(max = tokens.readingMaxWidth).fillMaxWidth()) {
                        TimelineItemReveal(animateEntrance = isFreshLiveEntry) {
                            TimelineEntryRow(
                                entry = entry,
                                state = state,
                                vm = vm,
                                lastUserIdx = lastUserIdx,
                                lastVisibleId = lastVisibleId,
                                snapInitial = !isFreshLiveEntry,
                                loadMedia = loadMedia,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Suppress("LongParameterList")
@Composable
private fun TimelineEntryRow(
    entry: TimelineDisplayEntry,
    state: RedstartUiState,
    vm: RedstartViewModel,
    lastUserIdx: Int,
    lastVisibleId: String?,
    snapInitial: Boolean,
    loadMedia: suspend (String, String) -> ByteArray?,
) {
    when (entry) {
        is TimelineDisplayEntry.ActivityGroup -> ToolGroupCard(
            group = entry,
            sessionCwd = state.cwd,
            lastUserIdx = lastUserIdx,
            isAgentGenerating = state.isGenerating,
            onAnswerQuestion = { answer -> vm.sendPrompt(answer) },
            loadMediaBytes = loadMedia,
        )
        is TimelineDisplayEntry.Single -> {
            val idx = entry.entry.index
            when (val item = entry.entry.item) {
                is TimelineItem.Chat -> ChatMessageCard(
                    item = item,
                    isLive = state.isGenerating && item.id == lastVisibleId,
                    snapInitial = snapInitial,
                    isSpeakingThis = state.isSpeaking && state.speakingItemId == item.id,
                    onToggleSpeak = if (item.sender == "Agent" && item.body.isNotBlank()) {
                        { vm.toggleSpeakTurn(item.id, item.body) }
                    } else {
                        null
                    },
                )
                is TimelineItem.Tool -> ToolCallCard(
                    item = item,
                    sessionCwd = state.cwd,
                    hasSubsequentUserMessage = idx < lastUserIdx || ElicitationReplyHelper.hasPendingElicitation(state.items),
                    isAgentGenerating = state.isGenerating,
                    onAnswerQuestion = { answer -> vm.sendPrompt(answer) },
                    loadMediaBytes = loadMedia,
                )
                is TimelineItem.Permission -> PermissionRequestCard(
                    item = item,
                    onRespond = { reqId, opt, answers -> vm.respondToPermission(reqId, opt, answers) },
                )
                is TimelineItem.Elicitation -> ElicitationRequestCard(
                    item = item,
                    onRespond = { reqIdJson, action, contentJson ->
                        vm.respondToElicitation(reqIdJson, action, contentJson)
                    },
                )
                is TimelineItem.SystemDivider -> SystemDividerRow(label = item.label)
                is TimelineItem.Subagent -> SubagentActivityCard(item = item)
                is TimelineItem.SharedMedia -> SharedMediaTimelineCard(item = item)
            }
        }
    }
}

@Composable
private fun SharedMediaTimelineCard(item: TimelineItem.SharedMedia) {
    val target = remember(item.path, item.cwd) { resolveWorkspaceMediaFile(item.path, item.cwd) } ?: return
    val mediaCtx = LocalWorkspaceMediaContext.current ?: return
    MarkdownWorkspaceMediaCard(
        alt = item.label,
        target = target,
        mediaCtx = mediaCtx.copy(cwd = item.cwd),
    )
}

@Composable
private fun JumpToLatestPill(
    visible: Boolean,
    unseenUpdates: Int,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    AnimatedVisibility(
        visible = visible,
        enter = RedstartMotion.pillEnter(),
        exit = RedstartMotion.pillExit(),
        modifier = modifier,
    ) {
        Surface(
            shape = RoundedCornerShape(999.dp),
            color = MaterialTheme.colorScheme.surface,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.6f)),
            shadowElevation = 6.dp,
            modifier = Modifier.clip(RoundedCornerShape(999.dp)).clickable(onClick = onClick),
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 14.dp, vertical = 7.dp),
                horizontalArrangement = Arrangement.spacedBy(5.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Default.ArrowDownward,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(14.dp),
                )
                Text(
                    text = if (unseenUpdates > 0) {
                        "View latest ${if (unseenUpdates == 1) "update" else "$unseenUpdates updates"}"
                    } else {
                        "Jump to latest"
                    },
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                )
            }
        }
    }
}
