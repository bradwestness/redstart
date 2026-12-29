package cc.westness.redstart

import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import cc.westness.redstart.ui.theme.RedstartTheme
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class UnifiedHostsSheetTest {
    @get:Rule
    val composeRule = createComposeRule()

    @Test
    fun metricsLinePluralizesActiveTurnsCorrectly() {
        val oneTurn = FleetHostHealthUi(
            peerId = "self",
            hostId = "h-1",
            hostName = "bazzite",
            webUrl = "https://bazzite.ts.net",
            wsUrl = "wss://bazzite.ts.net/acp",
            isSelf = true,
            online = true,
            activeTurns = 1,
        )
        val zeroTurns = oneTurn.copy(activeTurns = 0)
        assertEquals("1 turn", formatFleetHostMetricsLine(oneTurn))
        assertEquals("0 turns", formatFleetHostMetricsLine(zeroTurns))
    }

    @Test
    fun fleetHealthShowsEditAndConfirmedRemoveForLocallyPairedNonMeshHost() {
        val savedBazzite = SavedHostProfile(
            id = "saved-bazzite",
            serverHostId = "srv-bazzite",
            name = "bazzite",
            baseUrl = "wss://bazzite.ts.net/acp",
        )
        val savedDemo = SavedHostProfile(
            id = "saved-demo",
            serverHostId = "srv-demo",
            name = "redstart-demo",
            baseUrl = "wss://bazzite.ts.net:10000/acp",
        )
        val meshPeer = FleetPeerUi(
            id = "peer-mac",
            name = "ML-J1QVPM2FW9",
            webUrl = "https://mac.ts.net",
            wsUrl = "wss://mac.ts.net/acp",
            hostId = "srv-mac",
            source = "tailscale_mesh",
            enabled = true,
        )
        val fleet = FleetUiState(
            healthHosts = listOf(
                FleetHostHealthUi(
                    peerId = "self",
                    hostId = "srv-bazzite",
                    hostName = "bazzite",
                    webUrl = "https://bazzite.ts.net",
                    wsUrl = "wss://bazzite.ts.net/acp",
                    isSelf = true,
                    online = true,
                    activeTurns = 1,
                ),
                FleetHostHealthUi(
                    peerId = "peer-mac",
                    hostId = "srv-mac",
                    hostName = "ML-J1QVPM2FW9",
                    webUrl = "https://mac.ts.net",
                    wsUrl = "wss://mac.ts.net/acp",
                    isSelf = false,
                    online = true,
                    activeTurns = 0,
                ),
                FleetHostHealthUi(
                    peerId = "saved:saved-demo",
                    hostId = "srv-demo",
                    hostName = "redstart-demo",
                    webUrl = "https://bazzite.ts.net:10000",
                    wsUrl = "wss://bazzite.ts.net:10000/acp",
                    isSelf = false,
                    online = true,
                    activeTurns = 0,
                ),
            ),
            trustedPeers = listOf(meshPeer),
        )

        var editedHostId: String? = null
        var deletedSavedHostId: String? = null

        composeRule.setContent {
            RedstartTheme {
                FleetHealthTabContent(
                    fleet = fleet,
                    tailnetDiscovered = emptyList(),
                    onCheckUpdates = {},
                    onUpdateHost = {},
                    onRollingUpdateAll = {},
                    onWakeHost = {},
                    onSavePeer = { _, _, _, _, _ -> },
                    onDeletePeer = {},
                    onToggleMutePeer = { _, _ -> },
                    savedHosts = listOf(savedBazzite, savedDemo),
                    activeHostId = savedBazzite.id,
                    onEditSavedHost = { editedHostId = it },
                    onDeleteSavedHost = { deletedSavedHostId = it },
                )
            }
        }

        // Active host and locally paired demo host expose Edit; mesh host exposes Mute.
        composeRule.onNodeWithContentDescription("Edit bazzite").assertIsDisplayed().performClick()
        assertEquals("saved-bazzite", editedHostId)
        composeRule.onNodeWithText("Mute").assertIsDisplayed()

        // Locally paired non-mesh host exposes Remove with confirmation dialog.
        composeRule.onNodeWithContentDescription("Remove redstart-demo").assertIsDisplayed().performClick()
        composeRule.onNodeWithText("Remove redstart-demo?").assertIsDisplayed()
        composeRule.onNodeWithText("Remove").performClick()
        assertEquals("saved-demo", deletedSavedHostId)
    }
}
