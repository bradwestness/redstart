package cc.westness.redstart

import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class GitDiffPhase3Test {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun parsesIntralineRangesFromJsonAndPreservesAcrossFileSplit() {
        val hlJson = JSONObject(
            """
            {
              "language": "Rust",
              "lines": [[], [], [[1, 3, 1]], [[1, 3, 1]]],
              "intraline": [[], [], [[9, 7]], [[9, 7]]]
            }
            """.trimIndent(),
        )
        val parsed = parseSemanticHighlightJson(hlJson)
        assertNotNull(parsed)
        assertEquals(listOf(IntralineRange(9, 7)), parsed!!.intraline[2])

        val diff = listOf(
            "diff --git a/src/a.rs b/src/a.rs",
            "@@ -10,1 +10,1 @@ fn demo()",
            "-let x = old_val;",
            "+let x = new_val;",
        ).joinToString("\n")
        val sections = splitUnifiedDiffByFile(diff, parsed)
        assertEquals(1, sections.size)
        val rows = parseStructuredDiffRows(sections[0].patch, sections[0].highlight)
        assertEquals(3, rows.size)
        assertEquals(10, rows[0].hunkOldStart)
        assertEquals(10, rows[0].hunkNewStart)
        assertEquals(listOf(IntralineRange(9, 7)), rows[1].intraline)
        assertEquals(listOf(IntralineRange(9, 7)), rows[2].intraline)
    }

    @Test
    fun hunkGapAndBottomExpansionTrackDualLineNumbersWithDelta() {
        val patch = listOf(
            "@@ -10,2 +10,3 @@ fn top()",
            " keep1",
            "+added",
            " keep2",
            "@@ -40,2 +41,2 @@ fn bottom()",
            "-old",
            "+new",
            " tail",
        ).joinToString("\n")
        val rows = parseStructuredDiffRows(patch, null)
        val gaps = buildInitialHunkGaps(rows, useOldSide = false)
        assertEquals(2, gaps.size)
        assertEquals(1..9, gaps[0]!!.gapStart..gaps[0]!!.gapEnd)
        assertEquals(0, gaps[0]!!.delta)
        assertEquals(13..40, gaps[4]!!.gapStart..gaps[4]!!.gapEnd)
        assertEquals(-1, gaps[4]!!.delta)

        val rangeDown = computeGapFetchRange(gaps[4]!!, DiffExpandDirection.DOWN)
        assertEquals(13..32, rangeDown)
        val expanded = applyGapExpansion(
            gap = gaps[4]!!,
            dir = DiffExpandDirection.DOWN,
            slice = DiffContextSliceUi(
                path = "a.rs",
                startLine = 13,
                endLine = 14,
                totalLines = 60,
                lines = listOf("line13", "line14"),
            ),
            useOldSide = false,
        )
        assertEquals(15, expanded.gapStart)
        assertEquals(12, expanded.aboveRows[0].oldLine)
        assertEquals(13, expanded.aboveRows[0].newLine)

        val bottom = buildInitialBottomExpand(rows, useOldSide = false)!!
        assertEquals(42, bottom.afterLine)
        val doneBottom = applyBottomExpansion(
            state = bottom,
            slice = DiffContextSliceUi("a.rs", 43, 44, 44, listOf("eof1", "eof2")),
            useOldSide = false,
        )
        assertTrue(doneBottom.reachedEnd)
        assertEquals(2, doneBottom.rows.size)
    }

    @Test
    fun parsesDiffContextJsonPayload() {
        val json = JSONObject(
            """
            {
              "path": "src/lib.rs",
              "start_line": 5,
              "end_line": 6,
              "total_lines": 50,
              "lines": ["fn a() {}", "fn b() {}"],
              "highlight": { "language": "Rust", "lines": [[[0, 2, 1]], [[0, 2, 1]]] }
            }
            """.trimIndent(),
        )
        val slice = GitReviewClient.parseDiffContextJson(json, "fallback.rs")
        assertEquals("src/lib.rs", slice.path)
        assertEquals(5, slice.startLine)
        assertEquals(6, slice.endLine)
        assertEquals(50, slice.totalLines)
        assertEquals(2, slice.lines.size)
        assertEquals("Rust", slice.highlight?.language)
    }

    @Test
    fun structuredDiffTableExpandsHunkContextOnClick() {
        val patch = listOf(
            "@@ -4,1 +4,1 @@ fn demo()",
            "-let a = old_val;",
            "+let a = new_val;",
        ).joinToString("\n")
        val calls = mutableListOf<Triple<String, Int, Int>>()

        composeRule.setContent {
            MaterialTheme {
                StructuredDiffTable(
                    patch = patch,
                    highlight = null,
                    expandTarget = DiffExpandTarget(path = "src/demo.rs"),
                    onLoadContext = { path, _, start, end, _ ->
                        calls.add(Triple(path, start, end))
                        DiffContextSliceUi(
                            path = path,
                            startLine = start,
                            endLine = end,
                            totalLines = 4,
                            lines = (start..end).map { "ctx line $it" },
                        )
                    },
                )
            }
        }

        composeRule.onNodeWithText("Expand 3").assertIsDisplayed().performClick()
        composeRule.waitForIdle()

        assertEquals(listOf(Triple("src/demo.rs", 1, 3)), calls)
        composeRule.onNodeWithText("ctx line 1").assertIsDisplayed()
        composeRule.onNodeWithText("ctx line 3").assertIsDisplayed()
        assertFalse(calls.isEmpty())
    }

    @Test
    fun zeroCountHunksAndIncompleteHunksComputeExactGapsAndSuppressTruncatedBottom() {
        val pureAddRows = parseStructuredDiffRows("@@ -9,0 +10,3 @@\n+a\n+b\n+c", null)
        val addGaps = buildInitialHunkGaps(pureAddRows, useOldSide = false)
        assertEquals(1..9, addGaps[0]!!.gapStart..addGaps[0]!!.gapEnd)
        assertEquals(0, addGaps[0]!!.delta)
        val addBottom = buildInitialBottomExpand(pureAddRows, useOldSide = false)!!
        assertEquals(12, addBottom.afterLine)
        assertEquals(-3, addBottom.delta)

        val pureDelMulti = parseStructuredDiffRows(
            "@@ -10,3 +9,0 @@\n-d1\n-d2\n-d3\n@@ -50,1 +47,1 @@\n-old\n+new",
            null,
        )
        val delGaps = buildInitialHunkGaps(pureDelMulti, useOldSide = false)
        assertEquals(1..9, delGaps[0]!!.gapStart..delGaps[0]!!.gapEnd)
        assertEquals(0, delGaps[0]!!.delta)
        assertEquals(10..46, delGaps[4]!!.gapStart..delGaps[4]!!.gapEnd)
        assertEquals(3, delGaps[4]!!.delta)

        val pureDelSole = parseStructuredDiffRows("@@ -10,3 +9,0 @@\n-d1\n-d2\n-d3", null)
        val delSoleBottom = buildInitialBottomExpand(pureDelSole, useOldSide = false)!!
        assertEquals(9, delSoleBottom.afterLine)
        assertEquals(3, delSoleBottom.delta)

        // Mid-hunk truncated diff must suppress bottom expand.
        val truncatedRows = parseStructuredDiffRows("@@ -10,5 +10,5 @@\n keep\n-old", null)
        assertNull(buildInitialBottomExpand(truncatedRows, useOldSide = false))
    }

    @Test
    fun expandTargetResolversDisableDeletedFilesUseHeadForBranchAndPreferPreviewPath() {
        val deletedSec = DiffFileSection(path = "gone.rs", patch = "@@ -1,2 +0,0 @@\n-a\n-b", inferredStatus = "D")
        val keptSec = DiffFileSection(path = "pkg/mod.rs", patch = "@@ -5,1 +5,1 @@\n-a\n+b", inferredStatus = "M")
        val branch = GitAllChangesUi(
            mode = "branch",
            baseRef = "HEAD~1",
            headRef = "feat/a+b",
            files = emptyList(),
        )
        assertTrue(resolveAllChangesExpandTarget(deletedSec, null, branch).disabled)
        val branchKept = resolveAllChangesExpandTarget(keptSec, null, branch)
        assertFalse(branchKept.disabled)
        assertEquals("HEAD", branchKept.gitRef)
        assertFalse(branchKept.repoRelative)

        val commit = CommitDetailUi(
            hash = "abcdef1",
            shortHash = "abcdef1",
            parents = listOf("1111111"),
            author = "Dev",
            authorEmail = "",
            timestamp = 0L,
            subject = "msg",
            body = "",
            files = emptyList(),
        )
        assertTrue(resolveCommitExpandTarget(deletedSec, null, commit).disabled)
        val commitKept = resolveCommitExpandTarget(keptSec, null, commit)
        assertFalse(commitKept.disabled)
        assertEquals("abcdef1", commitKept.gitRef)
        assertTrue(commitKept.repoRelative)

        val single = resolveSingleDiffExpandTarget("mod.rs", keptSec, isTruncated = true)
        assertEquals("mod.rs", single.path)
        assertFalse(single.repoRelative)
        assertTrue(single.disableBottomExpand)
        assertTrue(resolveSingleDiffExpandTarget("gone.rs", deletedSec).disabled)

        val commitQs = GitReviewClient.buildDiffContextQueryString(
            cwd = "/repo/crates/redstart-server",
            path = "Cargo.toml",
            gitRef = "abcdef1",
            startLine = 1,
            endLine = 10,
            repoRelative = true,
        )
        assertTrue(commitQs.contains("&ref=abcdef1"))
        assertTrue(commitQs.contains("&root_relative=1"))

        val branchQs = GitReviewClient.buildDiffContextQueryString(
            cwd = "/repo/crates/redstart-server",
            path = "Cargo.toml",
            gitRef = "HEAD",
            startLine = 1,
            endLine = 10,
            repoRelative = false,
        )
        assertTrue(branchQs.contains("&ref=HEAD"))
        assertFalse(branchQs.contains("root_relative"))

        val workingTreeQs = GitReviewClient.buildDiffContextQueryString(
            cwd = "/repo/crates/redstart-server",
            path = "Cargo.toml",
            gitRef = null,
            startLine = 1,
            endLine = 10,
            repoRelative = true,
        )
        assertFalse(workingTreeQs.contains("root_relative"))
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun diffExpandControllerDeduplicatesConcurrentRequestsAndCancelsCleanly() {
        val dispatcher = StandardTestDispatcher()
        val scope = TestScope(dispatcher)
        val patch = listOf(
            "@@ -10,1 +10,1 @@",
            "-a",
            "+b",
            "@@ -40,1 +40,1 @@",
            "-c",
            "+d",
        ).joinToString("\n")
        val rows = parseStructuredDiffRows(patch, null)
        val deferredByRange = mutableMapOf<IntRange, CompletableDeferred<DiffContextSliceUi?>>()
        var callCount = 0

        val observedRepoRelative = mutableListOf<Boolean>()
        val ctrl = DiffExpandController(
            initialGaps = buildInitialHunkGaps(rows, useOldSide = false),
            initialBottom = buildInitialBottomExpand(rows, useOldSide = false),
            target = DiffExpandTarget(path = "a.rs", gitRef = "abc123", repoRelative = true),
            loader = { _, _, start, end, repoRelative ->
                callCount++
                observedRepoRelative.add(repoRelative)
                val d = CompletableDeferred<DiffContextSliceUi?>()
                deferredByRange[start..end] = d
                d.await()
            },
            scope = scope,
        )

        ctrl.expandGap(0, DiffExpandDirection.ALL)
        ctrl.expandGap(3, DiffExpandDirection.DOWN)
        // Re-tapping gap 0 while gap 3 is also in flight must not launch a duplicate request.
        ctrl.expandGap(0, DiffExpandDirection.ALL)
        ctrl.expandBottom()
        ctrl.expandBottom()
        scope.advanceUntilIdle()

        assertEquals(3, callCount)
        assertEquals(listOf(true, true, true), observedRepoRelative)
        assertEquals(setOf("gap:0", "gap:3", "bottom"), ctrl.loadingKeys)

        deferredByRange[1..9]!!.complete(
            DiffContextSliceUi("a.rs", 1, 9, 50, (1..9).map { "line $it" }),
        )
        scope.advanceUntilIdle()
        assertEquals(setOf("gap:3", "bottom"), ctrl.loadingKeys)
        assertTrue(ctrl.gapStates[0]!!.isFullyExpanded)
        assertEquals(9, ctrl.gapStates[0]!!.aboveRows.size)

        // Cancel remaining in-flight jobs and confirm loadingKeys clears.
        ctrl.cancelAll()
        scope.advanceUntilIdle()
        assertTrue(ctrl.loadingKeys.isEmpty())
    }

    @Test
    fun buildHighlightedDiffLineAppliesIntralineBackgroundSpans() {
        val colors = codeCardColorsFor(isDark = true)
        val (_, addText) = buildHighlightedDiffLine(
            line = "+let x = new_val;",
            role = DiffLineRole.ADD,
            spans = listOf(SemanticSpan(1, 3, SemanticTokenKind.KEYWORD)),
            isDark = true,
            colors = colors,
            intraline = listOf(IntralineRange(9, 7)),
        )
        assertTrue(
            "expected addedIntraBg span on new_val",
            addText.spanStyles.any {
                it.item.background == colors.addedIntraBg &&
                    addText.text.substring(it.start, it.end) == "new_val"
            },
        )
        val (_, delText) = buildHighlightedDiffLine(
            line = "-let x = old_val;",
            role = DiffLineRole.DEL,
            spans = listOf(SemanticSpan(1, 3, SemanticTokenKind.KEYWORD)),
            isDark = true,
            colors = colors,
            intraline = listOf(IntralineRange(9, 7)),
        )
        assertTrue(
            "expected removedIntraBg span on old_val",
            delText.spanStyles.any {
                it.item.background == colors.removedIntraBg &&
                    delText.text.substring(it.start, it.end) == "old_val"
            },
        )
    }
}
