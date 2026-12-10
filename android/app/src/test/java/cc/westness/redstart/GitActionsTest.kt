package cc.westness.redstart

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.ServerSocket
import java.util.Collections
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

@RunWith(RobolectricTestRunner::class)
class GitActionsTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun safeRemoteActionUrlAllowsHttpsAndLoopbackHttpOnly() {
        assertTrue(isSafeRemoteActionUrl("https://github.com/acme/repo/pull/new/feat/x"))
        assertTrue(isSafeRemoteActionUrl("https://gitlab.example.com/acme/repo/-/merge_requests/new"))
        assertTrue(isSafeRemoteActionUrl("http://127.0.0.1:3000/acme/repo/compare/main...feat"))
        assertTrue(isSafeRemoteActionUrl("http://localhost:8080/pr"))
        assertFalse(isSafeRemoteActionUrl("http://evil.example/pr"))
        assertFalse(isSafeRemoteActionUrl("javascript:alert(1)"))
        assertFalse(isSafeRemoteActionUrl("https://user:pass@github.com/acme/repo/pull/new/x"))
        assertFalse(isSafeRemoteActionUrl(""))
    }

    @Test
    fun parseRepoMetaAndActionResultFiltersUnsafeUrls() {
        val metaJson = JSONObject(
            """
            {
              "is_repo": true,
              "repo_root": "/repos/demo",
              "branch": "feat/quick",
              "detached": false,
              "upstream": "origin/feat/quick",
              "remotes": ["origin"],
              "ahead": 2,
              "behind": 1,
              "branches": [
                {"name": "main", "is_current": false, "upstream": "origin/main", "ahead": 0, "behind": 0},
                {"name": "feat/quick", "is_current": true, "upstream": "origin/feat/quick", "ahead": 2, "behind": 1}
              ],
              "stashes": [
                {"ref_name": "stash@{0}", "index": 0, "message": "WIP demo", "age": "2 minutes ago"}
              ],
              "staged_count": 1,
              "unstaged_count": 2,
              "untracked_count": 0
            }
            """.trimIndent(),
        )
        val meta = GitActionsClient.parseRepoMeta(metaJson)
        assertTrue(meta.isRepo)
        assertEquals("feat/quick", meta.branch)
        assertEquals(2, meta.branches.size)
        assertEquals(1, meta.stashes.size)
        assertEquals("stash@{0}", meta.stashes.first().refName)

        val actionJson = JSONObject(
            """
            {
              "ok": true,
              "action": "sync:push",
              "summary": "Pushed commits to remote.",
              "output": "",
              "remote_urls": [
                {"url": "https://github.com/acme/repo/pull/new/feat/quick", "label": "Create Pull Request"},
                {"url": "javascript:alert(1)", "label": "Bad"}
              ]
            }
            """.trimIndent(),
        )
        val result = GitActionsClient.parseActionResult(actionJson)
        assertEquals(1, result.remoteUrls.size)
        assertEquals("Create Pull Request", result.remoteUrls.first().label)
    }

    @Test
    fun quickActionsBarStageDiscardConfirmAndPushPrBannerWork() {
        val stagedPaths = mutableListOf<String>()
        val discardedPaths = mutableListOf<String>()
        val refreshCount = AtomicInteger(0)

        val fakeApi = GitActionsApi(
            fetchMeta = { _, _, _ ->
                Result.success(
                    GitRepoMetaUi(
                        isRepo = true,
                        repoRoot = "/repos/demo",
                        branch = "feat/quick",
                        detached = false,
                        upstream = null,
                        remotes = listOf("origin"),
                        ahead = 2,
                        behind = 1,
                        branches = listOf(GitBranchEntryUi("feat/quick", true, null, 2, 1)),
                        stashes = emptyList(),
                        stagedCount = 0,
                        unstagedCount = 1,
                        untrackedCount = 0,
                    ),
                )
            },
            stage = { _, _, _, paths, _ ->
                stagedPaths.addAll(paths)
                Result.success(GitActionResultUi(true, "stage", "Staged src/main.rs.", "", emptyList()))
            },
            discard = { _, _, _, paths ->
                discardedPaths.addAll(paths)
                Result.success(GitActionResultUi(true, "discard", "Discarded src/main.rs.", "", emptyList()))
            },
            sync = { _, _, _, action, _, setUpstream, confirmed ->
                assertEquals("push", action)
                assertTrue(setUpstream)
                assertTrue(confirmed)
                Result.success(
                    GitActionResultUi(
                        ok = true,
                        action = "sync:push",
                        summary = "Pushed commits to remote.",
                        output = "",
                        remoteUrls = listOf(
                            RemoteActionUrlUi(
                                url = "https://github.com/acme/repo/pull/new/feat/quick",
                                label = "Create Pull Request",
                            ),
                        ),
                    ),
                )
            },
        )

        val host = GitActionsHost(
            wsUrl = "ws://127.0.0.1:9999/acp",
            token = null,
            cwd = "/repos/demo",
            onRefresh = { refreshCount.incrementAndGet() },
            api = fakeApi,
        )
        val status = GitStatusUi(
            isRepo = true,
            branch = "feat/quick",
            ahead = 2,
            behind = 1,
            files = listOf(
                GitFileChangeUi(
                    path = "src/main.rs",
                    status = "M",
                    staged = false,
                    added = 4,
                    removed = 1,
                    worktreeStatus = "M",
                ),
            ),
        )

        composeRule.setContent {
            MaterialTheme {
                GitChangesTab(
                    gitStatus = status,
                    onOpenDiff = {},
                    gitActionsHost = host,
                )
            }
        }

        // Quick actions bar shows counts and stage triggers backend call + refresh.
        composeRule.onNodeWithText("Pull 1").assertIsDisplayed()
        composeRule.onNodeWithText("Push 2").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Stage file").performClick()
        composeRule.waitUntil(3000) { stagedPaths.size == 1 && refreshCount.get() == 1 }
        assertEquals("src/main.rs", stagedPaths.first())

        // Discard requires explicit confirmation before executing.
        composeRule.onNodeWithContentDescription("Discard changes").performClick()
        composeRule.onNodeWithText("Discard changes?").assertIsDisplayed()
        assertTrue(discardedPaths.isEmpty())
        composeRule.onNodeWithText("Discard").performClick()
        composeRule.waitUntil(3000) { discardedPaths.size == 1 }
        assertEquals("src/main.rs", discardedPaths.first())

        // Push requires confirmation and surfaces forge PR link on completion.
        composeRule.onNodeWithText("Push 2").performClick()
        composeRule.waitUntil(3000) {
            runCatching { composeRule.onNodeWithText("Push to Remote?").assertIsDisplayed(); true }.getOrDefault(false)
        }
        composeRule.onNodeWithText("Push").performClick()
        composeRule.waitUntil(3000) {
            runCatching { composeRule.onNodeWithText("Create Pull Request").assertIsDisplayed(); true }.getOrDefault(false)
        }
    }

    @Test
    fun allStagedRepoSectionShowsUnstageAllAndUnstageRowActionsWithoutDiscard() {
        val stagedFile = GitFileChangeUi(
            path = "src/lib.rs",
            status = "M",
            staged = true,
            added = 3,
            removed = 1,
            indexStatus = "M",
            worktreeStatus = null,
        )
        val untrackedFile = GitFileChangeUi(
            path = "notes.txt",
            status = "??",
            staged = false,
            added = 1,
            removed = 0,
            indexStatus = null,
            worktreeStatus = "?",
        )
        val partiallyStaged = GitFileChangeUi(
            path = "src/partial.rs",
            status = "MM",
            staged = true,
            added = 2,
            removed = 0,
            indexStatus = "M",
            worktreeStatus = "M",
        )

        val allStagedSections = groupGitChangeSections(listOf(stagedFile))
        assertEquals(1, allStagedSections.size)
        assertEquals("all", allStagedSections.first().key)
        assertTrue(isGitFileStagedOnly(stagedFile))
        assertFalse(isGitFileStagedOnly(untrackedFile))
        assertFalse(isGitFileStagedOnly(partiallyStaged))
        assertTrue(isChangeSectionStaged(allStagedSections.first()))
        assertTrue(isChangeRowStaged(stagedFile, "all"))

        val unstagedCalls = mutableListOf<Pair<List<String>, Boolean>>()
        val fakeApi = GitActionsApi(
            unstage = { _, _, _, paths, all ->
                unstagedCalls.add(paths to all)
                Result.success(GitActionResultUi(true, "unstage", "Unstaged.", "", emptyList()))
            },
        )
        val host = GitActionsHost(
            wsUrl = "ws://127.0.0.1:9999/acp",
            token = null,
            cwd = "/repos/all-staged",
            onRefresh = {},
            api = fakeApi,
        )
        val status = GitStatusUi(
            isRepo = true,
            branch = "main",
            files = listOf(stagedFile),
        )

        composeRule.setContent {
            MaterialTheme {
                GitChangesTab(
                    gitStatus = status,
                    onOpenDiff = {},
                    gitActionsHost = host,
                )
            }
        }

        composeRule.onNodeWithText("Unstage all").assertIsDisplayed()
        assertEquals(0, composeRule.onAllNodesWithText("Stage all").fetchSemanticsNodes().size)
        composeRule.onNodeWithContentDescription("Unstage file").assertIsDisplayed()
        assertEquals(0, composeRule.onAllNodesWithContentDescription("Stage file").fetchSemanticsNodes().size)
        assertEquals(0, composeRule.onAllNodesWithContentDescription("Discard changes").fetchSemanticsNodes().size)

        composeRule.onNodeWithContentDescription("Unstage file").performClick()
        composeRule.waitUntil(3000) { unstagedCalls.size == 1 }
        assertEquals(listOf("src/lib.rs") to false, unstagedCalls[0])

        composeRule.onNodeWithText("Unstage all").performClick()
        composeRule.waitUntil(3000) { unstagedCalls.size == 2 }
        assertEquals(emptyList<String>() to true, unstagedCalls[1])
    }

    @Test
    fun coordinatorSurvivesTabUnmountRefreshingWorkspaceAndPreservingPrBanner() {
        val opStarted = CountDownLatch(1)
        val releaseOp = CountDownLatch(1)
        val refreshCount = AtomicInteger(0)
        val currentCwd = AtomicReference("/repos/demo")
        val persistentScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

        val fakeApi = GitActionsApi(
            sync = { _, _, _, action, _, _, _ ->
                assertEquals("fetch", action)
                opStarted.countDown()
                assertTrue(releaseOp.await(5, TimeUnit.SECONDS))
                Result.success(
                    GitActionResultUi(
                        ok = true,
                        action = "sync:fetch",
                        summary = "Fetched remote updates.",
                        output = "",
                        remoteUrls = listOf(
                            RemoteActionUrlUi(
                                url = "https://github.com/acme/repo/pull/new/feat/persist",
                                label = "Create Pull Request",
                            ),
                        ),
                    ),
                )
            },
        )
        val coordinator = GitActionsCoordinator(
            scope = persistentScope,
            currentContext = {
                GitActionsRequestContext(
                    epoch = 1L,
                    hostId = "local",
                    wsUrl = "ws://127.0.0.1:9999/acp",
                    token = null,
                    cwd = currentCwd.get(),
                )
            },
            onRefresh = { refreshCount.incrementAndGet() },
            api = fakeApi,
        )
        val host = GitActionsHost(
            wsUrl = "ws://127.0.0.1:9999/acp",
            token = null,
            cwd = "/repos/demo",
            onRefresh = { refreshCount.incrementAndGet() },
            api = fakeApi,
            coordinator = coordinator,
        )
        val status = GitStatusUi(isRepo = true, branch = "feat/persist", files = emptyList())
        var showChangesTab by mutableStateOf(true)

        try {
            composeRule.setContent {
                MaterialTheme {
                    if (showChangesTab) {
                        GitChangesTab(
                            gitStatus = status,
                            onOpenDiff = {},
                            gitActionsHost = host,
                        )
                    }
                }
            }

            composeRule.onNodeWithText("Fetch").performClick()
            assertTrue("in-flight op should start", opStarted.await(3, TimeUnit.SECONDS))
            assertTrue(coordinator.uiState.value.isBusyFor("/repos/demo"))

            // Unmount GitChangesTab (simulating switching inspector tab or opening a diff preview).
            showChangesTab = false
            composeRule.waitForIdle()
            assertTrue("busy lock remains tracked while unmounted", coordinator.uiState.value.isBusyFor("/repos/demo"))

            // Complete the HTTP operation while GitChangesTab is unmounted.
            releaseOp.countDown()
            composeRule.waitUntil(3000) {
                refreshCount.get() == 1 && !coordinator.uiState.value.isBusyFor("/repos/demo")
            }

            // Remount GitChangesTab and confirm PR banner survived unmount.
            showChangesTab = true
            composeRule.waitUntil(3000) {
                runCatching {
                    composeRule.onNodeWithText("Create Pull Request").assertIsDisplayed()
                    true
                }.getOrDefault(false)
            }
        } finally {
            releaseOp.countDown()
            persistentScope.cancel()
        }
    }

    @Test
    fun coordinatorDiscardsStaleMetaDialogWhenCwdChangesInFlight() {
        val metaStarted = CountDownLatch(1)
        val releaseMeta = CountDownLatch(1)
        val currentCwd = AtomicReference("/repos/alpha")
        val persistentScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

        val fakeApi = GitActionsApi(
            fetchMeta = { _, _, _ ->
                metaStarted.countDown()
                assertTrue(releaseMeta.await(5, TimeUnit.SECONDS))
                Result.success(
                    GitRepoMetaUi(
                        isRepo = true,
                        repoRoot = "/repos/alpha",
                        branch = "main",
                        detached = false,
                        upstream = "origin/main",
                        remotes = listOf("origin"),
                        ahead = 1,
                        behind = 0,
                        branches = emptyList(),
                        stashes = emptyList(),
                        stagedCount = 0,
                        unstagedCount = 0,
                        untrackedCount = 0,
                    ),
                )
            },
        )
        val coordinator = GitActionsCoordinator(
            scope = persistentScope,
            currentContext = {
                GitActionsRequestContext(
                    epoch = 1L,
                    hostId = "local",
                    wsUrl = "ws://127.0.0.1:9999/acp",
                    token = null,
                    cwd = currentCwd.get(),
                )
            },
            onRefresh = {},
            api = fakeApi,
        )

        try {
            coordinator.openMetaDialog("/repos/alpha") { meta -> GitActionDialogState.Push(meta) }
            assertTrue(metaStarted.await(3, TimeUnit.SECONDS))
            currentCwd.set("/repos/beta")
            releaseMeta.countDown()
            val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(3)
            while (coordinator.uiState.value.isBusyFor("/repos/alpha") && System.nanoTime() < deadline) {
                Thread.yield()
            }
            assertFalse(coordinator.uiState.value.isBusyFor("/repos/alpha"))
            assertNull(coordinator.uiState.value.activeDialog)
            assertNull(coordinator.uiState.value.dialogFor("/repos/beta"))
        } finally {
            releaseMeta.countDown()
            persistentScope.cancel()
        }
    }

    @Test
    fun coordinatorCompletesInFlightActionAcrossSameHostReconnect() {
        val opStarted = CountDownLatch(1)
        val releaseOp = CountDownLatch(1)
        val epochRef = AtomicLong(1L)
        val refreshedEpoch = AtomicLong(-1L)
        val persistentScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

        val meta = GitRepoMetaUi(
            isRepo = true,
            repoRoot = "/repos/demo",
            branch = "feat/reconnect",
            detached = false,
            upstream = "origin/feat/reconnect",
            remotes = listOf("origin"),
            ahead = 1,
            behind = 0,
            branches = emptyList(),
            stashes = emptyList(),
            stagedCount = 0,
            unstagedCount = 0,
            untrackedCount = 0,
        )
        val fakeApi = GitActionsApi(
            sync = { _, _, _, _, _, _, _ ->
                opStarted.countDown()
                assertTrue(releaseOp.await(5, TimeUnit.SECONDS))
                Result.success(
                    GitActionResultUi(
                        ok = true,
                        action = "sync:push",
                        summary = "Pushed commits to remote.",
                        output = "",
                        remoteUrls = listOf(
                            RemoteActionUrlUi(
                                url = "https://github.com/acme/repo/pull/new/feat/reconnect",
                                label = "Create Pull Request",
                            ),
                        ),
                    ),
                )
            },
        )
        val coordinator = GitActionsCoordinator(
            scope = persistentScope,
            currentContext = {
                GitActionsRequestContext(
                    epoch = epochRef.get(),
                    hostId = "local",
                    wsUrl = "ws://127.0.0.1:9999/acp",
                    token = "secret",
                    cwd = "/repos/demo",
                )
            },
            onRefresh = { epoch -> refreshedEpoch.set(epoch) },
            api = fakeApi,
        )

        try {
            coordinator.openDialog("/repos/demo", GitActionDialogState.Push(meta))
            assertTrue(coordinator.uiState.value.activeDialog is GitActionDialogState.Push)
            coordinator.runAction("/repos/demo", closeDialogOnSuccess = true) { ctx, api ->
                api.sync(ctx.wsUrl, ctx.token, ctx.cwd, "push", "origin", false, true)
            }
            assertTrue(opStarted.await(3, TimeUnit.SECONDS))

            // Simulate a same-host WebSocket auto-reconnect (epoch increments without host switch).
            epochRef.set(2L)
            releaseOp.countDown()

            val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(3)
            while (
                (coordinator.uiState.value.isBusyFor("/repos/demo") || refreshedEpoch.get() < 0L) &&
                System.nanoTime() < deadline
            ) {
                Thread.yield()
            }
            assertFalse(coordinator.uiState.value.isBusyFor("/repos/demo"))
            assertNull(coordinator.uiState.value.activeDialog)
            assertEquals(1, coordinator.uiState.value.bannerFor("/repos/demo")?.remoteUrls?.size)
            assertEquals(2L, refreshedEpoch.get())
        } finally {
            releaseOp.countDown()
            persistentScope.cancel()
        }
    }

    @Test
    fun postActionDoesNotRetryAfterPostSendTimeoutAndStillFallsBackOn404() {
        // 1. Post-send read timeout must not retry the non-idempotent POST on the fallback URL.
        val timeoutAttempts = AtomicInteger(0)
        val releaseHangingServer = CountDownLatch(1)
        ServerSocket(0, 50, InetAddress.getByName("127.0.0.1")).use { server ->
            val worker = Thread {
                while (!server.isClosed && releaseHangingServer.count > 0) {
                    val sock = runCatching { server.accept() }.getOrNull() ?: break
                    timeoutAttempts.incrementAndGet()
                    runCatching {
                        val reader = BufferedReader(InputStreamReader(sock.getInputStream()))
                        while (true) {
                            val line = reader.readLine() ?: break
                            if (line.isEmpty()) break
                        }
                        releaseHangingServer.await(5, TimeUnit.SECONDS)
                    }
                    runCatching { sock.close() }
                }
            }.apply { isDaemon = true; start() }
            try {
                val res = GitActionsClient.postAction(
                    wsUrl = "ws://127.0.0.1:${server.localPort}/acp",
                    token = null,
                    endpoint = "/workspace/git/stash",
                    payload = JSONObject().put("cwd", "/repos/demo").put("action", "pop"),
                    readTimeoutMs = 200,
                )
                assertTrue("timeout after sending POST should fail", res.isFailure)
                assertEquals(1, timeoutAttempts.get())
            } finally {
                releaseHangingServer.countDown()
                server.close()
                worker.join(2000)
            }
        }

        // 2. HTTP 404 on /acp/workspace/git/* still falls back cleanly to /workspace/git/*.
        val seenPaths = Collections.synchronizedList(mutableListOf<String>())
        ServerSocket(0, 50, InetAddress.getByName("127.0.0.1")).use { server ->
            val worker = Thread {
                repeat(2) {
                    val sock = runCatching { server.accept() }.getOrNull() ?: return@repeat
                    runCatching {
                        val reader = BufferedReader(InputStreamReader(sock.getInputStream()))
                        val reqLine = reader.readLine().orEmpty()
                        val path = reqLine.split(' ').getOrNull(1).orEmpty()
                        seenPaths.add(path)
                        var contentLen = 0
                        while (true) {
                            val line = reader.readLine() ?: break
                            if (line.isEmpty()) break
                            if (line.startsWith("Content-Length:", ignoreCase = true)) {
                                contentLen = line.substringAfter(':').trim().toIntOrNull() ?: 0
                            }
                        }
                        repeat(contentLen) { reader.read() }
                        val response = if (path.startsWith("/acp/")) {
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        } else {
                            val body = """{"ok":true,"action":"stash:pop","summary":"Popped stash.","output":""}"""
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: ${body.length}\r\nConnection: close\r\n\r\n$body"
                        }
                        sock.getOutputStream().write(response.toByteArray(Charsets.UTF_8))
                        sock.getOutputStream().flush()
                    }
                    runCatching { sock.close() }
                }
            }.apply { isDaemon = true; start() }
            try {
                val res = GitActionsClient.postAction(
                    wsUrl = "ws://127.0.0.1:${server.localPort}/acp",
                    token = null,
                    endpoint = "/workspace/git/stash",
                    payload = JSONObject().put("cwd", "/repos/demo").put("action", "pop"),
                    readTimeoutMs = 2000,
                )
                assertTrue("404 fallback should succeed", res.isSuccess)
                assertEquals("Popped stash.", res.getOrThrow().summary)
                assertEquals(
                    listOf("/acp/workspace/git/stash", "/workspace/git/stash"),
                    seenPaths.toList(),
                )
            } finally {
                server.close()
                worker.join(2000)
            }
        }
    }

    @Test
    fun coordinatorPollsChangesWithConditionalEtagAndPausesDuringDialogs() = kotlinx.coroutines.runBlocking {
        val state = kotlinx.coroutines.flow.MutableStateFlow(
            RedstartUiState(
                url = "ws://127.0.0.1:9999/acp",
                cwd = "/repos/demo",
                activeHostId = "host-1",
                isGenerating = false,
            ),
        )
        val seenEtags = mutableListOf<String?>()
        val initialStatus = GitStatusUi(
            isRepo = true,
            branch = "main",
            files = emptyList(),
        )
        var nextResult: GitStatusPollResult = GitStatusPollResult.Updated(initialStatus, "W/\"e1\"")
        val fakeApi = GitActionsApi(
            pollGitStatus = { _, _, _, etag ->
                seenEtags.add(etag)
                nextResult
            },
        )
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val coord = GitActionsCoordinator.fromState(
                scope = scope,
                state = state,
                currentEpoch = { 1L },
                onRefresh = {},
                api = fakeApi,
            )

            // Idle vs generating cadence.
            assertEquals(GitActionsCoordinator.POLL_INTERVAL_IDLE_MS, coord.currentPollIntervalMs())
            state.value = state.value.copy(isGenerating = true)
            assertEquals(GitActionsCoordinator.POLL_INTERVAL_ACTIVE_MS, coord.currentPollIntervalMs())

            // Initial poll sends no ETag and primes the coordinator's cached ETag.
            val fresh0 = coord.pollChangesOnce("/repos/demo")
            assertEquals(initialStatus, fresh0)
            assertEquals(initialStatus, state.value.gitStatus)
            assertEquals(listOf(null), seenEtags)

            // 304 Not Modified reuses cached ETag and leaves gitStatus untouched.
            nextResult = GitStatusPollResult.NotModified
            val fresh1 = coord.pollChangesOnce("/repos/demo")
            assertNull(fresh1)
            assertEquals(listOf(null, "W/\"e1\""), seenEtags)

            // 200 OK updates state.gitStatus and advances cached ETag.
            val updated = GitStatusUi(
                isRepo = true,
                branch = "feat/poll",
                ahead = 1,
                behind = 0,
                files = listOf(GitFileChangeUi(path = "src/new.rs", status = "M", staged = false, added = 2, removed = 0)),
            )
            nextResult = GitStatusPollResult.Updated(updated, "W/\"e2\"")
            val fresh2 = coord.pollChangesOnce("/repos/demo")
            assertEquals(updated, fresh2)
            assertEquals(updated, state.value.gitStatus)

            // Subsequent poll sends the updated ETag.
            nextResult = GitStatusPollResult.NotModified
            assertNull(coord.pollChangesOnce("/repos/demo"))
            assertEquals(listOf(null, "W/\"e1\"", "W/\"e1\"", "W/\"e2\""), seenEtags)

            // Open dialog pauses polling completely.
            coord.openDialog("/repos/demo", GitActionDialogState.Commit)
            val beforeDialogCount = seenEtags.size
            val fresh3 = coord.pollChangesOnce("/repos/demo")
            assertNull(fresh3)
            assertEquals(beforeDialogCount, seenEtags.size)
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun coordinatorClearsCachedEtagAcrossRefreshActionHostSwitchAndMissingHeader() = kotlinx.coroutines.runBlocking {
        val cleanMain = GitStatusUi(isRepo = true, branch = "main", files = emptyList())
        val dirtyMain = GitStatusUi(
            isRepo = true,
            branch = "main",
            files = listOf(GitFileChangeUi(path = "src/app.rs", status = "M", staged = false, added = 3, removed = 1)),
        )
        val state = kotlinx.coroutines.flow.MutableStateFlow(
            RedstartUiState(
                url = "wss://host-a.ts.net/acp",
                cwd = "/repos/demo",
                activeHostId = "host-a",
                gitStatus = cleanMain,
            ),
        )
        val seenRequests = mutableListOf<Pair<String, String?>>()
        var serverStatus = cleanMain
        var serverEtag: String? = "W/\"clean-main\""
        val fakeApi = GitActionsApi(
            stage = { _, _, _, _, _ ->
                Result.success(GitActionResultUi(true, "stage", "Staged.", "", emptyList()))
            },
            pollGitStatus = { wsUrl, _, _, ifNoneMatch ->
                seenRequests.add(wsUrl to ifNoneMatch)
                if (ifNoneMatch != null && ifNoneMatch == serverEtag) {
                    GitStatusPollResult.NotModified
                } else {
                    GitStatusPollResult.Updated(serverStatus, serverEtag)
                }
            },
        )
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val coord = GitActionsCoordinator.fromState(
                scope = scope,
                state = state,
                currentEpoch = { 1L },
                onRefresh = {},
                api = fakeApi,
            )

            // Prime cached ETag on Host A (clean main).
            assertEquals(cleanMain, coord.pollChangesOnce("/repos/demo", cleanMain))
            assertNull(coord.pollChangesOnce("/repos/demo", cleanMain))
            assertEquals(listOf("wss://host-a.ts.net/acp" to null, "wss://host-a.ts.net/acp" to "W/\"clean-main\""), seenRequests)

            // 1. Workspace refresh updates gitStatus to dirtyMain, then repo reverts to cleanMain.
            // Cached ETag must be cleared so poll does not receive a stale 304 Not Modified.
            coord.invalidatePendingPoll()
            state.value = state.value.copy(gitStatus = dirtyMain)
            serverStatus = cleanMain
            serverEtag = "W/\"clean-main\""
            assertEquals(cleanMain, coord.pollChangesOnce("/repos/demo", dirtyMain))
            assertEquals(cleanMain, state.value.gitStatus)
            assertEquals("wss://host-a.ts.net/acp" to null, seenRequests.last())

            // 2. Even if state.gitStatus changes without invalidatePendingPoll() (raced refresh),
            // mismatch against cached status drops the stale ETag before sending the request.
            state.value = state.value.copy(gitStatus = dirtyMain)
            assertEquals(cleanMain, coord.pollChangesOnce("/repos/demo", dirtyMain))
            assertEquals("wss://host-a.ts.net/acp" to null, seenRequests.last())

            // 3. Git action completion clears cached ETag so a subsequent revert never hits stale 304.
            coord.runAction("/repos/demo") { ctx, api ->
                api.stage(ctx.wsUrl, ctx.token, ctx.cwd, listOf("src/app.rs"), false)
            }
            val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(3)
            while (
                (coord.uiState.value.bannerFor("/repos/demo") == null || coord.uiState.value.isBusyFor("/repos/demo")) &&
                System.nanoTime() < deadline
            ) {
                Thread.yield()
            }
            assertFalse(coord.uiState.value.isBusyFor("/repos/demo"))
            assertEquals(cleanMain, coord.pollChangesOnce("/repos/demo", cleanMain))
            assertEquals("wss://host-a.ts.net/acp" to null, seenRequests.last())

            // 4. Switching to Host B with identical cwd never sends Host A's cached ETag.
            coord.resetForHostChange()
            state.value = state.value.copy(
                url = "wss://host-b.ts.net/acp",
                activeHostId = "host-b",
                cwd = "/repos/demo",
                gitStatus = dirtyMain,
            )
            assertEquals(cleanMain, coord.pollChangesOnce("/repos/demo", dirtyMain))
            assertEquals(cleanMain, state.value.gitStatus)
            assertEquals("wss://host-b.ts.net/acp" to null, seenRequests.last())

            // 5. Same-cwd host URL change without resetForHostChange() still refuses to reuse prior host's ETag.
            state.value = state.value.copy(
                url = "wss://host-c.ts.net/acp",
                activeHostId = "host-c",
                cwd = "/repos/demo",
                gitStatus = cleanMain,
            )
            assertEquals(cleanMain, coord.pollChangesOnce("/repos/demo", cleanMain))
            assertEquals("wss://host-c.ts.net/acp" to null, seenRequests.last())

            // 6. 200 OK without an ETag header clears cached ETag rather than keeping the previous one.
            serverStatus = dirtyMain
            serverEtag = null
            assertEquals(dirtyMain, coord.pollChangesOnce("/repos/demo", cleanMain))
            serverStatus = cleanMain
            serverEtag = "W/\"clean-main\""
            assertEquals(cleanMain, coord.pollChangesOnce("/repos/demo", dirtyMain))
            assertEquals("wss://host-c.ts.net/acp" to null, seenRequests.last())
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun coordinatorDiscardsStalePollAfterConcurrentActionDialogOrManualRefresh() = kotlinx.coroutines.runBlocking {
        val postActionStatus = GitStatusUi(
            isRepo = true,
            branch = "feat/post-action",
            files = listOf(GitFileChangeUi(path = "src/fresh.rs", status = "M", staged = true, added = 5, removed = 0)),
        )
        val stalePollStatus = GitStatusUi(
            isRepo = true,
            branch = "feat/stale-poll",
            files = listOf(GitFileChangeUi(path = "src/stale.rs", status = "M", staged = false, added = 1, removed = 0)),
        )
        val state = kotlinx.coroutines.flow.MutableStateFlow(
            RedstartUiState(
                url = "ws://127.0.0.1:9999/acp",
                cwd = "/repos/demo",
                activeHostId = "host-1",
                gitStatus = postActionStatus,
            ),
        )
        var pollStarted = CountDownLatch(1)
        var releasePoll = CountDownLatch(1)
        val fakeApi = GitActionsApi(
            stage = { _, _, _, _, _ ->
                Result.success(GitActionResultUi(true, "stage", "Staged.", "", emptyList()))
            },
            pollGitStatus = { _, _, _, _ ->
                pollStarted.countDown()
                assertTrue(releasePoll.await(5, TimeUnit.SECONDS))
                GitStatusPollResult.Updated(stalePollStatus, "W/\"stale\"")
            },
        )
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val coord = GitActionsCoordinator.fromState(
                scope = scope,
                state = state,
                currentEpoch = { 1L },
                onRefresh = {},
                api = fakeApi,
            )

            // 1. Poll starts, git action runs and finishes while poll is in flight -> stale poll MUST be discarded.
            val pollJob1 = async(Dispatchers.Default) {
                coord.pollChangesOnce("/repos/demo", postActionStatus)
            }
            assertTrue(pollStarted.await(3, TimeUnit.SECONDS))
            coord.runAction("/repos/demo") { ctx, api ->
                api.stage(ctx.wsUrl, ctx.token, ctx.cwd, listOf("src/fresh.rs"), false)
            }
            val actionDeadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(3)
            while (
                (coord.uiState.value.bannerFor("/repos/demo") == null || coord.uiState.value.isBusyFor("/repos/demo")) &&
                System.nanoTime() < actionDeadline
            ) {
                Thread.yield()
            }
            assertFalse(coord.uiState.value.isBusyFor("/repos/demo"))
            releasePoll.countDown()
            val fresh1 = pollJob1.await()
            assertNull(fresh1)
            assertEquals(postActionStatus, state.value.gitStatus)

            // 2. Poll starts, Commit dialog opens while poll is in flight -> stale poll MUST be discarded.
            pollStarted = CountDownLatch(1)
            releasePoll = CountDownLatch(1)
            val pollJob2 = async(Dispatchers.Default) {
                coord.pollChangesOnce("/repos/demo", postActionStatus)
            }
            assertTrue(pollStarted.await(3, TimeUnit.SECONDS))
            coord.openDialog("/repos/demo", GitActionDialogState.Commit)
            releasePoll.countDown()
            val fresh2 = pollJob2.await()
            assertNull(fresh2)
            assertEquals(postActionStatus, state.value.gitStatus)
            coord.dismissDialog()

            // 3. Poll starts, manual/workspace refresh invalidates pending poll -> stale poll MUST be discarded.
            pollStarted = CountDownLatch(1)
            releasePoll = CountDownLatch(1)
            val pollJob3 = async(Dispatchers.Default) {
                coord.pollChangesOnce("/repos/demo", postActionStatus)
            }
            assertTrue(pollStarted.await(3, TimeUnit.SECONDS))
            coord.invalidatePendingPoll()
            releasePoll.countDown()
            val fresh3 = pollJob3.await()
            assertNull(fresh3)
            assertEquals(postActionStatus, state.value.gitStatus)
        } finally {
            releasePoll.countDown()
            scope.cancel()
        }
    }

    @Test
    fun coordinatorResetForHostChangeNeverStrandsBusyCwds() {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val fakeApi = GitActionsApi(
            stage = { _, _, _, _, _ ->
                Result.success(GitActionResultUi(true, "stage", "Staged.", "", emptyList()))
            },
        )
        val coordinator = GitActionsCoordinator(
            scope = scope,
            currentContext = {
                GitActionsRequestContext(
                    epoch = 1L,
                    hostId = "host-1",
                    wsUrl = "ws://127.0.0.1:9999/acp",
                    token = null,
                    cwd = "/repos/race",
                )
            },
            onRefresh = {},
            api = fakeApi,
        )
        try {
            val stop = java.util.concurrent.atomic.AtomicBoolean(false)
            val worker = Thread {
                while (!stop.get()) {
                    coordinator.runAction("/repos/race") { ctx, api ->
                        api.stage(ctx.wsUrl, ctx.token, ctx.cwd, listOf("a.rs"), false)
                    }
                }
            }.apply { isDaemon = true; start() }

            repeat(200) {
                coordinator.resetForHostChange()
                Thread.yield()
            }
            stop.set(true)
            worker.join(3000)

            coordinator.resetForHostChange()
            val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(3)
            while (coordinator.uiState.value.busyCwds.isNotEmpty() && System.nanoTime() < deadline) {
                Thread.yield()
            }
            assertTrue(
                "busyCwds must never remain stranded after resetForHostChange()",
                coordinator.uiState.value.busyCwds.isEmpty(),
            )
            assertFalse(coordinator.uiState.value.isBusyFor("/repos/race"))
        } finally {
            scope.cancel()
        }
    }
}
