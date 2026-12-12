package cc.westness.redstart

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.RedstartTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.runBlocking
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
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
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    private fun sampleHandshake(
        compatibility: ServerCompatibilityKind,
        serverVersion: String? = "0.1.0",
        serverApiVersion: UInt = 1u,
        minClientApiVersion: UInt = 1u,
        hostOs: String? = "linux",
        legacy: Boolean = false,
        supportsSelfUpdate: Boolean = false,
        message: String? = null,
    ): ServerHandshakeEventInfo = ServerHandshakeEventInfo(
        serverVersion = serverVersion,
        serverApiVersion = serverApiVersion,
        minClientApiVersion = minClientApiVersion,
        clientApiVersion = 1u,
        minServerApiVersion = 1u,
        capabilities = if (supportsSelfUpdate) {
            listOf("version_handshake", "prompt_queue", "self_update")
        } else {
            listOf("version_handshake", "prompt_queue")
        },
        hostOs = hostOs,
        hostId = null,
        hostName = null,
        tailnetDnsName = null,
        legacyUnversioned = legacy,
        supportsSelfUpdate = supportsSelfUpdate,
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

        assertEquals("redstart-server update", serverUpdateCommandForHostOs("linux"))
        assertEquals("redstart-server update", serverUpdateCommandForHostOs("macos"))
        assertEquals("redstart-server update", serverUpdateCommandForHostOs("windows"))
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
    fun handsFreeModeAndAutoRelistenBlockedWhenHardIncompatible() {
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
        val coordinator = HandsFreeModeCoordinator(
            state = state,
            callbacks = HandsFreeModeCallbacks(
                onStartListening = { started++ },
                onStopListening = {},
                onCancelListening = {},
                onStopSpeaking = {},
                onCancelTurn = {},
            ),
        )
        assertFalse(coordinator.enter())
        assertFalse(state.value.isHandsFreeMode)
        assertEquals(0, started)
        assertFalse(canAutoRelistenAfterSpeech(state.value, isAppInForeground = true))
    }

    @Test
    fun softBannerDetailsDialogIsSuppressedAndDismissedDuringHandsFreeMode() {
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

        // Entering Hands-Free Mode suppresses and resets the dialog.
        suppress.value = true
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Host server update").assertDoesNotExist()

        // Exiting Hands-Free Mode keeps it dismissed until tapped again.
        suppress.value = false
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Host server update").assertDoesNotExist()
    }

    @Test
    fun selfUpdateButtonAppearsOnlyWhenAdvertisedAndRespectsBusyState() {
        val updating = mutableStateOf(false)
        val hsWithUpdate = sampleHandshake(
            compatibility = ServerCompatibilityKind.SERVER_TOO_OLD,
            supportsSelfUpdate = true,
            message = "Host too old.",
        )
        var triggered = 0
        composeRule.setContent {
            RedstartTheme {
                ServerCompatibilityNotice(
                    handshake = hsWithUpdate,
                    dismissedKey = null,
                    onDismissSoftBanner = {},
                    onRetryConnect = {},
                    onOpenHostSettings = {},
                    isUpdatingServer = updating.value,
                    serverUpdateNotice = if (updating.value) "Downloading…" else null,
                    onTriggerSelfUpdate = { triggered++ },
                )
            }
        }

        composeRule.onNodeWithText(" Update server").assertIsDisplayed().performClick()
        assertEquals(1, triggered)

        updating.value = true
        composeRule.waitForIdle()
        composeRule.onNodeWithText(" Updating…").assertIsDisplayed()
        composeRule.onNodeWithText("Retry").assertIsNotEnabled()
    }

    @Test
    fun selfUpdateCardAndJsonParsersHandleServerPayloads() {
        val check = ServerSelfUpdateApi.parseCheckJson(
            org.json.JSONObject(
                """{"eligible":true,"current_version":"0.1.0","latest_version":"0.2.0","latest_tag":"v0.2.0","update_available":true}""",
            ),
        )
        assertTrue(check.eligible)
        assertTrue(check.updateAvailable)
        assertEquals("0.2.0", check.latestVersion)

        val apply = ServerSelfUpdateApi.parseApplyJson(
            org.json.JSONObject(
                """{"updated":true,"restarting":true,"from_version":"0.1.0","to_version":"0.2.0","tag":"v0.2.0","message":"Updated."}""",
            ),
        )
        assertTrue(apply.updated)
        assertTrue(apply.restarting)
        assertEquals("v0.2.0", apply.tag)

        val hsNoSelfUpdate = sampleHandshake(ServerCompatibilityKind.COMPATIBLE, supportsSelfUpdate = false)
        assertFalse(hsNoSelfUpdate.isSelfUpdateSupported())
        val hsWithSelfUpdate = sampleHandshake(ServerCompatibilityKind.COMPATIBLE, supportsSelfUpdate = true)
        assertTrue(hsWithSelfUpdate.isSelfUpdateSupported())
    }

    @Test
    fun checkResponseSurfacesServerErrorsWithoutRetryingNon404AndRespectsAssetAvailable() {
        assertNull(ServerSelfUpdateApi.interpretCheckResponse(404, ""))

        val err502 = ServerSelfUpdateApi.interpretCheckResponse(
            502,
            """{"error":"Failed checking for updates: rate limited"}""",
        ) as ServerUpdateCheckOutcome.Failed
        assertEquals("Failed checking for updates: rate limited", err502.error)

        val err401 = ServerSelfUpdateApi.interpretCheckResponse(401, "") as ServerUpdateCheckOutcome.Failed
        assertTrue(err401.error.contains("Unauthorized"))

        val parsedNoAsset = ServerSelfUpdateApi.parseCheckJson(
            org.json.JSONObject(
                """{"eligible":true,"current_version":"0.1.0","latest_version":"0.2.0","latest_tag":"v0.2.0","update_available":true,"asset_available":false}""",
            ),
        )
        assertFalse(parsedNoAsset.assetAvailable)
    }

    @Test
    fun coordinatorHandlesSameHostAgentSwitchHostSwitchAbaAndRestartHealthPolling() = runBlocking {
        val testScope = kotlinx.coroutines.CoroutineScope(Dispatchers.Default)
        try {
            val state = MutableStateFlow(
                RedstartUiState(
                    url = "wss://host-a.ts.net:8444/acp/agy",
                    serverHandshake = sampleHandshake(ServerCompatibilityKind.COMPATIBLE, supportsSelfUpdate = true),
                ),
            )
            val checkStarted = CountDownLatch(1)
            val allowCheckFinish = CountDownLatch(1)
            val probeCalls = AtomicInteger(0)
            val reconnectUrls = mutableListOf<String>()
            val transport = object : ServerSelfUpdateTransport {
                override fun checkForUpdate(wsUrl: String, token: String?): ServerUpdateCheckOutcome {
                    checkStarted.countDown()
                    allowCheckFinish.await(2, TimeUnit.SECONDS)
                    return ServerUpdateCheckOutcome.Checked(
                        ServerUpdateCheckUi(
                            eligible = true,
                            currentVersion = "0.1.0",
                            latestVersion = "0.2.0",
                            latestTag = "v0.2.0",
                            updateAvailable = true,
                            assetAvailable = false,
                            reason = null,
                        ),
                    )
                }

                override fun triggerSelfUpdate(wsUrl: String, token: String?): ServerUpdateOutcome =
                    ServerUpdateOutcome.Applied(
                        ServerUpdateApplyUi(
                            updated = true,
                            restarting = true,
                            fromVersion = "0.1.0",
                            toVersion = "0.2.0",
                            tag = "v0.2.0",
                            message = "Updated",
                        ),
                    )

                override fun probeHealth(wsUrl: String, token: String?): ServerHealthProbe {
                    val n = probeCalls.incrementAndGet()
                    return if (n < 3) ServerHealthProbe.Unreachable else ServerHealthProbe.Reachable("0.2.0")
                }
            }
            val coordinator = ServerSelfUpdateCoordinator(
                scope = testScope,
                stateProvider = { state.value },
                updateState = { fn -> state.update(fn) },
                transport = transport,
                ioDispatcher = Dispatchers.IO,
                initialRestartDelayMs = 10L,
                restartPollIntervalMs = 10L,
                maxRestartPollAttempts = 10,
                onReconnectAfterRestart = { reconnectUrls += it.url },
            )

            // 1. Same-host agent switch mid-check must NOT wedge isUpdatingServer=true.
            coordinator.checkForUpdate()
            assertTrue(checkStarted.await(2, TimeUnit.SECONDS))
            assertTrue(state.value.isUpdatingServer)
            state.update { it.copy(url = "wss://host-a.ts.net:8444/acp/claude") }
            allowCheckFinish.countDown()
            var waited = 0
            while (state.value.isUpdatingServer && waited < 200) {
                kotlinx.coroutines.delay(10L)
                waited++
            }
            assertFalse("isUpdatingServer must unstick after same-host agent switch", state.value.isUpdatingServer)
            assertTrue(state.value.serverUpdateNotice.orEmpty().contains("no prebuilt binary"))

            // 2. Restart polling keeps isUpdatingServer=true across Unreachable probes, then reconnects.
            coordinator.triggerUpdate()
            waited = 0
            while (reconnectUrls.isEmpty() && waited < 200) {
                kotlinx.coroutines.delay(10L)
                waited++
            }
            assertEquals(listOf("wss://host-a.ts.net:8444/acp/claude"), reconnectUrls)
            assertFalse(state.value.isUpdatingServer)
            assertTrue(probeCalls.get() >= 3)

            // 3. Host A -> B -> A ABA switch with cancelForHostSwitch prevents stale reconnect.
            val blockUpdate = CountDownLatch(1)
            val updateEntered = CountDownLatch(1)
            val abaReconnects = AtomicInteger(0)
            val abaCoord = ServerSelfUpdateCoordinator(
                scope = testScope,
                stateProvider = { state.value },
                updateState = { fn -> state.update(fn) },
                transport = object : ServerSelfUpdateTransport {
                    override fun checkForUpdate(wsUrl: String, token: String?) = ServerUpdateCheckOutcome.Failed("unused")
                    override fun triggerSelfUpdate(wsUrl: String, token: String?): ServerUpdateOutcome {
                        updateEntered.countDown()
                        blockUpdate.await(2, TimeUnit.SECONDS)
                        return ServerUpdateOutcome.Applied(
                            ServerUpdateApplyUi(true, true, "0.1.0", "0.2.0", "v0.2.0", "Updated"),
                        )
                    }

                    override fun probeHealth(wsUrl: String, token: String?) = ServerHealthProbe.Reachable("0.2.0")
                },
                ioDispatcher = Dispatchers.IO,
                initialRestartDelayMs = 5L,
                restartPollIntervalMs = 5L,
                maxRestartPollAttempts = 3,
                onReconnectAfterRestart = { abaReconnects.incrementAndGet() },
            )
            abaCoord.triggerUpdate()
            assertTrue(updateEntered.await(2, TimeUnit.SECONDS))
            abaCoord.cancelForHostSwitch()
            state.update { it.copy(url = "wss://host-b.ts.net:8444/acp/agy", isUpdatingServer = false, serverUpdateNotice = null) }
            state.update { it.copy(url = "wss://host-a.ts.net:8444/acp/claude") }
            blockUpdate.countDown()
            kotlinx.coroutines.delay(60L)
            assertEquals(0, abaReconnects.get())
            assertFalse(state.value.isUpdatingServer)
        } finally {
            testScope.cancel()
        }
    }

    @Test
    fun narrowPortraitIncompatibilityCardKeepsAllThreeButtonsVisibleAndClickable() {
        val hs = sampleHandshake(
            compatibility = ServerCompatibilityKind.SERVER_TOO_OLD,
            supportsSelfUpdate = true,
            message = "Host server requires update.",
        )
        var switchClicks = 0
        composeRule.setContent {
            RedstartTheme {
                Box(modifier = Modifier.width(340.dp)) {
                    ServerCompatibilityNotice(
                        handshake = hs,
                        dismissedKey = null,
                        onDismissSoftBanner = {},
                        onRetryConnect = {},
                        onOpenHostSettings = { switchClicks++ },
                        onTriggerSelfUpdate = {},
                    )
                }
            }
        }
        composeRule.onNodeWithText(" Update server").assertIsDisplayed()
        composeRule.onNodeWithText("Retry").assertIsDisplayed()
        composeRule.onNodeWithText("Switch host").assertIsDisplayed().performClick()
        assertEquals(1, switchClicks)
    }

    @Test
    fun selfUpdateCardHidesUpdateButtonUntilEligibleInstallableUpdateConfirmed() {
        val hs = sampleHandshake(
            compatibility = ServerCompatibilityKind.COMPATIBLE,
            supportsSelfUpdate = true,
        )
        val available = mutableStateOf(false)
        val notice = mutableStateOf<String?>("Host is up to date (v0.2.0).")
        var checkClicks = 0
        var updateClicks = 0
        composeRule.setContent {
            RedstartTheme {
                ServerSelfUpdateCard(
                    handshake = hs,
                    isUpdatingServer = false,
                    serverUpdateAvailable = available.value,
                    serverUpdateNotice = notice.value,
                    onCheckForUpdate = { checkClicks++ },
                    onTriggerSelfUpdate = { updateClicks++ },
                )
            }
        }
        composeRule.onNodeWithText("Check for update").assertIsDisplayed().performClick()
        assertEquals(1, checkClicks)
        composeRule.onNodeWithText(" Update server").assertDoesNotExist()

        available.value = true
        notice.value = "Update available: v0.3.0 (running v0.2.0)."
        composeRule.waitForIdle()
        composeRule.onNodeWithText(" Update server").assertIsDisplayed().performClick()
        assertEquals(1, updateClicks)
    }

    @Test
    fun coordinatorSetsServerUpdateAvailableOnlyForEligibleInstallableReleases() = runBlocking {
        val testScope = kotlinx.coroutines.CoroutineScope(Dispatchers.Default)
        try {
            val state = MutableStateFlow(
                RedstartUiState(
                    url = "wss://host-a.ts.net:8444/acp/agy",
                    serverHandshake = sampleHandshake(
                        ServerCompatibilityKind.COMPATIBLE,
                        serverVersion = "0.2.0",
                        supportsSelfUpdate = true,
                    ),
                ),
            )
            var nextCheck: ServerUpdateCheckOutcome = ServerUpdateCheckOutcome.Checked(
                ServerUpdateCheckUi(
                    eligible = true,
                    currentVersion = "0.2.0",
                    latestVersion = "0.2.0",
                    latestTag = "v0.2.0",
                    updateAvailable = false,
                    assetAvailable = true,
                    reason = null,
                ),
            )
            val coordinator = ServerSelfUpdateCoordinator(
                scope = testScope,
                stateProvider = { state.value },
                updateState = { fn -> state.update(fn) },
                transport = object : ServerSelfUpdateTransport {
                    override fun checkForUpdate(wsUrl: String, token: String?) = nextCheck
                    override fun triggerSelfUpdate(wsUrl: String, token: String?) = ServerUpdateOutcome.Applied(
                        ServerUpdateApplyUi(false, false, "0.2.0", "0.2.0", "v0.2.0", "Server is already up to date."),
                    )

                    override fun probeHealth(wsUrl: String, token: String?) = ServerHealthProbe.Reachable("0.2.0")
                },
                ioDispatcher = Dispatchers.IO,
                onReconnectAfterRestart = {},
            )

            suspend fun awaitIdle() {
                var waited = 0
                while (state.value.isUpdatingServer && waited < 200) {
                    kotlinx.coroutines.delay(10L)
                    waited++
                }
                assertFalse(state.value.isUpdatingServer)
            }

            // 1. Up to date -> serverUpdateAvailable stays false.
            coordinator.checkForUpdate()
            awaitIdle()
            assertFalse(state.value.serverUpdateAvailable)
            assertTrue(state.value.serverUpdateNotice.orEmpty().contains("up to date"))

            // 2. Ineligible even with updateAvailable=true -> serverUpdateAvailable stays false.
            nextCheck = ServerUpdateCheckOutcome.Checked(
                ServerUpdateCheckUi(
                    eligible = false,
                    currentVersion = "0.2.0",
                    latestVersion = "0.3.0",
                    latestTag = "v0.3.0",
                    updateAvailable = true,
                    assetAvailable = true,
                    reason = "Managed by Homebrew.",
                ),
            )
            coordinator.checkForUpdate()
            awaitIdle()
            assertFalse(state.value.serverUpdateAvailable)
            assertTrue(state.value.serverUpdateNotice.orEmpty().contains("Managed by Homebrew"))

            // 3. Eligible + installable -> serverUpdateAvailable becomes true.
            nextCheck = ServerUpdateCheckOutcome.Checked(
                ServerUpdateCheckUi(
                    eligible = true,
                    currentVersion = "0.2.0",
                    latestVersion = "0.3.0",
                    latestTag = "v0.3.0",
                    updateAvailable = true,
                    assetAvailable = true,
                    reason = null,
                ),
            )
            coordinator.checkForUpdate()
            awaitIdle()
            assertTrue(state.value.serverUpdateAvailable)

            // 4. Non-restarting update response clears serverUpdateAvailable back to false.
            coordinator.triggerUpdate()
            awaitIdle()
            assertFalse(state.value.serverUpdateAvailable)
        } finally {
            testScope.cancel()
        }
    }

    @Test
    fun handshakeChangesDuringInFlightCheckOrFailedUpdateClearUpdateAvailable() = runBlocking {
        val v020 = sampleHandshake(ServerCompatibilityKind.COMPATIBLE, serverVersion = "0.2.0", supportsSelfUpdate = true)
        val v030 = sampleHandshake(ServerCompatibilityKind.COMPATIBLE, serverVersion = "0.3.0", supportsSelfUpdate = true)
        val v030NoSelfUpdate = sampleHandshake(
            ServerCompatibilityKind.COMPATIBLE,
            serverVersion = "0.3.0",
            supportsSelfUpdate = false,
        )

        // 1. Reducer preserves serverUpdateAvailable only while updating the same version with self_update intact.
        val updatingV020 = RedstartUiState(
            serverHandshake = v020,
            isUpdatingServer = true,
            serverUpdateAvailable = true,
            serverUpdateNotice = "Downloading…",
        )
        assertTrue(SessionLifecycleReducers.applyServerHandshake(updatingV020, v020).serverUpdateAvailable)
        assertFalse(SessionLifecycleReducers.applyServerHandshake(updatingV020, v030).serverUpdateAvailable)
        assertFalse(SessionLifecycleReducers.applyServerHandshake(updatingV020, v030NoSelfUpdate).serverUpdateAvailable)

        val testScope = kotlinx.coroutines.CoroutineScope(Dispatchers.Default)
        try {
            val state = MutableStateFlow(
                RedstartUiState(
                    url = "wss://host-a.ts.net:8444/acp/agy",
                    serverHandshake = v020,
                    serverUpdateAvailable = true,
                ),
            )
            var checkEntered = CountDownLatch(1)
            var allowCheckFinish = CountDownLatch(1)
            val postEntered = CountDownLatch(1)
            val allowPostFinish = CountDownLatch(1)
            var nextCheckOutcome: ServerUpdateCheckOutcome = ServerUpdateCheckOutcome.Checked(
                ServerUpdateCheckUi(
                    eligible = true,
                    currentVersion = "0.2.0",
                    latestVersion = "0.3.0",
                    latestTag = "v0.3.0",
                    updateAvailable = true,
                    assetAvailable = true,
                    reason = null,
                ),
            )
            val coordinator = ServerSelfUpdateCoordinator(
                scope = testScope,
                stateProvider = { state.value },
                updateState = { fn -> state.update(fn) },
                transport = object : ServerSelfUpdateTransport {
                    override fun checkForUpdate(wsUrl: String, token: String?): ServerUpdateCheckOutcome {
                        checkEntered.countDown()
                        allowCheckFinish.await(2, TimeUnit.SECONDS)
                        return nextCheckOutcome
                    }

                    override fun triggerSelfUpdate(wsUrl: String, token: String?): ServerUpdateOutcome {
                        postEntered.countDown()
                        allowPostFinish.await(2, TimeUnit.SECONDS)
                        return ServerUpdateOutcome.Failed("Server update failed (HTTP 502).")
                    }

                    override fun probeHealth(wsUrl: String, token: String?) = ServerHealthProbe.Reachable("0.3.0")
                },
                ioDispatcher = Dispatchers.IO,
                onReconnectAfterRestart = {},
            )

            suspend fun awaitIdle() {
                var waited = 0
                while (state.value.isUpdatingServer && waited < 200) {
                    kotlinx.coroutines.delay(10L)
                    waited++
                }
                assertFalse(state.value.isUpdatingServer)
            }

            // 2. CONC-01 Path A: failed POST after reconnect handshake upgrades host to v0.3.0 must hide Update button.
            coordinator.triggerUpdate()
            assertTrue(postEntered.await(2, TimeUnit.SECONDS))
            state.update { SessionLifecycleReducers.applyServerHandshake(it, v030) }
            assertFalse(state.value.serverUpdateAvailable)
            allowPostFinish.countDown()
            awaitIdle()
            assertFalse(state.value.serverUpdateAvailable)
            assertNull(state.value.serverUpdateNotice)

            // 3. CONC-01 Path B1: in-flight check started on v0.2.0 resolving after host upgrades to v0.3.0.
            state.update { it.copy(serverHandshake = v020, serverUpdateAvailable = false, serverUpdateNotice = null) }
            coordinator.checkForUpdate()
            assertTrue(checkEntered.await(2, TimeUnit.SECONDS))
            state.update { SessionLifecycleReducers.applyServerHandshake(it, v030) }
            allowCheckFinish.countDown()
            awaitIdle()
            assertFalse(state.value.serverUpdateAvailable)
            assertNull(state.value.serverUpdateNotice)

            // 4. CONC-01 Path B2: in-flight check resolving after host drops self_update capability.
            checkEntered = CountDownLatch(1)
            allowCheckFinish = CountDownLatch(1)
            nextCheckOutcome = ServerUpdateCheckOutcome.Checked(
                ServerUpdateCheckUi(
                    eligible = true,
                    currentVersion = "0.3.0",
                    latestVersion = "0.4.0",
                    latestTag = "v0.4.0",
                    updateAvailable = true,
                    assetAvailable = true,
                    reason = null,
                ),
            )
            coordinator.checkForUpdate()
            assertTrue(checkEntered.await(2, TimeUnit.SECONDS))
            state.update { SessionLifecycleReducers.applyServerHandshake(it, v030NoSelfUpdate) }
            allowCheckFinish.countDown()
            awaitIdle()
            assertFalse(state.value.serverUpdateAvailable)
            assertNull(state.value.serverUpdateNotice)
        } finally {
            testScope.cancel()
        }
    }
}
