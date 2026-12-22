package cc.westness.redstart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.redstart_core.SessionInfo

class SessionMenuAndTimelineWindowTest {
    @Test
    fun groupedDisplayWindowShowsFullToolHeavySessionWithoutLoadEarlierClicks() {
        val items = buildList {
            for (turn in 1..4) {
                add(TimelineItem.Chat(id = "u-$turn", sender = "You", body = "User turn $turn"))
                for (tool in 1..35) {
                    add(
                        TimelineItem.Tool(
                            id = "t-$turn-$tool",
                            toolCallId = "tc-$turn-$tool",
                            title = "Read file $tool",
                            kind = "read",
                            status = "completed",
                            detail = "ok",
                        ),
                    )
                }
                add(TimelineItem.Chat(id = "a-$turn", sender = "Agent", body = "Reply $turn"))
            }
        }
        assertEquals(148, items.size)

        val lastUserIdx = items.indexOfLast { it is TimelineItem.Chat && it.sender == "You" }
        val grouped = groupTimelineItems(items, isGenerating = false, lastUserIdx = lastUserIdx)
        assertEquals(12, grouped.size)

        val initialStart = initialDisplayEntryStartIndex(grouped.size)
        val windowed = sliceDisplayEntriesWindow(grouped, initialStart)
        assertEquals(0, windowed.hiddenEntryCount)
        assertEquals(12, windowed.visibleEntries.size)
    }

    @Test
    fun groupedDisplayWindowCapsHugeSessionsAt80DisplayEntriesAndStepsCleanly() {
        val items = buildList {
            for (i in 1..60) {
                add(TimelineItem.Chat(id = "u-$i", sender = "You", body = "Prompt $i"))
                add(TimelineItem.Chat(id = "a-$i", sender = "Agent", body = "Answer $i"))
            }
        }
        val lastUserIdx = items.indexOfLast { it.sender == "You" }
        val grouped = groupTimelineItems(items, isGenerating = false, lastUserIdx = lastUserIdx)
        assertEquals(120, grouped.size)

        val initial = sliceDisplayEntriesWindow(grouped, initialDisplayEntryStartIndex(grouped.size))
        assertEquals(40, initial.hiddenEntryCount)
        assertEquals(INITIAL_DISPLAY_ENTRY_WINDOW, initial.visibleEntries.size)

        val afterOneTap = sliceDisplayEntriesWindow(
            grouped,
            (initial.windowStartIndex - LOAD_EARLIER_DISPLAY_STEP).coerceAtLeast(0),
        )
        assertEquals(0, afterOneTap.hiddenEntryCount)
        assertEquals(120, afterOneTap.visibleEntries.size)
    }

    @Test
    fun freshSessionSurfacesImmediatelyInUnifiedLiveDrawerEvenWhenServerCatalogOmitsIt() {
        val baseState = RedstartUiState(
            url = "wss://host.ts.net/acp/claude",
            activeHostId = "host-1",
            hostName = "workstation",
            activeAgentId = "claude",
            availableAgents = listOf(
                ServerAgentInfo(id = "claude", label = "Claude Code", command = "claude", running = true, wsPath = "/acp/claude"),
            ),
            isConnected = true,
            cwd = "/repo/redstart",
            sessions = listOf(SessionInfo(id = "s-old", title = "Older", cwd = "/repo/redstart")),
        )

        val mergedList = mergeSessionsPreservingActive(baseState.sessions, baseState.sessions, "s-new-1", "/repo/redstart")
        val freshState = SessionHistoryReconciler.resetForFreshSession(baseState, "s-new-1", "/repo/redstart", mergedList)
        assertEquals("live_local", freshState.sessionCatalogMeta["s-new-1"]?.liveState)
        assertTrue((freshState.sessionCatalogMeta["s-new-1"]?.updatedAt ?: 0L) > 0L)

        // Server catalog returns without the unsent session: applyCatalogToState must preserve live_local.
        val serverCatalog = SessionCatalogUi(
            agentId = "claude",
            sessions = listOf(SessionInfo(id = "s-old", title = "Older", cwd = "/repo/redstart")),
            pinnedIds = emptySet(),
            archivedIds = emptySet(),
            activeTurns = emptyMap(),
            sessionMeta = mapOf("s-old" to SessionCatalogMetaUi(updatedAt = 1_700_000_000L, liveState = null)),
        )
        val afterCatalog = SessionHostApi.applyCatalogToState(
            freshState,
            serverCatalog,
            mergeSessionsPreservingActive(serverCatalog.sessions, freshState.sessions, freshState.sessionId, freshState.cwd),
        )
        assertEquals("live_local", afterCatalog.sessionCatalogMeta["s-new-1"]?.liveState)

        // Unified snapshot omits s-new-1: buildUnifiedDrawerSessions must overlay it into the default LIVE tab.
        val snap = FleetSessionsSnapshotUi(
            selfHostId = "host-1",
            selfHostName = "workstation",
            hasMultipleHosts = false,
            hosts = listOf(FleetSessionHostUi("host-1", "workstation", isSelf = true, reachable = true)),
            agents = listOf(FleetSessionAgentUi("claude", "Claude Code")),
            sessions = listOf(
                UnifiedSessionUi(
                    hostId = "host-1",
                    hostName = "workstation",
                    hostWebUrl = "",
                    hostWsUrl = "wss://host.ts.net/acp/claude",
                    isSelf = true,
                    agentId = "claude",
                    agentLabel = "Claude Code",
                    sessionId = "s-old",
                    title = "Older",
                    cwd = "/repo/redstart",
                    updatedAt = 1_700_000_000L,
                    pinned = false,
                    archived = false,
                    activeTurnLabel = null,
                    liveState = null,
                ),
            ),
        )

        val recentRows = buildUnifiedDrawerSessions(afterCatalog, snap, UnifiedFilterState(tab = UnifiedFilterTab.RECENT))
        assertEquals(listOf("s-new-1", "s-old"), recentRows.map { it.sessionId })
        assertTrue("Expected s-new-1 live in Recent drawer rows: $recentRows", recentRows.first().isLive)
        assertFalse("Expected s-old non-live in Recent drawer rows: $recentRows", recentRows.last().isLive)

        val allRows = buildUnifiedDrawerSessions(afterCatalog, snap, UnifiedFilterState(tab = UnifiedFilterTab.ALL))
        assertEquals(listOf("s-new-1", "s-old"), allRows.map { it.sessionId })
    }

