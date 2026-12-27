package cc.westness.redstart

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.test.assertIsFocused
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsNotFocused
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import cc.westness.redstart.ui.theme.RedstartTheme
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class KeyboardDismissModifierTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun shouldDismissKeyboardForPointerDownRespectsFocusAndComposerBounds() {
        val composerRect = Rect(left = 0f, top = 600f, right = 400f, bottom = 720f)
        assertTrue(
            shouldDismissKeyboardForPointerDown(
                composerFocused = true,
                pointerInRoot = Offset(120f, 300f),
                composerBoundsInRoot = composerRect,
            ),
        )
        assertFalse(
            shouldDismissKeyboardForPointerDown(
                composerFocused = true,
                pointerInRoot = Offset(120f, 650f),
                composerBoundsInRoot = composerRect,
            ),
        )
        assertFalse(
            shouldDismissKeyboardForPointerDown(
                composerFocused = false,
                pointerInRoot = Offset(120f, 300f),
                composerBoundsInRoot = composerRect,
            ),
        )
        assertTrue(
            shouldDismissKeyboardForPointerDown(
                composerFocused = true,
                pointerInRoot = Offset(120f, 300f),
                composerBoundsInRoot = null,
            ),
        )
    }

    @Test
    fun outsideTapDismissesComposerKeyboardWithoutConsumingClickAndPreservesOtherInputs() {
        var outsideClicks = 0
        var insideClicks = 0
        var hasOverlay by mutableStateOf(false)
        var composerText by mutableStateOf("")
        var elicitationText by mutableStateOf("")

        composeRule.setContent {
            RedstartTheme {
                val dismissState = rememberComposerKeyboardDismissState(hasAnyOverlay = hasOverlay)
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .dismissKeyboardOnOutsidePointer(dismissState),
                ) {
                    Button(
                        onClick = { outsideClicks++ },
                        modifier = Modifier.testTag("outside_btn"),
                    ) {
                        Text("Timeline action")
                    }
                    TextField(
                        value = elicitationText,
                        onValueChange = { elicitationText = it },
                        modifier = Modifier.testTag("elicitation_input"),
                    )
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .trackComposerKeyboardBounds(dismissState),
                    ) {
                        Button(
                            onClick = { insideClicks++ },
                            modifier = Modifier.testTag("inside_btn"),
                        ) {
                            Text("Composer action")
                        }
                        TextField(
                            value = composerText,
                            onValueChange = { composerText = it },
                            modifier = Modifier
                                .testTag("composer_input")
                                .onFocusChanged { dismissState.isComposerFocused = it.hasFocus },
                        )
                    }
                }
            }
        }

        // Focus composer and tap inside composer bounds -> focus stays in composer.
        composeRule.onNodeWithTag("composer_input").performClick()
        composeRule.onNodeWithTag("composer_input").assertIsFocused()
        composeRule.onNodeWithTag("inside_btn").performClick()
        assertEquals(1, insideClicks)
        composeRule.onNodeWithTag("composer_input").assertIsFocused()

        // Tap outside composer -> clears composer focus AND still fires the outside click.
        composeRule.onNodeWithTag("outside_btn").performClick()
        assertEquals(1, outsideClicks)
        composeRule.onNodeWithTag("composer_input").assertIsNotFocused()

        // Opening an overlay/sheet while composer is focused clears composer focus too.
        composeRule.onNodeWithTag("composer_input").performClick()
        composeRule.onNodeWithTag("composer_input").assertIsFocused()
        composeRule.runOnIdle { hasOverlay = true }
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("composer_input").assertIsNotFocused()
        composeRule.runOnIdle { hasOverlay = false }
        composeRule.waitForIdle()

        // Moving focus DIRECTLY from composer to an outside elicitation input preserves elicitation focus without bounce.
        composeRule.onNodeWithTag("composer_input").performClick()
        composeRule.onNodeWithTag("composer_input").assertIsFocused()
        composeRule.onNodeWithTag("elicitation_input").performClick()
        composeRule.onNodeWithTag("elicitation_input").assertIsFocused()
        composeRule.onNodeWithTag("composer_input").assertIsNotFocused()
        composeRule.onNodeWithTag("elicitation_input").performClick()
        composeRule.onNodeWithTag("elicitation_input").assertIsFocused()
    }

    @Test
    fun collapsedDrawerSearchIsDisabledAndLiveTabHidesCachedRemoteHits() {
        var drawerOpen by mutableStateOf(false)
        var query by mutableStateOf("")
        var filters by mutableStateOf(UnifiedFilterState(tab = UnifiedFilterTab.PINNED))
        val uuid = "3ab8c54b-d008-48d4-8867-111122223333"
        val fleet = FleetUiState(
            searchQuery = "let's check",
            searchResultsQuery = "let's check",
            searchHits = listOf(
                FleetSearchHitUi(
                    hostId = "bazzite",
                    hostName = "bazzite",
                    hostWebUrl = "https://bazzite.ts.net",
                    hostWsUrl = "wss://bazzite.ts.net/ws",
                    isSelf = false,
                    sessionId = uuid,
                    sessionTitle = null,
                    snippet = "cached match",
                    fromLocalIndex = true,
                ),
            ),
        )

        composeRule.setContent {
            RedstartTheme {
                Column(modifier = Modifier.fillMaxSize()) {
                    UnifiedSearchAndFilterBar(
                        searchQuery = query,
                        onSearchChange = { query = it },
                        filters = filters,
                        onFiltersChange = { filters = it },
                        hosts = emptyList(),
                        agents = emptyList(),
                        drawerOpen = drawerOpen,
                    )
                    UnifiedSessionList(
                        sessions = emptyList(),
                        filters = filters,
                        activeSessionId = null,
                        activeAgentId = null,
                        showHostTag = true,
                        showAgentTag = false,
                        searchQuery = "let's check",
                        fleetState = fleet,
                        worktrees = emptyList(),
                        onSelect = {},
                        onOpenLocalActions = {},
                        onCleanupWorktree = { _, _ -> },
                        onJumpRemoteHit = {},
                    )
                }
            }
        }

        // On Pinned tab, cached historical remote search hits must NOT appear and raw UUID must never render.
        composeRule.onNodeWithText("No matching pinned sessions.").assertExists()
        composeRule.onNodeWithText(uuid).assertDoesNotExist()
        composeRule.onNodeWithText("bazzite · Cached").assertDoesNotExist()

        // Switching to Recent tab shows remote search hits seamlessly with formatted fallback title (never raw UUID).
        composeRule.runOnIdle { filters = filters.copy(tab = UnifiedFilterTab.RECENT) }
        composeRule.waitForIdle()
        composeRule.onNodeWithText("bazzite · Cached").assertExists()
        composeRule.onNodeWithText("Untitled session").assertExists()
        composeRule.onNodeWithText(uuid).assertDoesNotExist()

        // Switching to All tab also shows remote search hits with formatted fallback title (never raw UUID).
        composeRule.runOnIdle { filters = filters.copy(tab = UnifiedFilterTab.ALL) }
        composeRule.waitForIdle()
        composeRule.onNodeWithText("bazzite · Cached").assertExists()
        composeRule.onNodeWithText("Untitled session").assertExists()
        composeRule.onNodeWithText(uuid).assertDoesNotExist()

        // Local search snippets match sessions in UnifiedMenuLogic.filterSessions.
        val selfLive = UnifiedSessionUi(
            hostId = "self",
            hostName = "Mac",
            hostWebUrl = "",
            hostWsUrl = "",
            isSelf = true,
            agentId = "agy",
            agentLabel = "AGY",
            sessionId = "s-live",
            title = "Unrelated title",
            cwd = "/repo",
            updatedAt = 100L,
            pinned = false,
            archived = false,
            activeTurnLabel = null,
            liveState = "live_local",
        )
        val matched = UnifiedMenuLogic.filterSessions(
            sessions = listOf(selfLive),
            filters = UnifiedFilterState(tab = UnifiedFilterTab.RECENT),
            query = "let's check",
            searchSnippets = mapOf("s-live" to "…let's check the logs…"),
        )
        assertEquals(listOf("s-live"), matched.map { it.sessionId })

        // Opening the drawer must NOT auto-focus the search box or pop up the keyboard;
        // an explicit tap inside the search box arms and focuses it on a single tap.
        val searchPlaceholder = "Search sessions, repos, hosts…"
        composeRule.runOnIdle { drawerOpen = true }
        composeRule.waitForIdle()
        composeRule.onNodeWithText(searchPlaceholder).assertIsNotFocused()
        composeRule.onNodeWithText(searchPlaceholder).performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText(searchPlaceholder).assertIsFocused()

        composeRule.runOnIdle { drawerOpen = false }
        composeRule.waitForIdle()
        composeRule.onNodeWithText(searchPlaceholder).assertIsNotEnabled()

        // Re-opening the drawer after closing must remain unfocused until explicitly tapped again.
        composeRule.runOnIdle { drawerOpen = true }
        composeRule.waitForIdle()
        composeRule.onNodeWithText(searchPlaceholder).assertIsNotFocused()
    }

    @Test
    fun workspaceInspectorActionBarShowsClearLabelsAndTriggersCallbacks() {
        var handoffClicks = 0
        var teleportClicks = 0
        var matrixClicks = 0

        composeRule.setContent {
            MaterialTheme {
                WorkspaceInspectorActionBar(
                    cwd = "/Users/dev/redstart",
                    onOpenHandoff = { handoffClicks += 1 },
                    onOpenTeleport = { teleportClicks += 1 },
                    onOpenMatrix = { matrixClicks += 1 },
                )
            }
        }

        composeRule.onNodeWithText("Switch agent").performClick()
        composeRule.onNodeWithText("Move to host").performClick()
        composeRule.onNodeWithText("Cross-OS verify").performClick()
        composeRule.waitForIdle()

        assertEquals(1, handoffClicks)
        assertEquals(1, teleportClicks)
        assertEquals(1, matrixClicks)
    }

    @Test
    fun blockingOverlayChecksIgnoreDeadFleetFlagAndHiddenSubStates() {
        val modals = RedstartModalState(UnifiedFilterTab.RECENT)
        val staleFleetState = RedstartUiState(fleet = FleetUiState(isOpen = true))
        assertFalse(hasComposerKeyboardBlockingOverlay(staleFleetState, modals, drawerOpeningOrOpen = false))
        assertFalse(hasBlockingUiStateOverlay(staleFleetState))

        val stalePreviewState = RedstartUiState(
            activeFilePreview = FilePreviewUi(
                path = "README.md",
                content = "hello",
                isDiff = false,
                truncated = false,
            ),
        )
        assertFalse(hasComposerKeyboardBlockingOverlay(stalePreviewState, modals, drawerOpeningOrOpen = false))

        // Matrix sheet only blocks when actually mounted (connected + non-blank cwd).
        modals.showMatrixSheet = true
        assertFalse(
            hasComposerKeyboardBlockingOverlay(
                RedstartUiState(isConnected = false, cwd = "/repo"),
                modals,
                drawerOpeningOrOpen = false,
            ),
        )
        assertTrue(
            hasComposerKeyboardBlockingOverlay(
                RedstartUiState(isConnected = true, cwd = "/repo"),
                modals,
                drawerOpeningOrOpen = false,
            ),
        )
        modals.showMatrixSheet = false

        // Agent Hub sheet blocks composer focus while open and clears on hands-free/host switch.
        modals.showAgentHubSheet = true
        assertTrue(hasComposerKeyboardBlockingOverlay(RedstartUiState(), modals, drawerOpeningOrOpen = false))
        modals.dismissAllForHandsFreeMode()
        assertFalse(modals.showAgentHubSheet)
        assertFalse(modals.attentionInitialAllHosts)

        modals.showAgentHubSheet = true
        modals.openAttention(allHosts = true)
        assertTrue(modals.showAttentionSheet)
        assertTrue(modals.attentionInitialAllHosts)
        modals.resetForHostSwitch(UnifiedFilterTab.RECENT)
        assertFalse(modals.showAgentHubSheet)
        assertFalse(modals.attentionInitialAllHosts)
    }

    @Test
    fun stickyOverlayFlagDoesNotTrapExplicitComposerTapOrTyping() {
        var hasOverlay by mutableStateOf(true)
        var composerText by mutableStateOf("")

        composeRule.setContent {
            RedstartTheme {
                val dismissState = rememberComposerKeyboardDismissState(hasAnyOverlay = hasOverlay)
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .dismissKeyboardOnOutsidePointer(dismissState),
                ) {
                    Button(
                        onClick = {},
                        modifier = Modifier.testTag("top_action"),
                    ) {
                        Text("Top action")
                    }
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .trackComposerKeyboardBounds(dismissState),
                    ) {
                        TextField(
                            value = composerText,
                            onValueChange = { composerText = it },
                            modifier = Modifier
                                .testTag("composer_input")
                                .onFocusChanged { dismissState.isComposerFocused = it.hasFocus },
                        )
                    }
                }
            }
        }

        // Even if hasOverlay is already true, an explicit tap on the visible composer focuses and accepts text.
        composeRule.onNodeWithTag("composer_input").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("composer_input").assertIsFocused()
        composeRule.onNodeWithTag("composer_input").performTextInput("hello world")
        composeRule.waitForIdle()
        assertEquals("hello world", composerText)

        // Transitioning overlay false -> true while focused still dismisses composer focus cleanly.
        composeRule.runOnIdle { hasOverlay = false }
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("composer_input").assertIsFocused()
        composeRule.runOnIdle { hasOverlay = true }
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("composer_input").assertIsNotFocused()
    }

    @Test
    fun attentionSheetOpensDirectlyOnAllHostsTabForRemoteOnlyFleetItems() {
        val remoteItem = FleetAttentionItemUi(
            hostId = "peer-mac",
            hostName = "MacBook",
            hostWebUrl = "https://mac.ts.net",
            hostWsUrl = "wss://mac.ts.net/ws",
            isSelf = false,
            item = AttentionItemUi(
                id = "att-remote-1",
                kind = AttentionKind.UNREAD_TURN,
                priority = 4,
                agentId = "agy",
                agentLabel = "Antigravity",
                sessionId = "sess-remote",
                sessionTitle = "Remote build",
                cwd = "/repo",
                scheduleName = null,
                summary = "Finished tests",
                status = "completed",
                createdAtMs = 1_000L,
            ),
        )
        val remoteOnlyState = RedstartUiState(
            attentionInbox = AttentionInboxSnapshot.EMPTY,
            fleet = FleetUiState(inboxItems = listOf(remoteItem)),
        )
        assertTrue(shouldOpenAttentionAllHostsByDefault(remoteOnlyState))
        assertFalse(
            shouldOpenAttentionAllHostsByDefault(
                remoteOnlyState.copy(
                    attentionInbox = AttentionInboxSnapshot(counts = AttentionCountsUi(total = 1)),
                ),
            ),
        )

        composeRule.setContent {
            RedstartTheme {
                AttentionInboxSheet(
                    inbox = AttentionInboxSnapshot.EMPTY,
                    busyIds = emptySet(),
                    onDismiss = {},
                    onMarkAllRead = {},
                    onJump = {},
                    onRespondPermission = { _, _, _ -> },
                    onRespondElicitation = { _, _ -> },
                    onDismissUnread = {},
                    initialAllHosts = true,
                    allHostsContent = { Text("Remote host inbox content") },
                )
            }
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Remote host inbox content").assertExists()
    }
}
