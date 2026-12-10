package cc.westness.redstart

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.RedstartTheme
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import uniffi.redstart_core.ConfigOptionChoice
import uniffi.redstart_core.ConfigOptionInfo
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.SlashCommandInfo

@RunWith(RobolectricTestRunner::class)
class RedstartUiTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun statusStripPinsThinkingPillToLeadingEdge() {
        val modelOpt = ConfigOptionInfo(
            id = "model",
            name = "Model",
            category = "model",
            currentValue = "llama-primary",
            options = listOf(
                ConfigOptionChoice("llama-primary", "llama-primary", null),
                ConfigOptionChoice("qwen-coder", "qwen-coder", null),
            ),
        )
        var clickedOption: ConfigOptionInfo? = null

        composeRule.setContent {
            RedstartTheme {
                TuiStatusStrip(
                    activityLabel = "Thinking…",
                    configOptions = listOf(modelOpt),
                    usedTokens = 16_000u,
                    maxTokens = 81_000u,
                    sessionCostAmount = 0.04,
                    sessionCostCurrency = "USD",
                    onSelectConfig = { clickedOption = it },
                )
            }
        }

        val thinkingNode = composeRule.onNodeWithText("Thinking…").assertIsDisplayed()
        val modelChip = composeRule.onNodeWithText("llama-primary").assertIsDisplayed()
        composeRule.onNodeWithText("16k/81k · 65k left · \$0.04").assertIsDisplayed()

        val thinkingBounds = thinkingNode.getUnclippedBoundsInRoot()
        val chipBounds = modelChip.getUnclippedBoundsInRoot()
        assertTrue(
            "Thinking… pill should stay pinned to the left of config chips",
            thinkingBounds.left < chipBounds.left,
        )

