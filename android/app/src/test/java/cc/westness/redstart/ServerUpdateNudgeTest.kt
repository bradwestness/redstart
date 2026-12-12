package cc.westness.redstart

import android.content.Context
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import cc.westness.redstart.ui.theme.RedstartTheme
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class ServerUpdateNudgeTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    private fun evalCtx(
        availableUpdate: ServerUpdateNudgeInfo? = ServerUpdateNudgeInfo("0.3.1", "0.3.0"),
        isUpdatingServer: Boolean = false,
        isGenerating: Boolean = false,
        isHandsFreeMode: Boolean = false,
        anchors: Set<NudgeId> = setOf(NudgeId.HOST_SWITCHER, NudgeId.HANDS_FREE_MODE),
    ) = NudgeEvaluationContext(
        isConnected = true,
        isGenerating = isGenerating,
        isHandsFreeMode = isHandsFreeMode,
        isListening = false,
        hasActiveOverlay = false,
        hasPendingInteraction = false,
        hasDraftText = false,
        hasWorkspaceFiles = false,
        hasSlashCommands = false,
        itemCount = 2,
        hasDiagramItem = false,
        dirtyGitFileCount = 0,
        availableAnchors = anchors,
        nowMs = 100_000L,
        availableServerUpdate = availableUpdate,
        isUpdatingServer = isUpdatingServer,
    )

    @Test
    fun releaseUpdateNudgePrioritizesNewTagSkipsDismissedTagAndResurfacesOnNextTag() {
        val basePrefs = NudgePrefsSnapshot(enabled = true, syncedFromHost = true)

        val picked = FeatureNudgeStore.selectNextActiveCoachMark(basePrefs, evalCtx(), 0L)
        assertTrue(picked is ActiveCoachMark.ServerUpdate)
        assertEquals("0.3.1", (picked as ActiveCoachMark.ServerUpdate).info.latestVersion)

        // Suppressed during active turns, Hands-Free Mode, or ongoing update.
        assertNull(FeatureNudgeStore.selectNextActiveCoachMark(basePrefs, evalCtx(isGenerating = true), 0L))
        assertNull(FeatureNudgeStore.selectNextActiveCoachMark(basePrefs, evalCtx(isHandsFreeMode = true), 0L))
        assertNull(
            FeatureNudgeStore.selectNextActiveCoachMark(
                basePrefs,
                evalCtx(isUpdatingServer = true, anchors = setOf(NudgeId.HOST_SWITCHER)),
                0L,
            ),
        )

        // Dismissed for 0.3.1 -> falls through to regular feature tips.
        val dismissedPrefs = basePrefs.copy(dismissedUpdateVersion = "0.3.1")
        val fallback = FeatureNudgeStore.selectNextActiveCoachMark(dismissedPrefs, evalCtx(), 0L)
        assertTrue(fallback is ActiveCoachMark.FeatureTip)

        // Newer tag 0.3.2 -> re-surfaces release update nudge!
        val nextTag = FeatureNudgeStore.selectNextActiveCoachMark(
            dismissedPrefs,
            evalCtx(availableUpdate = ServerUpdateNudgeInfo("0.3.2", "0.3.0")),
            0L,
        )
        assertTrue(nextTag is ActiveCoachMark.ServerUpdate)
        assertEquals("0.3.2", (nextTag as ActiveCoachMark.ServerUpdate).info.latestVersion)
    }

    @Test
    fun hostSwitcherNudgeOnlySurfacesInMultiHostSetups() {
        val prefs = NudgePrefsSnapshot(enabled = true, syncedFromHost = true)
        val singleHostCtx = evalCtx(
            availableUpdate = null,
            anchors = setOf(NudgeId.HOST_SWITCHER),
        ).copy(hasMultipleHosts = false)
        assertNull(FeatureNudgeStore.selectNextEligibleNudge(prefs, singleHostCtx, 0L))

        val multiHostCtx = singleHostCtx.copy(hasMultipleHosts = true)
        val picked = FeatureNudgeStore.selectNextEligibleNudge(prefs, multiHostCtx, 0L)
        assertEquals(NudgeId.HOST_SWITCHER, picked?.id)
    }

    @Test
    fun controllerPersistsAndSyncsDismissedUpdateVersionAndClearsOnReset() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val prefs = context.getSharedPreferences("server_update_nudge_test", Context.MODE_PRIVATE)
        prefs.edit().clear().commit()
        val pushed = mutableListOf<Map<String, String>>()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        try {
            val controller = FeatureNudgeController(
                store = prefs,
                scope = scope,
                pushPrefs = { pushed.add(it) },
                ioDispatcher = Dispatchers.Unconfined,
            )

            controller.dismissUpdateVersion("v0.3.1", nowMs = 50_000L)
            assertEquals("0.3.1", controller.prefs.value.dismissedUpdateVersion)
            assertEquals(mapOf("dismissed_update_version" to "0.3.1"), pushed.last())

            // Reload from synced prefs map applies valid version and ignores invalid values.
            prefs.edit().apply {
                FeatureNudgeStore.applySyncedPrefsMap(
                    mapOf("dismissed_update_version" to "0.3.2-beta.1"),
                    this,
                )
            }.commit()
            controller.reloadFromLocalCache(markSynced = true)
            assertEquals("0.3.2-beta.1", controller.prefs.value.dismissedUpdateVersion)

            controller.resetAll()
            assertEquals("", controller.prefs.value.dismissedUpdateVersion)
            assertEquals("", pushed.last()["dismissed_update_version"])
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun coachMarkHostRendersUpdateCardAndDispatchesUpdateNowAndLater() {
        val registry = NudgeAnchorRegistry()
        registry.update(NudgeId.HOST_SWITCHER, Rect(12f, 16f, 64f, 68f))
        var triggeredVersion: String? = null
        var dismissedVersion: String? = null

        composeRule.mainClock.autoAdvance = false
        composeRule.setContent {
            RedstartTheme {
                Box(modifier = Modifier.size(360.dp, 640.dp)) {
                    FeatureNudgeCoachMarkHost(
                        prefs = NudgePrefsSnapshot(enabled = true, syncedFromHost = true),
                        evalContext = evalCtx(anchors = setOf(NudgeId.HOST_SWITCHER)),
                        anchorRegistry = registry,
                        lastDismissedAtMs = 0L,
                        onDismiss = {},
                        onDisableTips = {},
                        onDismissUpdateVersion = { dismissedVersion = it },
                        onTriggerServerUpdate = { triggeredVersion = it },
                    )
                }
            }
        }

        composeRule.mainClock.advanceTimeBy(450L)
        composeRule.waitForIdle()

        composeRule.onNodeWithText("Update available: v0.3.1").assertIsDisplayed()
        composeRule.onNodeWithText("Update now").assertIsDisplayed().performClick()
        assertEquals("0.3.1", triggeredVersion)

        composeRule.onNodeWithText("Later").assertIsDisplayed().performClick()
        assertEquals("0.3.1", dismissedVersion)
    }
}
