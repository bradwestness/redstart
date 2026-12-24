package cc.westness.redstart

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.Measurable
import androidx.compose.ui.layout.Placeable
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.LocalChatTypography
import kotlin.math.max
import kotlin.math.roundToInt

private val MIN_COL_WIDTH = 64.dp
private val MAX_COL_WIDTH = 220.dp
private val CELL_H_PAD = 12.dp
private val CELL_V_PAD = 8.dp
private val HEADER_V_PAD = 9.dp

/**
 * Pure column-width solver for Markdown tables: clamps each column's intrinsic max width into
 * `[minColPx, maxColPx]` and stretches proportionally when the natural total is narrower than
 * `minTablePx` so narrow tables fill their container cleanly without ragged row backgrounds.
 */
internal fun computeTableColumnWidths(
    intrinsicWidths: IntArray,
    minColPx: Int,
    maxColPx: Int,
    minTablePx: Int,
): IntArray {
    if (intrinsicWidths.isEmpty()) return IntArray(0)
    val clamped = IntArray(intrinsicWidths.size) { i ->
        intrinsicWidths[i].coerceIn(minColPx, maxColPx)
    }
    val total = clamped.sum()
    if (minTablePx <= total || total <= 0) return clamped

    val extra = minTablePx - total
    var distributed = 0
    return IntArray(clamped.size) { i ->
        val share = if (i == clamped.lastIndex) {
            extra - distributed
        } else {
            ((extra.toLong() * clamped[i].toLong()) / total.toLong()).toInt()
        }
        distributed += share
        clamped[i] + share
    }
}

private fun tableAlignmentToTextAlign(align: TableAlign): TextAlign = when (align) {
    TableAlign.CENTER -> TextAlign.Center
    TableAlign.RIGHT -> TextAlign.End
    TableAlign.LEFT -> TextAlign.Start
}

private fun tableAlignmentToBoxAlign(align: TableAlign): Alignment = when (align) {
    TableAlign.CENTER -> Alignment.Center
    TableAlign.RIGHT -> Alignment.CenterEnd
    TableAlign.LEFT -> Alignment.CenterStart
}