        modelChip.performClick()
        assertEquals("model", clickedOption?.id)
    }

    @Test
    fun toolCallCardExpandsAndShowsDetailOnTap() {
        val tool = TimelineItem.Tool(
            id = "t-1",
            toolCallId = "1",
            title = "cargo test",
            kind = "execute",
            status = "completed",
            detail = "test result: ok. 12 passed",
        )

        composeRule.setContent {
            RedstartTheme {
                ToolCallCard(tool)
            }
        }

        composeRule.onNodeWithText("cargo test").assertIsDisplayed()
        composeRule.onNodeWithText("test result: ok. 12 passed").assertDoesNotExist()

        composeRule.onNodeWithText("cargo test").performClick()
        composeRule.onNodeWithText("test result: ok. 12 passed").assertIsDisplayed()
    }

    @Test
    fun permissionCardInvokesApproveCallback() {
        val optAllow = PermissionOption(optionId = "allow_once", name = "Allow once", kind = "allow_once")
        val item = TimelineItem.Permission(
            id = "p-7",
            requestId = 7u,
            title = "Run git push origin main",
            options = listOf(optAllow),
        )
        var chosenId: String? = null

        composeRule.setContent {
            RedstartTheme {
                PermissionRequestCard(
                    item = item,
                    onRespond = { _, opt, _ -> chosenId = opt?.optionId },
                )
            }
        }

        composeRule.onNodeWithText("Run git push origin main").assertIsDisplayed()
        composeRule.onNodeWithText("Allow once").performClick()
        assertEquals("allow_once", chosenId)
    }

    @Test
    fun aboutSheetDisplaysVersionAndProjectLinks() {
        var openedUrl: String? = null
        var openedLicenses = false
        composeRule.setContent {
            RedstartTheme {
                AboutSheetContent(
                    versionName = "0.1.0",
                    birdDrawableRes = R.drawable.ic_redstart_bird_dark,
                    onOpenUrl = { openedUrl = it },
                    onOpenLicenses = { openedLicenses = true },
                )
            }
        }

        composeRule.onNodeWithText("Redstart").assertIsDisplayed()
        composeRule.onNodeWithText("Version 0.1.0").assertIsDisplayed()
        composeRule.onNodeWithText("redstart.westness.cc").assertIsDisplayed()
        composeRule.onNodeWithText("Project Website").performScrollTo().performClick()
        assertEquals("https://redstart.westness.cc", openedUrl)
        composeRule.onNodeWithText("Open Source Licenses").performScrollTo().performClick()
        assertTrue(openedLicenses)
    }

    @Test
    fun ossLicensesContentSwitchesBetweenRustAndAndroidTabs() {
        val catalog = OssCatalog(
            rust = listOf(OssNotice("tokio", "1.54.1", "MIT", "https://tokio.rs")),
            android = listOf(OssNotice("androidx.compose.material3:material3", "1.3.2", "Apache-2.0", "")),
        )
        composeRule.setContent {
            RedstartTheme {
                OssLicensesContent(catalog = catalog, onOpenUrl = {})
            }
        }

        composeRule.onNodeWithText("tokio").assertIsDisplayed()
        composeRule.onNodeWithText("Android (1)").performClick()
        composeRule.onNodeWithText("androidx.compose.material3:material3").assertIsDisplayed()
    }

    @Test
    fun connectionSettingsContentShowsLanHostsAndConnects() {
        val host = DiscoveredLanHost("my-host", "wss://my-host.tail12345.ts.net:8444/acp", "/repos")
        var selectedHost: DiscoveredLanHost? = null
        composeRule.setContent {
            RedstartTheme {
                ConnectionSettingsContent(
                    url = "",
                    cwd = "/repos",
                    additionalDirs = "",
                    discoveredHosts = listOf(host),
                    onUrlChange = {},
                    onCwdChange = {},
                    onAdditionalDirsChange = {},
                    onConnect = {},
                    onScanQr = {},
                    onSelectDiscoveredHost = { selectedHost = it },
                )
            }
        }

        composeRule.onNodeWithText("Connection Settings").assertIsDisplayed()
        composeRule.onNodeWithText("Nearby on LAN").assertIsDisplayed()
        composeRule.onNodeWithText("my-host").performClick()
        assertEquals(host, selectedHost)
    }

    @Test
    fun agentMessageShowsTurnStatsAndCopyAction() {
        val msg = TimelineItem.Chat(
            id = "a-1",
            sender = "Agent",
            body = "All tests are green.",
            thought = "Checking test output...",
            thoughtDurationMs = 62_000L,
            stats = TurnStats(
                durationMs = 4200L,
                thoughtTokens = 180,
                outputTokens = 240,
                toolCalls = 2,
            ),
        )
        composeRule.setContent {
            RedstartTheme {
                ChatMessageCard(msg)
            }
        }

        composeRule.onNodeWithText("Thought for 1m 2s").assertIsDisplayed()
        composeRule.onNodeWithText("All tests are green.").assertIsDisplayed()
        composeRule.onNodeWithText("4.2s · ~180 think · ~240 out · 2 tools").assertIsDisplayed()
    }

    @Test
    fun filterSlashCommandsNormalizesMissingSlashAndHidesAfterSpace() {
        val commands = listOf(
            SlashCommandInfo(name = "compact", description = "Compact context"),
            SlashCommandInfo(name = "/plan", description = "Plan work"),
            SlashCommandInfo(name = "grill-me", description = "Interview plan"),
        )
        val all = filterSlashCommands("/", commands)
        assertEquals(listOf("/compact", "/plan", "/grill-me"), all.map { it.name })

        val partial = filterSlashCommands("/co", commands)
        assertEquals(listOf("/compact"), partial.map { it.name })

        val afterSpace = filterSlashCommands("/compact now", commands)
        assertTrue(afterSpace.isEmpty())
    }

    @Test
    fun conversationLoadingShimmerRendersBottomAnchoredSkeleton() {
        composeRule.setContent {
            RedstartTheme {
                Box(modifier = Modifier.size(width = 360.dp, height = 800.dp)) {
                    ConversationLoadingShimmer()
                }
            }
        }
        val rootBounds = composeRule.onNodeWithContentDescription("Loading conversation").assertIsDisplayed().getUnclippedBoundsInRoot()
        val firstBounds = composeRule.onNodeWithTag("shimmerFirstBlock").getUnclippedBoundsInRoot()
        assertTrue(
            "Shimmer skeleton should be anchored toward the bottom of the viewport, got top=${firstBounds.top} in root=$rootBounds",
            firstBounds.top > rootBounds.top + 24.dp,
        )
    }
}
