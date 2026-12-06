package cc.westness.redstart

import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import cc.westness.redstart.ui.theme.RedstartTheme
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.redstart_core.ServerCompatibilityKind
import uniffi.redstart_core.ServerHandshakeEventInfo

@RunWith(RobolectricTestRunner::class)
class ServerCompatibilityTest {
    @get:Rule
    val composeRule = createComposeRule()

    private fun sampleHandshake(
        compatibility: ServerCompatibilityKind,
        serverVersion: String? = "0.1.0",
        serverApiVersion: UInt = 1u,
        minClientApiVersion: UInt = 1u,
        hostOs: String? = "linux",
        legacy: Boolean = false,
        message: String? = null,
    ): ServerHandshakeEventInfo = ServerHandshakeEventInfo(
        serverVersion = serverVersion,
        serverApiVersion = serverApiVersion,
        minClientApiVersion = minClientApiVersion,
        clientApiVersion = 1u,
        minServerApiVersion = 1u,
        capabilities = listOf("version_handshake", "prompt_queue"),
        hostOs = hostOs,
        legacyUnversioned = legacy,
        supportsSelfUpdate = false,
        compatibility = compatibility,
        message = message,
    )

    @Test
    fun pureHelpersClassifyCompatibilityFormatVersionAndSelectOsCommands() {
        val compat = sampleHandshake(ServerCompatibilityKind.COMPATIBLE)
        assertFalse(compat.isHardIncompatible())
        assertFalse(compat.isSoftUpdateRecommended())
        assertTrue(compat.hasCapability("version_handshake"))
        assertFalse(compat.hasCapability("self_update"))
        assertEquals("v0.1.0 (API v1 · linux)", formatServerVersionLabel(compat))
        assertNull(formatServerVersionLabel(null))

        val legacy = sampleHandshake(
            ServerCompatibilityKind.SERVER_UPDATE_RECOMMENDED,
            serverVersion = null,
            serverApiVersion = 0u,
            legacy = true,
        )
        assertTrue(legacy.isSoftUpdateRecommended())
        assertFalse(legacy.isHardIncompatible())
        assertEquals("Legacy server (pre-API v1)", formatServerVersionLabel(legacy))

        assertTrue(sampleHandshake(ServerCompatibilityKind.SERVER_TOO_OLD).isHardIncompatible())
        assertTrue(sampleHandshake(ServerCompatibilityKind.CLIENT_TOO_OLD).isHardIncompatible())

        assertTrue(serverUpdateCommandForHostOs("linux").contains("systemctl --user restart"))
        assertTrue(serverUpdateCommandForHostOs("macos").contains("launchctl kickstart"))
        assertFalse(serverUpdateCommandForHostOs("windows").contains("systemctl"))
    }

    @Test
    fun softBannerDisplaysAndSupportsDismissalAndDetailsDialog() {
        val hs = sampleHandshake(
            compatibility = ServerCompatibilityKind.SERVER_UPDATE_RECOMMENDED,
            message = "Host server v0.1.0 is older than recommended.",
        )
        var dismissed = 0
        composeRule.setContent {
            RedstartTheme {
                ServerCompatibilityNotice(
                    handshake = hs,
                    dismissedKey = null,
                    onDismissSoftBanner = { dismissed++ },
                    onRetryConnect = {},
                    onOpenHostSettings = {},
                )
            }
        }

        composeRule.onNodeWithText("Host server v0.1.0 is older than recommended.").assertIsDisplayed()
        composeRule.onNodeWithText("Details").performClick()
        composeRule.onNodeWithText("Host server update").assertIsDisplayed()
        composeRule.onNodeWithText("Close").performClick()
        composeRule.onNodeWithContentDescription("Dismiss version notice").performClick()
        assertEquals(1, dismissed)
    }

    @Test
    fun hardIncompatibilityCardCannotBeDismissedAndWiresRecoveryActions() {
        val hs = sampleHandshake(
            compatibility = ServerCompatibilityKind.SERVER_TOO_OLD,
            serverApiVersion = 1u,
            message = "Host redstart-server (v0.1.0) speaks API v1, but this app requires API v2.",
        )
        var retries = 0
        var switches = 0
        composeRule.setContent {
            RedstartTheme {
                ServerCompatibilityNotice(
                    handshake = hs,
                    dismissedKey = hs.compatibilityKey(),
                    onDismissSoftBanner = {},
                    onRetryConnect = { retries++ },
                    onOpenHostSettings = { switches++ },
                )
            }
        }

        composeRule.onNodeWithText("Host server update required").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Copy update command").assertIsDisplayed()
        composeRule.onNodeWithText("Retry").performClick()
        composeRule.onNodeWithText("Switch host").performClick()
        assertEquals(1, retries)
        assertEquals(1, switches)
    }

    @Test
    fun sessionLifecycleReducerClearsHandshakeOnHostSwitch() {
        val hs = sampleHandshake(ServerCompatibilityKind.SERVER_UPDATE_RECOMMENDED)
        val withHs = SessionLifecycleReducers.applyServerHandshake(RedstartUiState(), hs)
        val dismissed = SessionLifecycleReducers.dismissCompatibilityBanner(withHs)
        assertEquals(hs.compatibilityKey(), dismissed.dismissedCompatibilityKey)

        val switched = SessionLifecycleReducers.applyConnectStart(
            current = dismissed,
            trimmedUrl = "wss://other.ts.net:8444/acp",
            cwd = "/tmp",
            token = null,
            hostName = "other",
            isAutoReconnect = false,
            switchingTarget = true,
            switchingHost = true,
        )
        assertNull(switched.serverHandshake)
        assertNull(switched.dismissedCompatibilityKey)
    }