@Composable
internal fun MarkdownTableCard(
    table: MdBlock.TableBlock,
    codeBg: Color,
    primaryColor: Color,
    isStreaming: Boolean = false,
) {
    val colCount = table.headers.size
    if (colCount == 0) return

    val isDark = MaterialTheme.colorScheme.background.luminance() < 0.5f
    val borderColor = if (isDark) Color(0xFF1E293B) else Color(0xFFD0D7DE)
    val headerBg = if (isDark) Color(0xFF132036) else Color(0xFFEFF2F5)
    val stripeBg = if (isDark) Color(0xFF0D1626) else Color(0xFFF8FAFC)
    val dividerColor = borderColor.copy(alpha = 0.6f)
    val context = LocalContext.current
    val workspaceFileHandler = LocalWorkspaceFileHandler.current
    val openUrl: (String) -> Unit = remember(context) {
        { safeUrl ->
            runCatching {
                context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(safeUrl)))
            }
        }
    }
    val cellStyle = LocalChatTypography.current.tableCellStyle

    Surface(
        shape = RoundedCornerShape(10.dp),
        border = BorderStroke(1.dp, borderColor),
        color = Color.Transparent,
        modifier = Modifier.fillMaxWidth(),
    ) {
        BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
            val density = LocalDensity.current
            val minTablePx = with(density) { maxWidth.roundToPx() }
            val minColPx = with(density) { MIN_COL_WIDTH.roundToPx() }
            val maxColPx = with(density) { MAX_COL_WIDTH.roundToPx() }
            val rowCount = 1 + table.rows.size

            Box(modifier = Modifier.horizontalScroll(rememberScrollState())) {
                MarkdownTableGrid(
                    colCount = colCount,
                    rowCount = rowCount,
                    minTablePx = minTablePx,
                    minColPx = minColPx,
                    maxColPx = maxColPx,
                    colors = TableColors(borderColor, headerBg, stripeBg, dividerColor),
                    isStreaming = isStreaming,
                ) {
                    table.headers.forEachIndexed { c, cell ->
                        val colAlign = table.alignments.getOrElse(c) { TableAlign.LEFT }
                        MarkdownTableCellContent(
                            cell = cell,
                            isHeader = true,
                            colAlign = colAlign,
                            cellStyle = cellStyle,
                            codeBg = codeBg,
                            primaryColor = primaryColor,
                            openUrl = openUrl,
                            workspaceFileHandler = workspaceFileHandler,
                        )
                    }

                    table.rows.forEach { row ->
                        for (c in 0 until colCount) {
                            val cell = row.getOrElse(c) { "" }
                            val colAlign = table.alignments.getOrElse(c) { TableAlign.LEFT }
                            MarkdownTableCellContent(
                                cell = cell,
                                isHeader = false,
                                colAlign = colAlign,
                                cellStyle = cellStyle,
                                codeBg = codeBg,
                                primaryColor = primaryColor,
                                openUrl = openUrl,
                                workspaceFileHandler = workspaceFileHandler,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun MarkdownTableCellContent(
    cell: String,
    isHeader: Boolean,
    colAlign: TableAlign,
    cellStyle: TextStyle,
    codeBg: Color,
    primaryColor: Color,
    openUrl: (String) -> Unit,
    workspaceFileHandler: ((String) -> Unit)?,
) {
    val codeFontFamily = LocalChatTypography.current.codeFontFamily
    val segments = remember(cell) { splitLineWithInlineImages(cell) { MdBlock.TextBlock(it) } }
    val vPad = if (isHeader) HEADER_V_PAD else CELL_V_PAD
    if (segments == null) {
        val formatted = remember(cell, isHeader, codeBg, primaryColor, workspaceFileHandler, codeFontFamily) {
            buildAnnotatedString {
                if (isHeader) {
                    withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) {
                        appendFormattedRuns(cell, codeBg, primaryColor, openUrl, workspaceFileHandler, codeFontFamily)
                    }
                } else {
                    appendFormattedRuns(cell, codeBg, primaryColor, openUrl, workspaceFileHandler, codeFontFamily)
                }
            }
        }
        Box(
            contentAlignment = tableAlignmentToBoxAlign(colAlign),
            modifier = Modifier.padding(horizontal = CELL_H_PAD, vertical = vPad),
        ) {
            Text(
                text = formatted,
                style = cellStyle,
                textAlign = tableAlignmentToTextAlign(colAlign),
            )
        }
        return
    }
    val colHorizontalAlign = when (colAlign) {
        TableAlign.CENTER -> Alignment.CenterHorizontally
        TableAlign.RIGHT -> Alignment.End
        TableAlign.LEFT -> Alignment.Start
    }
    Column(
        horizontalAlignment = colHorizontalAlign,
        verticalArrangement = Arrangement.spacedBy(6.dp),
        modifier = Modifier
            .widthIn(min = 180.dp)
            .padding(horizontal = CELL_H_PAD, vertical = vPad),
    ) {
        segments.forEach { seg ->
            when (seg) {
                is MdBlock.ImageBlock -> MarkdownImageCard(alt = seg.alt, url = seg.url)
                is MdBlock.TextBlock -> {
                    val formatted = remember(seg.text, isHeader, codeBg, primaryColor, workspaceFileHandler, codeFontFamily) {
                        buildAnnotatedString {
                            if (isHeader) {
                                withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) {
                                    appendFormattedRuns(seg.text, codeBg, primaryColor, openUrl, workspaceFileHandler, codeFontFamily)
                                }
                            } else {
                                appendFormattedRuns(seg.text, codeBg, primaryColor, openUrl, workspaceFileHandler, codeFontFamily)
                            }
                        }
                    }
                    Text(
                        text = formatted,
                        style = cellStyle,
                        textAlign = tableAlignmentToTextAlign(colAlign),
                    )
                }
                else -> Unit
            }
        }
    }
}

private data class TableColors(
    val border: Color,
    val headerBg: Color,
    val stripeBg: Color,
    val rowDivider: Color,
)

private fun DrawScope.drawTableBackdrop(
    rowCount: Int,
    rowOffsets: IntArray,
    colors: TableColors,
    headerStrokePx: Float,
    dividerStrokePx: Float,
) {
    if (rowCount <= 0) return
    val w = size.width
    val headerH = (rowOffsets[1] - rowOffsets[0]).toFloat()
    if (headerH > 0f) {
        drawRect(color = colors.headerBg, topLeft = Offset.Zero, size = Size(w, headerH))
    }
    for (r in 1 until rowCount) {
        if ((r - 1) % 2 == 1) {
            val top = rowOffsets[r].toFloat()
            val h = (rowOffsets[r + 1] - rowOffsets[r]).toFloat()
            if (h > 0f) {
                drawRect(color = colors.stripeBg, topLeft = Offset(0f, top), size = Size(w, h))
            }
        }
    }
    if (rowCount > 1) {
        val hy = rowOffsets[1].toFloat()
        drawLine(colors.border, Offset(0f, hy), Offset(w, hy), strokeWidth = headerStrokePx)
    }
    for (r in 2 until rowCount) {
        val y = rowOffsets[r].toFloat()
        drawLine(colors.rowDivider, Offset(0f, y), Offset(w, y), strokeWidth = dividerStrokePx)
    }
}

private fun measureIntrinsicColumnWidths(
    measurables: List<Measurable>,
    rowCount: Int,
    colCount: Int,
): IntArray {
    val intrinsicCols = IntArray(colCount)
    val totalCells = minOf(measurables.size, rowCount * colCount)
    for (idx in 0 until totalCells) {
        val c = idx % colCount
        val w = measurables[idx].maxIntrinsicWidth(Constraints.Infinity)
        if (w > intrinsicCols[c]) intrinsicCols[c] = w
    }
    return intrinsicCols
}

private fun measureTableCells(
    measurables: List<Measurable>,
    rowCount: Int,
    colCount: Int,
    colWidths: IntArray,
    rowHeights: IntArray,
): List<Placeable> {
    val placeables = ArrayList<Placeable>(measurables.size)
    for (r in 0 until rowCount) {
        var maxH = 0
        for (c in 0 until colCount) {
            val idx = r * colCount + c
            if (idx < measurables.size) {
                val p = measurables[idx].measure(Constraints.fixedWidth(colWidths[c]))
                placeables.add(p)
                maxH = max(maxH, p.height)
            }
        }
        rowHeights[r] = maxH
    }
    return placeables
}

@Suppress("LongParameterList")
@Composable
private fun MarkdownTableGrid(
    colCount: Int,
    rowCount: Int,
    minTablePx: Int,
    minColPx: Int,
    maxColPx: Int,
    colors: TableColors,
    isStreaming: Boolean,
    content: @Composable () -> Unit,
) {
    val rowOffsets = remember(rowCount) { IntArray(rowCount + 1) }
    val colOffsets = remember(colCount) { IntArray(colCount + 1) }
    val peakIntrinsicCols = remember(colCount) { IntArray(colCount) }
    val density = LocalDensity.current
    val headerStrokePx = with(density) { 1.dp.toPx() }
    val dividerStrokePx = with(density) { 0.75.dp.toPx() }

    Layout(
        content = content,
        modifier = Modifier
            .background(Color.Transparent)
            .drawBehind { drawTableBackdrop(rowCount, rowOffsets, colors, headerStrokePx, dividerStrokePx) },
    ) { measurables, _ ->
        val intrinsicCols = measureIntrinsicColumnWidths(measurables, rowCount, colCount)
        if (isStreaming) {
            for (c in 0 until colCount) {
                if (intrinsicCols[c] > peakIntrinsicCols[c]) {
                    peakIntrinsicCols[c] = intrinsicCols[c]
                } else {
                    intrinsicCols[c] = peakIntrinsicCols[c]
                }
            }
        }
        val colWidths = computeTableColumnWidths(intrinsicCols, minColPx, maxColPx, minTablePx)
        colOffsets[0] = 0
        for (c in 0 until colCount) colOffsets[c + 1] = colOffsets[c] + colWidths[c]

        val rowHeights = IntArray(rowCount)
        val placeables = measureTableCells(measurables, rowCount, colCount, colWidths, rowHeights)
        rowOffsets[0] = 0
        for (r in 0 until rowCount) rowOffsets[r + 1] = rowOffsets[r] + rowHeights[r]

        layout(colOffsets[colCount], rowOffsets[rowCount]) {
            for (r in 0 until rowCount) {
                val rowTop = rowOffsets[r]
                val rowH = rowHeights[r]
                for (c in 0 until colCount) {
                    val idx = r * colCount + c
                    if (idx < placeables.size) {
                        val p = placeables[idx]
                        p.placeRelative(colOffsets[c], rowTop + ((rowH - p.height) / 2f).roundToInt())
                    }
                }
            }
        }
    }
}