    @Test
    fun buildUnifiedDrawerSessionsOverlaysFresherLocalUpdatedAtBeforeSnapshotRefresh() {
        val snap = FleetSessionsSnapshotUi(
            selfHostId = "host-1",
            selfHostName = "workstation",
            hasMultipleHosts = false,
            hosts = listOf(FleetSessionHostUi("host-1", "workstation", isSelf = true, reachable = true)),
            agents = listOf(FleetSessionAgentUi("claude", "Claude Code")),
            sessions = listOf(
                UnifiedSessionUi(
                    hostId = "host-1",
                    hostName = "workstation",
                    hostWebUrl = "",
                    hostWsUrl = "wss://host.ts.net/acp/claude",
                    isSelf = true,
                    agentId = "claude",
                    agentLabel = "Claude Code",
                    sessionId = "s-top-stale",
                    title = "Previously Top",
                    cwd = "/repo/redstart",
                    updatedAt = 1_700_000_200L,
                    pinned = false,
                    archived = false,
                    activeTurnLabel = null,
                    liveState = "live_local",
                ),
                UnifiedSessionUi(
                    hostId = "host-1",
                    hostName = "workstation",
                    hostWebUrl = "",
                    hostWsUrl = "wss://host.ts.net/acp/claude",
                    isSelf = true,
                    agentId = "claude",
                    agentLabel = "Claude Code",
                    sessionId = "s-active-now",
                    title = "Active Session",
                    cwd = "/repo/redstart",
                    updatedAt = 1_700_000_100L,
                    pinned = false,
                    archived = false,
                    activeTurnLabel = null,
                    liveState = "live_local",
                ),
            ),
        )
        val state = RedstartUiState(
            isConnected = true,
            activeHostId = "host-1",
            hostName = "workstation",
            activeAgentId = "claude",
            sessionId = "s-active-now",
            sessionCatalogMeta = mapOf(
                "s-active-now" to SessionCatalogMetaUi(
                    updatedAt = 1_700_000_500L,
                    liveState = "live_local",
                ),
            ),
        )

        val rows = buildUnifiedDrawerSessions(state, snap, UnifiedFilterState(tab = UnifiedFilterTab.RECENT))
        assertEquals(listOf("s-active-now", "s-top-stale"), rows.map { it.sessionId })
    }

    @Test
    fun bottomOverflowAccountsForAfterContentPadding() {
        // When last item bottom sits at viewportEndOffset (stopping afterContentPadding short of true bottom),
        // remaining scroll must equal afterContentPadding (> 0), not 0.
        assertEquals(
            36,
            computeBottomOverflowPx(
                lastVisibleIndex = 4,
                lastVisibleEndOffset = 800,
                totalItemsCount = 5,
                viewportEndOffset = 800,
                afterContentPadding = 36,
            ),
        )
        // True bottom: last item bottom sits at viewportEndOffset - afterContentPadding.
        assertEquals(
            0,
            computeBottomOverflowPx(
                lastVisibleIndex = 4,
                lastVisibleEndOffset = 764,
                totalItemsCount = 5,
                viewportEndOffset = 800,
                afterContentPadding = 36,
            ),
        )
        // Last item not yet visible -> Int.MAX_VALUE overflow.
        assertEquals(
            Int.MAX_VALUE,
            computeBottomOverflowPx(
                lastVisibleIndex = 3,
                lastVisibleEndOffset = 700,
                totalItemsCount = 5,
                viewportEndOffset = 800,
                afterContentPadding = 36,
            ),
        )
    }
}