    @Test
    fun hardIncompatibleConnectReducerResetsConnectionAndRestoresPendingDraft() {
        val hardHs = sampleHandshake(ServerCompatibilityKind.CLIENT_TOO_OLD, minClientApiVersion = 2u)
        val initial = RedstartUiState(
            isConnected = true,
            isLoadingSession = true,
            isGenerating = true,
            activityLabel = "Thinking…",
            showConnectionEditor = true,
            errorDialogMessage = "stale",
            serverHandshake = hardHs,
        )
        val aborted = SessionLifecycleReducers.applyHardIncompatibleConnect(initial, restoredDraftText = "Pending prompt")
        assertFalse(aborted.isConnected)
        assertFalse(aborted.isLoadingSession)
        assertFalse(aborted.isGenerating)
        assertNull(aborted.activityLabel)
        assertEquals("Update required", aborted.connectionState)
        assertFalse(aborted.showConnectionEditor)
        assertNull(aborted.errorDialogMessage)
        assertEquals("Pending prompt", aborted.composerDraft)

        // Must preserve existing non-blank composer draft.
        val preserved = SessionLifecycleReducers.applyHardIncompatibleConnect(
            initial.copy(composerDraft = "Already typed"),
            restoredDraftText = "Pending prompt",
        )
        assertEquals("Already typed", preserved.composerDraft)

        // R1-LSP-01: auto-reconnect hard-incompatible abort must NOT slam shut the "Switch host" editor.
        val autoAborted = SessionLifecycleReducers.applyHardIncompatibleConnect(
            initial,
            restoredDraftText = null,
            isAutoReconnect = true,
        )
        assertTrue(autoAborted.showConnectionEditor)
        assertFalse(autoAborted.isConnected)
    }

    @Test
    fun autoReconnectGuardBlocksForegroundAndVpnReconnectWhenHardIncompatible() {
        val hardHs = sampleHandshake(ServerCompatibilityKind.CLIENT_TOO_OLD, minClientApiVersion = 2u)
        val compatHs = sampleHandshake(ServerCompatibilityKind.COMPATIBLE)

        val hardState = RedstartUiState(
            url = "wss://box.ts.net:8444/acp",
            isConnected = false,
            serverHandshake = hardHs,
        )
        assertFalse(
            SessionLifecycleReducers.shouldAutoReconnect(
                state = hardState,
                connectInFlight = false,
                connectJobActive = false,
            ),
        )

        val compatState = hardState.copy(serverHandshake = compatHs)
        assertTrue(
            SessionLifecycleReducers.shouldAutoReconnect(
                state = compatState,
                connectInFlight = false,
                connectJobActive = false,
            ),
        )
        assertFalse(
            SessionLifecycleReducers.shouldAutoReconnect(
                state = compatState,
                connectInFlight = true,
                connectJobActive = false,
            ),
        )
    }

    @Test
    fun epochClientHolderAllowsCurrentEpochHandshakeAfterImmediateDisconnect() {
        val holder = EpochClientHolder<String>()
        var currentEpoch = 5L
        holder.installIfCurrent(5L, { currentEpoch }, "client-5")
        assertTrue(holder.isEpochLive(5L) { currentEpoch })
        assertTrue(holder.isEpochCurrent(5L) { currentEpoch })

        // Server closes WS right after sending incompatible initialize response.
        holder.markEpochDisconnected(5L)
        assertFalse(holder.isEpochLive(5L) { currentEpoch })
        assertTrue(holder.isEpochCurrent(5L) { currentEpoch })

        // Epoch bump or ViewModel clear must still reject stale handshakes.
        currentEpoch = 6L
        assertFalse(holder.isEpochCurrent(5L) { currentEpoch })
        holder.markCleared()
        assertFalse(holder.isEpochCurrent(6L) { currentEpoch })
    }

    @Test
    fun drivingModeAndAutoRelistenBlockedWhenHardIncompatible() {
        val hardHs = sampleHandshake(ServerCompatibilityKind.SERVER_TOO_OLD)
        val state = MutableStateFlow(
            RedstartUiState(
                isConnected = true,
                sessionId = "s-1",
                handsFreeEnabled = true,
                serverHandshake = hardHs,
            ),
        )
        var started = 0
        val coordinator = DrivingModeCoordinator(
            state = state,
            callbacks = DrivingModeCallbacks(
                onStartListening = { started++ },
                onStopListening = {},
                onCancelListening = {},
                onStopSpeaking = {},
                onCancelTurn = {},
            ),
        )
        assertFalse(coordinator.enter())
        assertFalse(state.value.isDrivingMode)
        assertEquals(0, started)
        assertFalse(canAutoRelistenAfterSpeech(state.value, isAppInForeground = true))
    }

    @Test
    fun softBannerDetailsDialogIsSuppressedAndDismissedDuringDrivingMode() {
        val hs = sampleHandshake(
            compatibility = ServerCompatibilityKind.SERVER_UPDATE_RECOMMENDED,
            message = "Host server v0.1.0 is older than recommended.",
        )
        val suppress = mutableStateOf(false)
        composeRule.setContent {
            RedstartTheme {
                ServerCompatibilityNotice(
                    handshake = hs,
                    dismissedKey = null,
                    onDismissSoftBanner = {},
                    onRetryConnect = {},
                    onOpenHostSettings = {},
                    suppressDialogs = suppress.value,
                )
            }
        }

        composeRule.onNodeWithText("Details").performClick()
        composeRule.onNodeWithText("Host server update").assertIsDisplayed()

        // Entering Driving Mode suppresses and resets the dialog.
        suppress.value = true
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Host server update").assertDoesNotExist()

        // Exiting Driving Mode keeps it dismissed until tapped again.
        suppress.value = false
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Host server update").assertDoesNotExist()
    }
}
