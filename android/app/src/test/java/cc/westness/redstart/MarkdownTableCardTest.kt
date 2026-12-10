package cc.westness.redstart

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import cc.westness.redstart.ui.theme.RedstartTheme
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class MarkdownTableCardTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    @Test
    fun computeTableColumnWidths_clampsAndExpandsToFillNarrowContainers() {
        assertArrayEquals(
            intArrayOf(120, 180, 100),
            computeTableColumnWidths(intArrayOf(120, 180, 100), minColPx = 64, maxColPx = 220, minTablePx = 300),
        )
        assertArrayEquals(
            intArrayOf(64, 220),
            computeTableColumnWidths(intArrayOf(20, 500), minColPx = 64, maxColPx = 220, minTablePx = 200),
        )
        val stretched = computeTableColumnWidths(intArrayOf(80, 80, 80), minColPx = 64, maxColPx = 220, minTablePx = 360)
        assertEquals(360, stretched.sum())
        assertArrayEquals(intArrayOf(120, 120, 120), stretched)
    }

    @Test
    fun markdownTableCard_alignsColumnsVerticallyAcrossVaryingRowWidths() {
        val table = MdBlock.TableBlock(
            headers = listOf("Benchmark", "Qwen4-35B-A3B", "Qwen3.8-27B"),
            alignments = listOf(TableAlign.LEFT, TableAlign.LEFT, TableAlign.LEFT),
            rows = listOf(
                listOf("HealthBench Professional", "47.4", "29.8"),
                listOf("GPQA", "86.9", "89.2"),
            ),
        )
        composeRule.setContent {
            RedstartTheme {
                MarkdownTableCard(
                    table = table,
                    codeBg = Color(0xFF1E293B),
                    primaryColor = Color(0xFF818CF8),
                )
            }
        }

        val col2Row1 = composeRule.onNodeWithText("47.4").getUnclippedBoundsInRoot().left.value
        val col2Row2 = composeRule.onNodeWithText("86.9").getUnclippedBoundsInRoot().left.value
        val col3Row1 = composeRule.onNodeWithText("29.8").getUnclippedBoundsInRoot().left.value
        val col3Row2 = composeRule.onNodeWithText("89.2").getUnclippedBoundsInRoot().left.value

        assertEquals(col2Row1, col2Row2, 0.5f)
        assertEquals(col3Row1, col3Row2, 0.5f)
    }
}
