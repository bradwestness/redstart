package cc.westness.redstart

import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class CodeFoldTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()
    @Test
    fun parseSemanticHighlightJsonParsesValidFoldRangesAndDropsInvalid() {
        val json = JSONObject(
            """
            {
              "language": "Rust",
              "lines": [[], [], [], [], [], []],
              "folds": [[0, 5, 0], [1, 3, 1], [4, 2, 0], [-1, 3, 0], [2, 2, 0]]
            }
            """.trimIndent(),
        )
        val parsed = parseSemanticHighlightJson(json)
        assertNotNull(parsed)
        assertEquals(
            listOf(
                FoldRangeUi(0, 5, SemanticFoldKind.REGION),
                FoldRangeUi(1, 3, SemanticFoldKind.COMMENT),
            ),
            parsed!!.folds,
        )
    }

    @Test
    fun normalizeAndComputeVisibleIndicesEnforcesStrictNesting() {
        val normalized = normalizeFoldRanges(
            folds = listOf(
                FoldRangeUi(0, 10, SemanticFoldKind.REGION),
                FoldRangeUi(2, 5, SemanticFoldKind.REGION),
                FoldRangeUi(4, 8, SemanticFoldKind.REGION), // crosses [2, 5] -> dropped
                FoldRangeUi(0, 7, SemanticFoldKind.COMMENT), // duplicate start -> REGION wins
                FoldRangeUi(9, 15, SemanticFoldKind.REGION), // out of bounds -> dropped
            ),
            rowCount = 12,
        )
        assertEquals(
            listOf(
                FoldRangeUi(0, 10, SemanticFoldKind.REGION),
                FoldRangeUi(2, 5, SemanticFoldKind.REGION),
            ),
            normalized,
        )

        val foldByStart = normalized.associateBy { it.start }
        val innerCollapsed = computeVisibleFoldIndices(12, foldByStart, setOf(2))
        assertEquals(listOf(0, 1, 2, 6, 7, 8, 9, 10, 11), innerCollapsed)

        val outerAndInnerCollapsed = computeVisibleFoldIndices(12, foldByStart, setOf(0, 2))
        assertEquals(listOf(0, 11), outerAndInnerCollapsed)

        assertEquals(setOf(0), foldTopLevelStarts(normalized))
    }

    @Test
    fun splitUnifiedDiffByFileRebasesMultiFileFoldsIntoLocalSectionCoordinates() {
        val diff = listOf(
            "diff --git a/a.rs b/a.rs", // 0
            "--- a/a.rs",               // 1
            "+++ b/a.rs",               // 2
            "@@ -1,3 +1,3 @@",          // 3 -> local 0 in a.rs
            " fn a() {",                // 4 -> local 1
            "+  ok();",                 // 5 -> local 2
            " }",                       // 6 -> local 3
            "diff --git a/b.rs b/b.rs", // 7
            "--- a/b.rs",               // 8
            "+++ b/b.rs",               // 9
            "@@ -1,4 +1,4 @@",          // 10 -> local 0 in b.rs
            "+fn b() {",                // 11 -> local 1
            "+  x();",                  // 12 -> local 2
            "+  y();",                  // 13 -> local 3
            "+}",                       // 14 -> local 4
        ).joinToString("\n")
        val hl = SemanticHighlightUi(
            language = "Rust",
            lines = List(15) { emptyList() },
            folds = listOf(
                FoldRangeUi(3, 6, SemanticFoldKind.HUNK),
                FoldRangeUi(4, 6, SemanticFoldKind.REGION),
                FoldRangeUi(10, 14, SemanticFoldKind.HUNK),
                FoldRangeUi(11, 14, SemanticFoldKind.REGION),
            ),
        )
        val sections = splitUnifiedDiffByFile(diff, hl)
        assertEquals(2, sections.size)
        assertEquals(
            listOf(
                FoldRangeUi(0, 3, SemanticFoldKind.HUNK),
                FoldRangeUi(1, 3, SemanticFoldKind.REGION),
            ),
            sections[0].highlight?.folds,
        )
        assertEquals(
            listOf(
                FoldRangeUi(0, 4, SemanticFoldKind.HUNK),
                FoldRangeUi(1, 4, SemanticFoldKind.REGION),
            ),
            sections[1].highlight?.folds,
        )
    }

    @Test
    fun activeCollapsedStartsDropsFullyExpandedHunksWhileKeepingOthers() {
        val gaps = mapOf(
            0 to HunkGapState(gapStart = 4, gapEnd = 3, delta = 0, isFirstHunk = true),
            6 to HunkGapState(gapStart = 10, gapEnd = 15, delta = 0, isFirstHunk = false),
        )
        assertEquals(
            setOf(2, 6),
            activeCollapsedStarts(collapsedStarts = setOf(0, 2, 6), gapStates = gaps),
        )
    }

    @Test
    fun expandingCollapsedHunkGapToCompletionUnfoldsHunkRowsOnAndroid() {
        val patch = listOf(
            "@@ -4,3 +4,3 @@ fn demo()",
            " fn demo() {",
            "+  changed_line();",
            " }",
        ).joinToString("\n")
        val highlight = SemanticHighlightUi(
            language = "Rust",
            lines = List(4) { emptyList() },
            folds = listOf(FoldRangeUi(0, 3, SemanticFoldKind.HUNK)),
        )
        composeRule.setContent {
            MaterialTheme {
                StructuredDiffTable(
                    patch = patch,
                    highlight = highlight,
                    expandTarget = DiffExpandTarget(path = "src/demo.rs"),
                    onLoadContext = { path, _, start, end, _ ->
                        DiffContextSliceUi(
                            path = path,
                            startLine = start,
                            endLine = end,
                            totalLines = 10,
                            lines = (start..end).map { "ctx_line_$it" },
                        )
                    },
                )
            }
        }

        composeRule.onNodeWithText("  changed_line();").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Fold block").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText("  changed_line();").assertDoesNotExist()
        composeRule.onNodeWithText("… 3 lines hidden").assertIsDisplayed()

        composeRule.onNodeWithText("Expand 3").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithText("Expand 3").assertDoesNotExist()
        composeRule.onNodeWithText("ctx_line_1").assertIsDisplayed()
        composeRule.onNodeWithText("  changed_line();").assertIsDisplayed()
    }
}
