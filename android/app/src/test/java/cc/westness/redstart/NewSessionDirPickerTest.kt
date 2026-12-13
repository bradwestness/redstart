package cc.westness.redstart

import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h915dp")
class NewSessionDirPickerTest {
    @get:Rule
    val composeRule = createComposeRule()

    @Test
    fun remoteHostSelectionBrowsesOnlineHostDirectoriesAndShowsOfflineNotice() {
        val browseCalls = mutableListOf<Pair<String, String?>>()
        val targets = LaunchTargetsSnapshotUi(
            selfHostId = "linux-box",
            selfHostName = "linux-box",
            hasMultipleHosts = true,
            hosts = listOf(
                LaunchHostUi(
                    hostId = "linux-box",
                    hostName = "linux-box",
                    isSelf = true,
                    role = "host",
                    online = true,
                    canWake = false,
                    webUrl = "https://linux.ts.net",
                    wsUrl = "wss://linux.ts.net/ws",
                    defaultCwd = "/var/home/brad",
                    agents = emptyList(),
                ),
                LaunchHostUi(
                    hostId = "mac-studio",
                    hostName = "mac-studio",
                    isSelf = false,
                    role = "host",
                    online = true,
                    canWake = false,
                    webUrl = "https://mac.ts.net",
                    wsUrl = "wss://mac.ts.net/ws",
                    defaultCwd = "/Users/brad/code",
                    agents = emptyList(),
                ),
                LaunchHostUi(
                    hostId = "gpu-box",
                    hostName = "gpu-box",
                    isSelf = false,
                    role = "gpu",
                    online = false,
                    canWake = true,
                    webUrl = "https://gpu.ts.net",
                    wsUrl = "wss://gpu.ts.net/ws",
                    defaultCwd = "/home/brad/ml",
                    agents = emptyList(),
                ),
            ),
            repos = emptyList(),
        )

        composeRule.setContent {
            NewSessionRepoBottomSheet(
                currentCwd = "/var/home/brad/repos",
                knownCwds = listOf("/var/home/brad/repos"),
                onStartInCwd = {},
                onDismiss = {},
                onLoadLaunchTargets = { targets },
                onBrowseDirs = { path, hostId ->
                    browseCalls.add(path to hostId)
                    if (hostId == "mac-studio") {
                        DirectoryListUi(
                            currentDir = "/Users/brad/code",
                            parentDir = "/Users/brad",
                            filter = "",
                            exists = true,
                            entries = listOf(
                                DirectoryEntryUi("remote-project", "/Users/brad/code/remote-project", true),
                            ),
                        )
                    } else {
                        DirectoryListUi(
                            currentDir = "/var/home/brad/repos",
                            parentDir = "/var/home/brad",
                            filter = "",
                            exists = true,
                            entries = listOf(
                                DirectoryEntryUi("local-project", "/var/home/brad/repos/local-project", true),
                            ),
                        )
                    }
                },
            )
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithText("mac-studio").performScrollTo().performClick()
        composeRule.waitUntil(timeoutMillis = 3_000) {
            browseCalls.any { it.second == "mac-studio" }
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithText("remote-project").assertExists()

        composeRule.onNodeWithText("gpu-box · Wake").performScrollTo().performClick()
        composeRule.waitForIdle()
        composeRule
            .onNodeWithText("gpu-box is offline — enter a path or wake to start")
            .assertExists()
        assertTrue(
            "must not call onBrowseDirs for offline host",
            browseCalls.none { it.second == "gpu-box" },
        )
    }

    @Test
    fun reconcileSelectedAgentIdAdaptsAcrossHostSwitches() {
        val macOnlyClaude = LaunchHostUi(
            hostId = "mac-studio",
            hostName = "mac-studio",
            isSelf = false,
            role = "host",
            online = true,
            canWake = false,
            webUrl = "https://mac.ts.net",
            wsUrl = "wss://mac.ts.net/ws",
            defaultCwd = "/Users/brad/code",
            agents = listOf(LaunchAgentUi("claude", "Claude", running = true, isDefault = true)),
        )
        val multiAgentHost = macOnlyClaude.copy(
            hostId = "dev-box",
            agents = listOf(
                LaunchAgentUi("codex", "Codex", running = false, isDefault = false),
                LaunchAgentUi("gemini", "Gemini", running = true, isDefault = true),
            ),
        )
        val offlineHost = macOnlyClaude.copy(hostId = "gpu-box", online = false, agents = emptyList())

        assertEquals("claude", reconcileSelectedAgentId("omp", macOnlyClaude, "omp"))
        assertEquals("gemini", reconcileSelectedAgentId("omp", multiAgentHost, "omp"))
        assertEquals("codex", reconcileSelectedAgentId("codex", multiAgentHost, "omp"))
        assertNull(reconcileSelectedAgentId("omp", offlineHost, "omp"))
    }

    @Test
    fun switchingToRemoteHostOrProjectReconcilesAgentBeforeLaunch() {
        val launches = mutableListOf<Triple<String?, String?, String>>()
        val targets = LaunchTargetsSnapshotUi(
            selfHostId = "linux-box",
            selfHostName = "linux-box",
            hasMultipleHosts = true,
            hosts = listOf(
                LaunchHostUi(
                    hostId = "linux-box",
                    hostName = "linux-box",
                    isSelf = true,
                    role = "host",
                    online = true,
                    canWake = false,
                    webUrl = "https://linux.ts.net",
                    wsUrl = "wss://linux.ts.net/ws",
                    defaultCwd = "/var/home/brad",
                    agents = listOf(LaunchAgentUi("omp", "omp", running = true, isDefault = true)),
                ),
                LaunchHostUi(
                    hostId = "mac-studio",
                    hostName = "mac-studio",
                    isSelf = false,
                    role = "host",
                    online = true,
                    canWake = false,
                    webUrl = "https://mac.ts.net",
                    wsUrl = "wss://mac.ts.net/ws",
                    defaultCwd = "/Users/brad/code",
                    agents = listOf(LaunchAgentUi("claude", "Claude", running = true, isDefault = true)),
                ),
            ),
            repos = listOf(
                UnifiedLaunchRepoUi(
                    key = "git:mac-only",
                    name = "mac-app",
                    gitRemoteUrl = null,
                    recommendedHostId = "mac-studio",
                    locations = listOf(
                        RepoHostLocationUi(
                            hostId = "mac-studio",
                            hostName = "mac-studio",
                            isSelf = false,
                            path = "/Users/brad/code/mac-app",
                            branch = "main",
                            online = true,
                            canWake = false,
                            score = 150,
                            agents = listOf("claude"),
                        ),
                    ),
                ),
            ),
        )

        composeRule.setContent {
            NewSessionRepoBottomSheet(
                currentCwd = "/var/home/brad/repos",
                knownCwds = listOf("/var/home/brad/repos"),
                activeAgentId = "omp",
                onStartInCwd = {},
                onDismiss = {},
                onLoadLaunchTargets = { targets },
                onSmartLaunch = { hostId, agentId, cwd ->
                    launches.add(Triple(hostId, agentId, cwd))
                    Result.success(
                        FleetLaunchResultUi(
                            isSelf = false,
                            hostId = hostId.orEmpty(),
                            hostName = "mac-studio",
                            hostWebUrl = "https://mac.ts.net",
                            hostWsUrl = "wss://mac.ts.net/ws",
                            agentId = agentId.orEmpty(),
                            sessionId = "s-1",
                            cwd = cwd,
                            waking = false,
                        ),
                    )
                },
            )
        }
        composeRule.waitForIdle()
        // 1. Selecting a remote host with only a single agent reconciles away local "omp" -> "claude".
        composeRule.onNodeWithText("mac-studio").performScrollTo().performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Start").performScrollTo().performClick()
        composeRule.waitUntil(timeoutMillis = 3_000) { launches.size == 1 }
        assertEquals(Triple("mac-studio", "claude", "/Users/brad/code"), launches[0])

        // 2. Switching back to linux-box restores "omp", then selecting a mac-only Project chip reconciles to "claude".
        composeRule.onNodeWithText("linux-box (this)").performScrollTo().performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText("mac-app · mac-studio").performScrollTo().performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Start").performScrollTo().performClick()
        composeRule.waitUntil(timeoutMillis = 3_000) { launches.size == 2 }
        assertEquals(Triple("mac-studio", "claude", "/Users/brad/code/mac-app"), launches[1])
    }
}
