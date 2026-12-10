package cc.westness.redstart

import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.junit4.createComposeRule
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class SyntaxHighlighterTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()
    @Test
    fun appliesSemanticTokensAcrossDarkAndLightThemesAndFallsBackForUnknownKinds() {
        val line = "pub fn greet() // 🦀 hi"
        val spans = listOf(
            SemanticSpan(0, 3, SemanticTokenKind.KEYWORD),
            SemanticSpan(7, 5, SemanticTokenKind.FUNCTION),
            SemanticSpan(15, 8, SemanticTokenKind.COMMENT),
            SemanticSpan(12, 2, 999), // unknown future kind -> plain base color
        )
        val dark = applySemanticHighlightLine(line, spans, isDark = true)
        assertEquals(line, dark.text)
        assertTrue(dark.spanStyles.any { it.item.color == SyntaxPalette.Dark.keyword && it.start == 0 && it.end == 3 })
        assertTrue(dark.spanStyles.any { it.item.color == SyntaxPalette.Dark.function && it.start == 7 && it.end == 12 })
        assertTrue(dark.spanStyles.any { it.item.color == SyntaxPalette.Dark.comment && it.start == 15 && it.end == 23 })

        val light = applySemanticHighlightLine(line, spans, isDark = false)
        assertTrue(light.spanStyles.any { it.item.color == SyntaxPalette.Light.keyword && it.start == 0 && it.end == 3 })
    }

    @Test
    fun clampsOutOfBoundsAndShiftedDiffSpansSafely() {
        val codeBody = "val x = 42"
        // Server emitted offsets for "+val x = 42" (shifted +1 by leading '+'), plus an oversized span.
        val spans = listOf(
            SemanticSpan(0, 1, SemanticTokenKind.DIFF_ADD),
            SemanticSpan(1, 3, SemanticTokenKind.KEYWORD),
            SemanticSpan(9, 50, SemanticTokenKind.NUMBER),
        )
        val out = applySemanticHighlightLine(codeBody, spans, isDark = true, shiftUtf16 = 1)
        assertEquals(codeBody, out.text)
        assertTrue(out.spanStyles.any { it.item.color == SyntaxPalette.Dark.keyword && it.start == 0 && it.end == 3 })
        assertTrue(out.spanStyles.any { it.item.color == SyntaxPalette.Dark.number && it.start == 8 && it.end == 10 })
    }

    @Test
    fun parsesSemanticHighlightJsonAndAppliesBlockAcrossLines() {
        val json = JSONObject(
            """{"language":"Rust","lines":[[[0,3,1],[4,2,1]],[[0,10,4]]]}""",
        )
        val parsed = parseSemanticHighlightJson(json)
        assertNotNull(parsed)
        assertEquals("Rust", parsed!!.language)
        assertEquals(2, parsed.lines.size)

        val block = applySemanticHighlightBlock("pub fn a()\n// comment", parsed, isDark = true)
        assertEquals("pub fn a()\n// comment", block.text)
        assertTrue(block.spanStyles.any { it.item.color == SyntaxPalette.Dark.keyword })
        assertTrue(block.spanStyles.any { it.item.color == SyntaxPalette.Dark.comment })
    }

    @Test
    fun fetchesAndCachesHostHighlightOverHttp() {
        HostHighlightCache.clearForTests()
        val hits = AtomicInteger(0)
        val server = ServerSocket(0, 5, InetAddress.getByName("127.0.0.1"))
        val worker = thread(isDaemon = true) {
            while (!server.isClosed) {
                val sock = runCatching { server.accept() }.getOrNull() ?: break
                sock.use { s ->
                    hits.incrementAndGet()
                    val reader = BufferedReader(InputStreamReader(s.getInputStream()))
                    var authHeader = ""
                    var contentLength = 0
                    while (true) {
                        val line = reader.readLine() ?: break
                        if (line.isEmpty()) break
                        if (line.startsWith("Authorization:", ignoreCase = true)) {
                            authHeader = line.substringAfter(':').trim()
                        } else if (line.startsWith("Content-Length:", ignoreCase = true)) {
                            contentLength = line.substringAfter(':').trim().toIntOrNull() ?: 0
                        }
                    }
                    if (contentLength > 0) {
                        val chars = CharArray(contentLength)
                        reader.read(chars)
                    }
                    val ok = authHeader == "Bearer tok"
                    val body = if (ok) """{"language":"Rust","lines":[[[0,2,1]]]}""" else ""
                    val status = if (ok) "200 OK" else "401 Unauthorized"
                    val resp = "HTTP/1.1 $status\r\nContent-Type: application/json\r\nContent-Length: ${body.toByteArray().size}\r\nConnection: close\r\n\r\n$body"
                    s.getOutputStream().write(resp.toByteArray(Charsets.UTF_8))
                    s.getOutputStream().flush()
                }
            }
        }
        try {
            val wsUrl = "ws://127.0.0.1:${server.localPort}/ws"
            val key = HostHighlightCache.makeKey(wsUrl, "fn main() {}", "rust", null, false)
            val first = runBlocking {
                HostHighlightCache.getOrFetch(key) {
                    HostHighlightClient.fetchHighlight(wsUrl, "tok", "fn main() {}", "rust", null, false)
                }
            }
            val second = runBlocking {
                HostHighlightCache.getOrFetch(key) {
                    HostHighlightClient.fetchHighlight(wsUrl, "tok", "fn main() {}", "rust", null, false)
                }
            }
            assertNotNull(first)
            assertEquals("Rust", first!!.language)
            assertEquals(first, second)
            assertEquals(1, hits.get())
        } finally {
            server.close()
            worker.join(2_000)
            HostHighlightCache.clearForTests()
        }
    }

    @Test
    fun parsesSemanticGitRailRowAndPaletteHexColors() {
        val railJson = JSONObject(
            """
            {
              "lanes": 3,
              "node": {"lane": 0, "color_idx": 0, "kind": "merge"},
              "tracks": [
                {"kind": "pass_through", "from_lane": 2, "to_lane": 2, "color_idx": 2},
                {"kind": "in_merge", "from_lane": 1, "to_lane": 0, "color_idx": 1},
                {"kind": "out_fork", "from_lane": 0, "to_lane": 1, "color_idx": 1}
              ]
            }
            """.trimIndent(),
        )
        val parsed = parseSemanticRailRow(railJson)
        assertNotNull(parsed)
        assertEquals(3, parsed!!.lanes)
        assertEquals(RailNodeKindUi.MERGE, parsed.node.kind)
        assertEquals(3, parsed.tracks.size)
        assertEquals(RailTrackKindUi.PASS_THROUGH, parsed.tracks[0].kind)
        assertEquals(RailTrackKindUi.IN_MERGE, parsed.tracks[1].kind)
        assertEquals(RailTrackKindUi.OUT_FORK, parsed.tracks[2].kind)

        val colors = parseRailPaletteColors(listOf("#f05a28", "#38bdf8", "bad"))
        assertEquals(2, colors.size)
    }

    @Test
    fun formatsArbitraryAndTruncatedToolJsonToKv() {
        val raw = """{"Role":"Auditor","TypeName":"research","steps":[{"status":"done","title":"Audit"}]}"""
        val formatted = formatToolJsonToKv(raw)
        assertTrue(formatted != null && formatted.contains("Role: Auditor"))
        assertTrue(formatted!!.contains("- status: done"))

        val truncated = """{"Prompt":"Perform a ruthless audit of the codebase\n… (truncated)"""
        val partial = formatToolJsonToKv(truncated)
        assertTrue(partial != null && partial.contains("Prompt: Perform a ruthless audit"))
    }

    @Test
    fun parsesWellKnownChecklistAndSubagentTools() {
        val checklistJson = """{"steps":[{"status":"done","title":"Step A"},{"status":"in_progress","title":"Step B"}]}"""
        val parsed = parseWellKnownToolDetail("Run update_steps", checklistJson) as WellKnownToolView.Checklist
        assertEquals(2, parsed.steps.size)
        assertEquals(1, parsed.completedCount)
        assertEquals("Step A", parsed.steps[0].title)

        val checklistKv = "steps:\n  - status: done\n    title: Step One\n  - status: pending\n    title: Step Two"
        val parsedKv = parseWellKnownToolDetail("Run update_steps", checklistKv) as WellKnownToolView.Checklist
        assertEquals(2, parsedKv.steps.size)
        assertEquals(1, parsedKv.completedCount)

        val subagentKv = "Role: Code Auditor\nTypeName: research\nPrompt: Check all files"
        val parsedSub = parseWellKnownToolDetail("Run invoke_subagent", subagentKv) as WellKnownToolView.Subagent
        assertEquals("Code Auditor", parsedSub.role)
        assertEquals("research", parsedSub.typeName)
        assertEquals("Check all files", parsedSub.prompt)
    }

    @Test
    fun parsesAskQuestionFromKvAndJson() {
        val kvPayload = """
            questions:
              - is_multi_select: false
                options:
                  - (Recommended) Inspect first
                  - Archive right away
                question: Which path do you want to take?
        """.trimIndent()
        val parsedKv = parseWellKnownToolDetail("Run ask_question", kvPayload) as WellKnownToolView.QuestionPrompt
        assertEquals(1, parsedKv.questions.size)
        assertEquals("Which path do you want to take?", parsedKv.questions[0].question)
        assertEquals(false, parsedKv.questions[0].multiSelect)
        assertEquals(2, parsedKv.questions[0].options.size)
        assertEquals("(Recommended) Inspect first", parsedKv.questions[0].options[0].label)

        val jsonPayload = """{"questions":[{"question":"Pick targets","is_multi_select":true,"options":["Android","Web UI"]}]}"""
        val parsedJson = parseWellKnownToolDetail("Run ask_question", jsonPayload) as WellKnownToolView.QuestionPrompt
        assertEquals(1, parsedJson.questions.size)
        assertEquals(true, parsedJson.questions[0].multiSelect)
        assertEquals(listOf("Android", "Web UI"), parsedJson.questions[0].options.map { it.label })

        val openCodeJson = """{"questions":[{"question":"Deploy where?","header":"Target","multiple":true,"options":[{"label":"Staging","description":"Test env"}]}]}"""
        val parsedOc = parseWellKnownToolDetail("Run question", openCodeJson) as WellKnownToolView.QuestionPrompt
        assertEquals(true, parsedOc.questions[0].multiSelect)
        assertEquals("Target", parsedOc.questions[0].header)
        assertEquals("Test env", parsedOc.questions[0].options[0].description)

        val codexPlan = """{"plan":[{"step":"Run cargo test","status":"completed"},{"step":"Push branch","status":"in_progress"}]}"""
        val parsedPlan = parseWellKnownToolDetail("Run update_plan", codexPlan) as WellKnownToolView.Checklist
        assertEquals(2, parsedPlan.steps.size)
        assertEquals(1, parsedPlan.completedCount)
        assertEquals("Run cargo test", parsedPlan.steps[0].title)

        val geminiTodos = """{"todos":[{"description":"Inspect logs","status":"pending"}]}"""
        val parsedGemini = parseWellKnownToolDetail("Run write_todos", geminiTodos) as WellKnownToolView.Checklist
        assertEquals("Inspect logs", parsedGemini.steps[0].title)

        val fetchSummary = parseWellKnownToolDetail("Run web_fetch", "url: https://example.com\nprompt: Summarize") as WellKnownToolView.KeyValueSummary
        assertEquals("Summarize", fetchSummary.body)
        assertTrue(fetchSummary.badges.any { it.contains("example.com") })
    }

    @Test
    fun hostHighlightCacheLeaderCancellationDoesNotAbortActiveFollower() {
        HostHighlightCache.clearForTests()
        try {
            val started = CountDownLatch(1)
            val gate = CompletableDeferred<Unit>()
            val attempts = AtomicInteger(0)
            val key = HostHighlightCache.makeKey("https://host", "fn retry_me() {}", "rust", null, false)
            val result = runBlocking {
                val leader = launch(Dispatchers.Default) {
                    HostHighlightCache.getOrFetch(key) {
                        val n = attempts.incrementAndGet()
                        if (n == 1) {
                            started.countDown()
                            gate.await()
                        }
                        SemanticHighlightUi("Rust", listOf(listOf(SemanticSpan(0, 2, SemanticTokenKind.KEYWORD))))
                    }
                }
                assertTrue("leader must enter fetcher", started.await(3, TimeUnit.SECONDS))
                val follower = async(Dispatchers.Default) {
                    HostHighlightCache.getOrFetch(key) {
                        attempts.incrementAndGet()
                        SemanticHighlightUi("Rust", listOf(listOf(SemanticSpan(0, 2, SemanticTokenKind.KEYWORD))))
                    }
                }
                // Cancel the leader while follower is coalesced on the same in-flight deferred.
                leader.cancel()
                leader.join()
                gate.complete(Unit)
                follower.await()
            }
            assertNotNull("follower must survive leader cancellation and retry", result)
            assertEquals("Rust", result!!.language)
            assertTrue(attempts.get() >= 2)
        } finally {
            HostHighlightCache.clearForTests()
        }
    }

    @Test
    fun hostHighlightCacheHashesKeysAndBoundsFailedEntries() {
        HostHighlightCache.clearForTests()
        try {
            val huge = "x".repeat(100_000)
            val key = HostHighlightCache.makeKey("https://host", huge, "rust", null, false)
            assertEquals(64, key.length)
            assertTrue(key.all { it in '0'..'9' || it in 'a'..'f' })

            runBlocking {
                for (i in 0 until 200) {
                    val k = HostHighlightCache.makeKey("https://host", "bad_$i", "rust", null, false)
                    HostHighlightCache.getOrFetch(k) { null }
                }
            }
            assertTrue(
                "failed cache must be bounded to <= 128 entries",
                HostHighlightCache.failedCacheSizeForTests() <= 128,
            )
        } finally {
            HostHighlightCache.clearForTests()
        }
    }

    @Test
    fun unifiedDiffSlicerAndClassifierPreserveInHunkTripleDashAndPlusLines() {
        val sqlDiff = listOf(
            "diff --git a/query.sql b/query.sql",
            "index 111..222 100644",
            "--- a/query.sql",
            "+++ b/query.sql",
            "@@ -1,3 +1,3 @@",
            " SELECT 1",
            "--- old sql comment",
            "+++ new line",
            " FROM dual",
        ).joinToString("\n")
        val sections = splitUnifiedDiffByFile(sqlDiff)
        assertEquals(1, sections.size)
        assertTrue(sections[0].patch.contains("--- old sql comment"))
        assertTrue(sections[0].patch.contains("+++ new line"))
        assertFalse(sections[0].patch.contains("--- a/query.sql"))

        val roles = classifyDiffLines(sqlDiff.split('\n'))
        assertEquals(DiffLineRole.FILE_HEADER, roles[2])
        assertEquals(DiffLineRole.FILE_HEADER, roles[3])
        assertEquals(DiffLineRole.HUNK, roles[4])
        assertEquals(DiffLineRole.DEL, roles[6])
        assertEquals(DiffLineRole.ADD, roles[7])

        val summary = summarizeDiff("@@ -1,2 +1,2 @@\n----\n+++i\n")
        assertEquals(1, summary.removed)
        assertEquals(1, summary.added)
    }

    @Test
    fun diffDetectionRespectsExplicitNonDiffLanguageAndLineWindow() {
        val mdWithDiff = "# Guide\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new"
        assertFalse(isUnifiedDiff("markdown", mdWithDiff))
        assertFalse(isUnifiedDiff("rs", mdWithDiff))
        assertTrue(isUnifiedDiff("diff", "plain text"))
        assertTrue(isUnifiedDiff("", mdWithDiff))
        val lateHunk = (1..25).joinToString("\n") { "line $it" } + "\n@@ -1 +1 @@\n-a\n+b"
        assertFalse(isUnifiedDiff("", lateHunk))
    }

    @Test
    fun streamingSvgCardDoesNotFloodHighlightFetcher() {
        HostHighlightCache.clearForTests()
        val fetchCount = AtomicInteger(0)
        val hlProvider = HostHighlightProvider("https://host") { _, _, _, _ ->
            fetchCount.incrementAndGet()
            SemanticHighlightUi("XML", emptyList())
        }
        var src by mutableStateOf("graph TD\nA")
        try {
            composeRule.setContent {
                CompositionLocalProvider(LocalHostHighlightFetcher provides hlProvider) {
                    HostSvgCard(kind = "mermaid", source = src, isComplete = false)
                }
            }
            composeRule.waitForIdle()
            src = "graph TD\nA-->B"
            composeRule.waitForIdle()
            src = "graph TD\nA-->B-->C"
            composeRule.waitForIdle()
            assertEquals("streaming SVG/Mermaid card must not fire /api/highlight", 0, fetchCount.get())
        } finally {
            HostHighlightCache.clearForTests()
        }
    }

    @Test
    fun codeBlockCardDoesNotRetainStaleHighlightAcrossKeyChanges() {
        HostHighlightCache.clearForTests()
        val fetched = CountDownLatch(1)
        val hlProvider = HostHighlightProvider("https://host") { code, _, _, _ ->
            if (code == "fn alpha() {}") {
                fetched.countDown()
                SemanticHighlightUi("Rust", listOf(listOf(SemanticSpan(0, 2, SemanticTokenKind.KEYWORD))))
            } else {
                null
            }
        }
        var snippet by mutableStateOf("fn alpha() {}")
        var complete by mutableStateOf(true)
        try {
            composeRule.setContent {
                CompositionLocalProvider(LocalHostHighlightFetcher provides hlProvider) {
                    CodeBlockCard(language = "", code = snippet, isComplete = complete)
                }
            }
            assertTrue("snippet A must fetch highlight", fetched.await(3, TimeUnit.SECONDS))
            composeRule.waitUntil(3_000) {
                HostHighlightCache.get(HostHighlightCache.makeKey("https://host", "fn alpha() {}", null, null, false)) != null
            }
            composeRule.waitForIdle()
            // Switch the same CodeBlockCard slot to an incomplete streaming snippet B (no highlight cached):
            // header label must reset from "rust" (snippet A's detected language) back to "code" immediately.
            snippet = "incomplete streaming line"
            complete = false
            composeRule.waitForIdle()
            val hasCodeHeader = composeRule.onAllNodes(androidx.compose.ui.test.hasText("code")).fetchSemanticsNodes().isNotEmpty()
            val hasStaleRustHeader = composeRule.onAllNodes(androidx.compose.ui.test.hasText("rust")).fetchSemanticsNodes().isNotEmpty()
            assertTrue("reused CodeBlockCard must reset to default header without stale highlight", hasCodeHeader)
            assertFalse("reused CodeBlockCard must not retain previous snippet's SemanticHighlightUi", hasStaleRustHeader)
        } finally {
            HostHighlightCache.clearForTests()
        }
    }

    @Test
    fun previewAndHighlightReadTimeoutsExceedServerQueueBudgets() {
        assertTrue(
            "WorkspaceClient preview readTimeout must exceed server inline highlight queue + I/O budget",
            WorkspaceClient.PREVIEW_READ_TIMEOUT_MS >= 8_000,
        )
        assertTrue(
            "HostHighlightClient readTimeout must exceed server 5s queue timeout + lex budget",
            HostHighlightClient.READ_TIMEOUT_MS >= 8_000,
        )
    }

    @Test
    fun hostHighlightClientStopsOnTerminalStatusesWithoutRetryingAlternateEndpoint() {
        val hits = AtomicInteger(0)
        val server = ServerSocket(0, 5, InetAddress.getByName("127.0.0.1"))
        val worker = thread(isDaemon = true) {
            while (!server.isClosed) {
                val sock = runCatching { server.accept() }.getOrNull() ?: break
                sock.use { s ->
                    hits.incrementAndGet()
                    val reader = BufferedReader(InputStreamReader(s.getInputStream()))
                    var contentLength = 0
                    while (true) {
                        val line = reader.readLine() ?: break
                        if (line.isEmpty()) break
                        if (line.startsWith("Content-Length:", ignoreCase = true)) {
                            contentLength = line.substringAfter(':').trim().toIntOrNull() ?: 0
                        }
                    }
                    if (contentLength > 0) reader.read(CharArray(contentLength))
                    val resp = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    s.getOutputStream().write(resp.toByteArray(Charsets.UTF_8))
                    s.getOutputStream().flush()
                }
            }
        }
        try {
            // /acp/ws yields two candidate endpoints (/acp/api/highlight and /api/highlight).
            val wsUrl = "ws://127.0.0.1:${server.localPort}/acp/ws"
            assertTrue(ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/highlight").size >= 2)
            val res = runBlocking {
                HostHighlightClient.fetchHighlight(wsUrl, "tok", "fn busy() {}", "rust", null, false)
            }
            assertEquals(null, res)
            assertEquals("503 Service Unavailable must stop without retrying alternate candidate URL", 1, hits.get())
        } finally {
            server.close()
            worker.join(2_000)
        }
    }

    @Test
    fun hostHighlightClientDisconnectsOnCancellationAndReleasesSemaphorePromptly() {
        HostHighlightCache.clearForTests()
        val accepted = CountDownLatch(4)
        val releaseServer = CountDownLatch(1)
        val server = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val worker = thread(isDaemon = true) {
            val sockets = mutableListOf<java.net.Socket>()
            try {
                repeat(4) {
                    val sock = runCatching { server.accept() }.getOrNull() ?: return@repeat
                    sockets.add(sock)
                    accepted.countDown()
                }
                releaseServer.await(10, TimeUnit.SECONDS)
            } finally {
                sockets.forEach { runCatching { it.close() } }
            }
        }
        try {
            val wsUrl = "ws://127.0.0.1:${server.localPort}/acp/ws"
            runBlocking {
                val jobs = (1..4).map { idx ->
                    val key = HostHighlightCache.makeKey(wsUrl, "fn hang_$idx() {}", "rust", null, false)
                    launch(Dispatchers.Default) {
                        HostHighlightCache.getOrFetch(key) {
                            HostHighlightClient.fetchHighlight(wsUrl, "tok", "fn hang_$idx() {}", "rust", null, false)
                        }
                    }
                }
                assertTrue("server must accept all 4 connections", accepted.await(3, TimeUnit.SECONDS))
                val cancelStart = System.nanoTime()
                jobs.forEach { it.cancel() }
                jobs.forEach { it.join() }
                val elapsedMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - cancelStart)
                assertTrue(
                    "cancelled HTTP requests must abort promptly instead of waiting 8s readTimeout (took ${elapsedMs}ms)",
                    elapsedMs < 3_000,
                )
                // Verify all 4 semaphore permits were released and a 5th caller proceeds immediately.
                val freshKey = HostHighlightCache.makeKey(wsUrl, "fn fresh() {}", "rust", null, false)
                val fresh = HostHighlightCache.getOrFetch(freshKey) {
                    SemanticHighlightUi("Rust", listOf(listOf(SemanticSpan(0, 2, SemanticTokenKind.KEYWORD))))
                }
                assertNotNull("new caller must acquire semaphore permit immediately after cancellation", fresh)
            }
        } finally {
            releaseServer.countDown()
            server.close()
            worker.join(2_000)
            HostHighlightCache.clearForTests()
        }
    }

    @Test
    fun combinedDiffBoundariesResetHunkCountersAndSplitMultiFileSections() {
        val combined = listOf(
            "diff --cc src/a.rs",
            "index 111,222..333",
            "--- a/src/a.rs",
            "+++ b/src/a.rs",
            "@@@ -1,2 -1,2 +1,3 @@@",
            "  pub fn a() {}",
            "++let x = 1;",
            "diff --cc src/b.py",
            "index 444,555..666",
            "--- a/src/b.py",
            "+++ b/src/b.py",
            "@@@ -1,2 -1,2 +1,3 @@@",
            "  def b():",
            "++    return 1",
            "--- a/src/c.kt",
            "+++ b/src/c.kt",
            "@@@ -1 -1 +1 @@@",
            "++data class C(val x: Int)",
        ).joinToString("\n")
        val sections = splitUnifiedDiffByFile(combined)
        assertEquals(2, sections.size)
        assertEquals("src/a.rs", sections[0].path)
        assertEquals("src/b.py", sections[1].path)
        assertFalse(sections[1].patch.contains("--- a/src/b.py"))
        assertFalse(sections[1].patch.contains("+++ b/src/b.py"))

        val roles = classifyDiffLines(combined.split('\n'))
        assertEquals(DiffLineRole.FILE_HEADER, roles[9])
        assertEquals(DiffLineRole.FILE_HEADER, roles[10])
        assertEquals(DiffLineRole.HUNK, roles[11])
        assertEquals(DiffLineRole.FILE_HEADER, roles[14])
        assertEquals(DiffLineRole.FILE_HEADER, roles[15])
        assertEquals(DiffLineRole.HUNK, roles[16])
    }
}
