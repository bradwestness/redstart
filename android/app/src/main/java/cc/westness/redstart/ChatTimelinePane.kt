package cc.westness.redstart

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.lazy.rememberLazyListState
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
    val listState = rememberLazyListState()
    var isPinnedToBottom by remember(state.sessionId, state.sessionRenderRevision) { mutableStateOf(true) }
    val isAtBottom by remember { derivedStateOf { listState.isScrolledToBottom() } }
    val currentIsGenerating = rememberUpdatedState(state.isGenerating)
    val currentIsAtBottom = rememberUpdatedState(isAtBottom)
    val expansionState = remember(state.sessionId) {
        TimelineExpansionState(
            onUserExpand = {
                if (currentIsGenerating.value || !currentIsAtBottom.value) {
                    isPinnedToBottom = false
                }
            },
        )
    }

    var windowStartIndex by remember(state.sessionId, state.sessionRenderRevision) {
        mutableIntStateOf((state.items.size - 40).coerceAtLeast(0))
    }
    val clampedStart = windowStartIndex.coerceIn(0, state.items.size)
    val hiddenCount = clampedStart
    val visibleItems = remember(state.items, clampedStart) {
        if (clampedStart > 0) state.items.subList(clampedStart, state.items.size) else state.items
    }
    val lastUserIdx = remember(visibleItems) {
        visibleItems.indexOfLast { it is TimelineItem.Chat && it.sender == "You" }
    }
    val displayEntries = remember(visibleItems, state.isGenerating, lastUserIdx) {
        groupTimelineItems(visibleItems, state.isGenerating, lastUserIdx)
    }
    val totalRowCount = displayEntries.size + (if (hiddenCount > 0) 1 else 0)
    var unseenUpdates by remember(state.sessionRenderRevision) { mutableIntStateOf(0) }
    TimelineAutoScrollEffects(
        state = state,
        listState = listState,
        visibleItems = visibleItems,
        displayEntriesCount = displayEntries.size,
        lastUserIdx = lastUserIdx,
        totalRowCount = totalRowCount,
        isAtBottom = isAtBottom,
        isPinnedToBottom = isPinnedToBottom,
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
                visibleItems = visibleItems,
                lastUserIdx = lastUserIdx,
                hiddenCount = hiddenCount,
                onLoadEarlier = { windowStartIndex = (clampedStart - 40).coerceAtLeast(0) },
            )
        }
        JumpToLatestPill(
            visible = (!isPinnedToBottom || !isAtBottom) && totalRowCount > 0,
            unseenUpdates = unseenUpdates,
            onClick = {
                isPinnedToBottom = true
                unseenUpdates = 0
                scope.launch {
                    if (totalRowCount > 0) {
                        listState.animateScrollToItem(totalRowCount - 1, Int.MAX_VALUE)
                    }
                }
            },
            modifier = Modifier.align(Alignment.BottomCenter).padding(bottom = 10.dp),
        )
    }
}

@Composable
private fun TimelineAutoScrollEffects(
    state: RedstartUiState,
    listState: LazyListState,
    visibleItems: List<TimelineItem>,
    displayEntriesCount: Int,
    lastUserIdx: Int,
    totalRowCount: Int,
    isAtBottom: Boolean,
    isPinnedToBottom: Boolean,
    onPinnedChange: (Boolean) -> Unit,
    onResetUnseen: () -> Unit,
    onAddUnseen: (Int) -> Unit,
) {
    var prevItemCount by remember(state.sessionRenderRevision) { mutableIntStateOf(state.items.size) }
    var prevLastUserId by remember(state.sessionRenderRevision) {
        mutableStateOf(visibleItems.getOrNull(lastUserIdx)?.id)
    }
    var wasUserScrolling by remember(state.sessionId) { mutableStateOf(false) }

    LaunchedEffect(listState.isScrollInProgress, isAtBottom) {
        if (listState.isScrollInProgress) {
            wasUserScrolling = true
            onPinnedChange(isAtBottom)
            if (isAtBottom) onResetUnseen()
        } else if (wasUserScrolling) {
            wasUserScrolling = false
            onPinnedChange(isAtBottom)
            if (isAtBottom) onResetUnseen()
        }
    }
    LaunchedEffect(state.sessionRenderRevision) {
        onPinnedChange(true)
        onResetUnseen()
        prevItemCount = state.items.size
        prevLastUserId = visibleItems.getOrNull(lastUserIdx)?.id
        if (totalRowCount > 0) listState.scrollToItem(totalRowCount - 1, Int.MAX_VALUE)
    }
    val lastItemTail = timelineItemTailSignature(visibleItems.lastOrNull())
    val currentLastUserId = visibleItems.getOrNull(lastUserIdx)?.id
    LaunchedEffect(displayEntriesCount, state.items.size, lastItemTail, state.isGenerating, currentLastUserId) {
        if (currentLastUserId != null && currentLastUserId != prevLastUserId) {
            prevLastUserId = currentLastUserId
            onPinnedChange(true)
            onResetUnseen()
        }
        if (state.items.size > prevItemCount && (!isPinnedToBottom || !isAtBottom)) {
            onAddUnseen(state.items.size - prevItemCount)
        }
        prevItemCount = state.items.size
        if (totalRowCount > 0 && isPinnedToBottom && !listState.isScrollInProgress) {
            listState.scrollToItem(totalRowCount - 1, Int.MAX_VALUE)
        }
    }
}

private fun LazyListState.isScrolledToBottom(): Boolean {
    val info = layoutInfo
    val total = info.totalItemsCount
    if (total <= 0 || !canScrollForward) return true
    val lastVisible = info.visibleItemsInfo.lastOrNull() ?: return true
    if (lastVisible.index < total - 1) return false
    return (lastVisible.offset + lastVisible.size) <= info.viewportEndOffset + 96
}

private fun timelineItemTailSignature(last: TimelineItem?): Int = when (last) {
    is TimelineItem.Chat -> last.body.length + last.thought.length
    is TimelineItem.Tool -> (last.detail?.length ?: 0) + last.status.length
    is TimelineItem.Subagent -> (last.summary?.length ?: 0) + last.toolCount * 31 + last.status.hashCode()
    is TimelineItem.Elicitation -> (last.resolvedLabel?.length ?: 0) + last.fields.size
    is TimelineItem.Permission -> last.resolvedLabel?.length ?: 0
    is TimelineItem.SystemDivider -> last.label.length
    is TimelineItem.SharedMedia -> last.path.length + last.label.length
    null -> 0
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

@Composable
private fun TimelineEntriesList(
    state: RedstartUiState,
    vm: RedstartViewModel,
    listState: LazyListState,
    expansionState: TimelineExpansionState,
    displayEntries: List<TimelineDisplayEntry>,
    visibleItems: List<TimelineItem>,
    lastUserIdx: Int,
    hiddenCount: Int,
    onLoadEarlier: () -> Unit,
) {
    val seenEntryKeys = remember(state.sessionRenderRevision) {
        displayEntries.map { it.stableKey }.toMutableSet()
    }
    val lastVisibleId = visibleItems.lastOrNull()?.id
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
                                loadMedia = loadMedia,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun TimelineEntryRow(
    entry: TimelineDisplayEntry,
    state: RedstartUiState,
    vm: RedstartViewModel,
    lastUserIdx: Int,
    lastVisibleId: String?,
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
