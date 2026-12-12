package cc.westness.redstart

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.util.concurrent.atomic.AtomicLong

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WorktreeSessionsTest {

    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    private fun sampleWorktree(
        isDirty: Boolean = false,
        isMerged: Boolean = true,
        ahead: Int = 0,
    ) = WorktreeInfoUi(
        path = "/repos/.redstart-worktrees/demo/feat-oauth",
        mainRepoPath = "/repos/demo",
        branch = "feat/oauth",
        headSha = "1234567",
        isMain = false,
        isManaged = true,
        isDirty = isDirty,
        isMerged = isMerged,
        baseRef = "main",
        ahead = ahead,
        behind = 0,
        locked = false,
        prunable = false,
    )

    @Test
    fun parsesWorktreeJsonAndMatchesNestedPaths() {
        val raw = JSONObject(
            """
            {
              "is_repo": true,
              "main_repo_path": "/repos/demo",
              "default_base_ref": "main",
              "worktrees": [
                {
                  "path": "/repos/demo",
                  "main_repo_path": "/repos/demo",
                  "branch": "main",
                  "head_sha": "aaaaaaa",
                  "is_main": true,
                  "is_managed": false,
                  "is_dirty": false,
                  "is_merged": false,
                  "base_ref": "main",
                  "ahead": 0,
                  "behind": 0,
                  "locked": false,
                  "prunable": false
                },
                {
                  "path": "/repos/.redstart-worktrees/demo/feat-oauth",
                  "main_repo_path": "/repos/demo",
                  "branch": "feat/oauth",
                  "head_sha": "1234567",
                  "is_main": false,
                  "is_managed": true,
                  "is_dirty": false,
                  "is_merged": true,
                  "base_ref": "main",
                  "ahead": 0,
                  "behind": 0,
                  "locked": false,
                  "prunable": false
                }
              ]
            }
            """.trimIndent(),
        )

        val parsed = WorktreeClient.parseWorktreeListResult(raw)
        assertTrue(parsed.isRepo)
        assertEquals("main", parsed.defaultBaseRef)
        assertEquals(2, parsed.worktrees.size)

        val matchedExact = WorktreeLogic.findWorktreeForCwd(parsed.worktrees, "/repos/.redstart-worktrees/demo/feat-oauth/")
        assertEquals("feat/oauth", matchedExact?.branch)
        val matchedNested = WorktreeLogic.findWorktreeForCwd(parsed.worktrees, "/repos/.redstart-worktrees/demo/feat-oauth/src")
        assertEquals("feat/oauth", matchedNested?.branch)
        assertNull(WorktreeLogic.findWorktreeForCwd(parsed.worktrees, "/repos/demo"))

        assertEquals(WorktreeStatusTone.MERGED, WorktreeLogic.formatStatus(sampleWorktree(isMerged = true)).tone)
        assertEquals(WorktreeStatusTone.DIRTY, WorktreeLogic.formatStatus(sampleWorktree(isDirty = true)).tone)
        assertEquals("+2", WorktreeLogic.formatStatus(sampleWorktree(isMerged = false, ahead = 2)).label)

        val hostSwitched = SessionLifecycleReducers.applyConnectStart(
            current = RedstartUiState(worktrees = parsed.worktrees),
            trimmedUrl = "wss://other.ts.net/ws",
            cwd = "/other",
            token = null,
            hostName = "other",
            isAutoReconnect = false,
            switchingTarget = true,
            switchingHost = true,
        )
        assertTrue(hostSwitched.worktrees.isEmpty())
    }

    @Test
    fun worktreeDrawerBadgeAndCleanupDialogRenderAndConfirm() {
        var cleanedClicked = false
        var confirmedFlags: Triple<Boolean, Boolean, Boolean>? = null
        val wt = sampleWorktree(isDirty = false, isMerged = true)

        composeRule.setContent {
            androidx.compose.foundation.layout.Column {
                WorktreeSessionBadgeRow(worktree = wt, onCleanup = { cleanedClicked = true })
                WorktreeCleanupDialog(
                    worktree = wt,
                    sessionId = "sess-1",
                    isBusy = false,
                    errorMessage = null,
                    onConfirm = { del, force, arch -> confirmedFlags = Triple(del, force, arch) },
                    onDismiss = {},
                )
            }
        }

        composeRule.onNodeWithText("Merged").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Clean up worktree").performClick()
        assertTrue(cleanedClicked)

        composeRule.onNodeWithText("Clean Up Worktree").assertIsDisplayed()
        composeRule.onNodeWithText("Remove").performClick()
        assertEquals(Triple(true, false, true), confirmedFlags)
    }

    @Test
    fun lockedWorktreeDialogShowsLockedWarning() {
        val wt = sampleWorktree(isDirty = false, isMerged = true).copy(locked = true)
        composeRule.setContent {
            WorktreeCleanupDialog(
                worktree = wt,
                sessionId = "sess-locked",
                isBusy = false,
                errorMessage = null,
                onConfirm = { _, _, _ -> },
                onDismiss = {},
            )
        }
        composeRule.onNodeWithText("Warning: this worktree is locked. Unlock it or enable force remove.")
            .assertIsDisplayed()
    }

    @Test
    fun coordinatorRollsBackOrphanedWorktreeOnSessionStartFailure() = runBlocking {
        val wt = sampleWorktree()
        val state = MutableStateFlow(
            RedstartUiState(activeHostId = "host-a", url = "wss://host-a.ts.net/ws", isConnected = true, cwd = "/repos/demo"),
        )
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val cleanedPaths = mutableListOf<Pair<String, String?>>()
        val coord = WorktreeCoordinator(
            scope = scope,
            stateFlow = state,
            onStartNewSessionInCwd = { Result.failure(IllegalStateException("agent rejected session/new")) },
            onRefreshWorkspace = {},
            currentEpoch = { 1L },
            api = WorktreeApi(
                fetchAll = { _, _, _ -> emptyList() },
                create = { _, _, _, _, _ -> Result.success(wt) },
                cleanup = { _, _, path, mainRepo, _, _, _ ->
                    cleanedPaths.add(path to mainRepo)
                    Result.success(WorktreeCleanupResultUi(path, wt.mainRepoPath, wt.branch, true))
                },
            ),
        )
        val res = coord.createAndStartSession("/repos/demo", "feat/oauth", "main")
        assertTrue(res.isFailure)
        assertEquals(listOf(wt.path to wt.mainRepoPath), cleanedPaths)
        assertTrue(state.value.worktrees.isEmpty())
        scope.cancel()
    }

    @Test
    fun coordinatorGuardsHostAndUrlSwitchesAndSurfacesBranchWarning() = runBlocking {
        val wt = sampleWorktree()
        val epoch = AtomicLong(1L)
        val state = MutableStateFlow(
            RedstartUiState(
                activeHostId = "host-a",
                url = "wss://host-a.ts.net/ws",
                isConnected = true,
                cwd = wt.path,
                worktrees = listOf(wt),
            ),
        )
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val enteredCreate = CompletableDeferred<Unit>()
        val gate = CompletableDeferred<Unit>()
        val startedCwds = mutableListOf<String>()
        val rolledBack = mutableListOf<String>()
        val coord = WorktreeCoordinator(
            scope = scope,
            stateFlow = state,
            onStartNewSessionInCwd = { cwd ->
                startedCwds.add(cwd)
                Result.success("sess-new")
            },
            onRefreshWorkspace = {},
            currentEpoch = epoch::get,
            api = WorktreeApi(
                fetchAll = { _, _, _ -> emptyList() },
                create = { _, _, _, _, _ ->
                    enteredCreate.complete(Unit)
                    runBlocking { gate.await() }
                    Result.success(wt)
                },
                cleanup = { _, _, path, mainRepo, _, _, _ ->
                    rolledBack.add("$path|$mainRepo")
                    Result.success(
                        WorktreeCleanupResultUi(
                            removedPath = path,
                            mainRepoPath = wt.mainRepoPath,
                            deletedBranch = null,
                            pruned = true,
                            branchDeleteWarning = "Branch 'feat/oauth' was kept: not merged",
                        ),
                    )
                },
            ),
        )

        // Start create on Host A, wait until HTTP create is in flight, then switch to Host B.
        val createJob = async(Dispatchers.Default) {
            coord.createAndStartSession("/repos/demo", "feat/oauth", "main")
        }
        enteredCreate.await()
        epoch.incrementAndGet()
        state.value = state.value.copy(activeHostId = "host-b", url = "wss://host-b.ts.net/ws", cwd = "/host-b")
        coord.cancelAndReset()
        gate.complete(Unit)
        val createRes = createJob.await()
        assertTrue(createRes.isFailure)
        assertTrue("must not start session on Host B", startedCwds.isEmpty())
        assertTrue("Host B worktrees must remain empty", state.value.worktrees.isEmpty())
        assertEquals(1, rolledBack.size)

        // Verify cleanup passes mainRepoPath and surfaces branchDeleteWarning on active host.
        state.value = state.value.copy(worktrees = listOf(wt), cwd = wt.path)
        val cleanRes = coord.cleanup(wt, deleteBranch = true, force = false, archiveSessionId = "s-1")
        assertTrue(cleanRes.isSuccess)
        assertFalse(state.value.worktrees.any { it.path == wt.path })
        assertTrue(state.value.bannerMessage.orEmpty().contains("Branch 'feat/oauth' was kept"))
        scope.cancel()
    }

    @Test
    fun newSessionSheetRecentDirectoryTapSelectsRepoInWorktreeModeWithoutStartingPlainSession() {
        var plainStarted: String? = null
        var dismissed = false
        val probed = mutableListOf<String>()
        composeRule.setContent {
            NewSessionRepoBottomSheet(
                currentCwd = "/repos/alpha",
                knownCwds = listOf("/repos/alpha", "/repos/beta"),
                initialWorktreeMode = true,
                onStartInCwd = { plainStarted = it },
                onDismiss = { dismissed = true },
                onProbeWorktrees = { cwd ->
                    probed.add(cwd)
                    WorktreeListResultUi(
                        isRepo = true,
                        mainRepoPath = cwd,
                        defaultBaseRef = if (cwd.endsWith("beta")) "develop" else "main",
                        worktrees = emptyList(),
                    )
                },
                onCreateWorktree = { _, _, _, _ -> Result.success(sampleWorktree()) },
            )
        }
        composeRule.onNodeWithText("beta").performScrollTo().performClick()
        composeRule.waitForIdle()
        assertNull("must not start a plain session when tapping recent dir in worktree mode", plainStarted)
        assertFalse("must not dismiss sheet when selecting recent dir in worktree mode", dismissed)

        // Verify pure base-ref auto-fill updates across repo switches without clobbering manual edits.
        val repoA = WorktreeListResultUi(true, "/repos/alpha", "main", emptyList())
        val repoB = WorktreeListResultUi(true, "/repos/beta", "develop", emptyList())
        val nonRepo = WorktreeListResultUi(false, null, null, emptyList())
        val (base1, auto1) = resolveAutoBaseRefUpdate(repoA, "", "")
        assertEquals("main", base1)
        val (base2, auto2) = resolveAutoBaseRefUpdate(repoB, base1, auto1)
        assertEquals("develop", base2)
        val (base3, auto3) = resolveAutoBaseRefUpdate(repoA, "custom/ref", auto2)
        assertEquals("custom/ref", base3)
        val (base4, _) = resolveAutoBaseRefUpdate(nonRepo, base2, auto2)
        assertEquals("", base4)
        assertEquals("develop", auto3)
    }

    @Test
    fun cleanupDialogHostIgnoresStaleCompletionAcrossTargetChangeAndReopen() {
        val wt1 = sampleWorktree()
        val wt2 = sampleWorktree().copy(
            path = "/repos/.redstart-worktrees/demo/fix-auth",
            branch = "fix/auth",
        )
        val target1 = WorktreeCleanupTarget(wt1, "sess-1")
        val target2 = WorktreeCleanupTarget(wt2, "sess-2")
        var currentTarget by mutableStateOf<WorktreeCleanupTarget?>(target1)
        var dismissCount = 0
        val calls = mutableListOf<String>()
        val deferredByPath = mutableMapOf<String, CompletableDeferred<Result<WorktreeCleanupResultUi>>>()

        composeRule.setContent {
            WorktreeCleanupDialogHost(
                cleanupTarget = currentTarget,
                onCleanup = { target, _, _, _ ->
                    calls.add(target.worktree.path)
                    deferredByPath.getOrPut(target.worktree.path) { CompletableDeferred() }.await()
                },
                onDismissCleanup = {
                    dismissCount += 1
                    currentTarget = null
                },
            )
        }

        // 1. Start cleanup for wt1; button switches to busy and ignores extra clicks.
        composeRule.onNodeWithText("Remove").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Removing…").assertIsDisplayed().assertIsNotEnabled()
        assertEquals(listOf(wt1.path), calls)

        // 2. Host switch / Hands-Free Mode clears dialog, then user opens wt2 and starts its cleanup.
        composeRule.runOnUiThread { currentTarget = null }
        composeRule.waitForIdle()
        composeRule.runOnUiThread { currentTarget = target2 }
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Remove").assertIsEnabled().performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Removing…").assertIsDisplayed().assertIsNotEnabled()
        assertEquals(listOf(wt1.path, wt2.path), calls)

        // 3. Stale wt1 cleanup finishes successfully: must NOT dismiss or unlock wt2's active dialog.
        deferredByPath.getValue(wt1.path).complete(
            Result.success(WorktreeCleanupResultUi(wt1.path, wt1.mainRepoPath, wt1.branch, true)),
        )
        composeRule.waitForIdle()
        assertEquals("stale wt1 success must not dismiss wt2", 0, dismissCount)
        assertEquals(target2, currentTarget)
        composeRule.onNodeWithText("Removing…").assertIsDisplayed().assertIsNotEnabled()

        // 4. wt2's own cleanup finishes: now the active dialog dismisses cleanly.
        deferredByPath.getValue(wt2.path).complete(
            Result.success(WorktreeCleanupResultUi(wt2.path, wt2.mainRepoPath, wt2.branch, true)),
        )
        composeRule.waitForIdle()
        assertEquals(1, dismissCount)
        assertNull(currentTarget)
    }

    @Test
    fun cleanupDialogHostIgnoresStaleFailureAfterSameTargetReopened() {
        val wt1 = sampleWorktree()
        val target1 = WorktreeCleanupTarget(wt1, "sess-1")
        var currentTarget by mutableStateOf<WorktreeCleanupTarget?>(target1)
        val firstRun = CompletableDeferred<Result<WorktreeCleanupResultUi>>()
        var attempt = 0

        composeRule.setContent {
            WorktreeCleanupDialogHost(
                cleanupTarget = currentTarget,
                onCleanup = { _, _, _, _ ->
                    attempt += 1
                    if (attempt == 1) firstRun.await()
                    else Result.success(WorktreeCleanupResultUi(wt1.path, wt1.mainRepoPath, wt1.branch, true))
                },
                onDismissCleanup = { currentTarget = null },
            )
        }

        // Start wt1 cleanup, dismiss via external state reset, then reopen the exact same target.
        composeRule.onNodeWithText("Remove").performClick()
        composeRule.waitForIdle()
        composeRule.runOnUiThread { currentTarget = null }
        composeRule.waitForIdle()
        composeRule.runOnUiThread { currentTarget = target1 }
        composeRule.waitForIdle()

        // First run fails after reopen: stale error must not appear in reopened dialog.
        firstRun.complete(Result.failure(IllegalStateException("stale host A timeout")))
        composeRule.waitForIdle()
        assertTrue(
            "stale error must not leak into reopened dialog",
            composeRule.onAllNodesWithText("stale host A timeout").fetchSemanticsNodes().isEmpty(),
        )
        composeRule.onNodeWithText("Remove").assertIsDisplayed().assertIsEnabled()
    }
}
