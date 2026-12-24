package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import cc.westness.redstart.ui.theme.RedstartMonoFontFamily
import uniffi.redstart_core.PtyColor
import uniffi.redstart_core.PtyRow
import uniffi.redstart_core.PtyScreenSnapshot
import uniffi.redstart_core.PtySpan
import uniffi.redstart_core.corePtyColorToArgb

private val TERMINAL_BG_DARK = Color(0xFF0D1016)
private val TERMINAL_FG_DARK = Color(0xFFE6EDF3)

internal fun ptyColorToComposeColor(
    color: PtyColor,
    fallback: Color,
    darkTheme: Boolean,
    resolveArgb: (PtyColor, Boolean) -> UInt? = ::corePtyColorToArgb,
): Color = resolveArgb(color, darkTheme)?.let { Color(it.toLong() and 0xFFFFFFFFL) } ?: fallback

internal fun buildPtyRowAnnotatedString(
    row: PtyRow,
    defaultFg: Color,
    defaultBg: Color,
    cursorBg: Color,
    cursorFg: Color,
    darkTheme: Boolean,
    resolveArgb: (PtyColor, Boolean) -> UInt? = ::corePtyColorToArgb,
): AnnotatedString = buildAnnotatedString {
    for (span in row.spans) {
        val baseStyle = buildPtySpanStyle(span, defaultFg, defaultBg, darkTheme, resolveArgb)
        val style = if (span.isCursor) {
            baseStyle.copy(color = cursorFg, background = cursorBg)
        } else {
            baseStyle
        }
        pushStyle(style)
        append(span.text)
        pop()
    }
}

private fun buildPtySpanStyle(
    span: PtySpan,
    defaultFg: Color,
    defaultBg: Color,
    darkTheme: Boolean,
    resolveArgb: (PtyColor, Boolean) -> UInt?,
): SpanStyle {
    val rawFg = ptyColorToComposeColor(span.fg, defaultFg, darkTheme, resolveArgb)
    val rawBg = ptyColorToComposeColor(span.bg, defaultBg, darkTheme, resolveArgb)
    val fg = if (span.inverse) rawBg else rawFg
    val bg = if (span.inverse) rawFg else rawBg
    return SpanStyle(
        color = fg,
        background = if (bg == defaultBg) Color.Unspecified else bg,
        fontWeight = if (span.bold) FontWeight.Bold else null,
        fontStyle = if (span.italic) FontStyle.Italic else null,
        textDecoration = if (span.underline) TextDecoration.Underline else null,
    )
}
private val TERMINAL_BG_LIGHT = Color(0xFFF8F9FB)
private val TERMINAL_FG_LIGHT = Color(0xFF181C24)

@Composable
internal fun PrivateShellGrid(
    snapshot: PtyScreenSnapshot?,
    fontSizeSp: Float,
    darkTheme: Boolean,
    modifier: Modifier,
    onResize: (UShort, UShort) -> Unit,
    onScrollback: (UInt) -> Unit,
    onTapGrid: () -> Unit,
) {
    val bg = if (darkTheme) TERMINAL_BG_DARK else TERMINAL_BG_LIGHT
    val fg = if (darkTheme) TERMINAL_FG_DARK else TERMINAL_FG_LIGHT
    val cursorBg = MaterialTheme.colorScheme.primary
    val cursorFg = bg
    val measurer = rememberTextMeasurer()
    val lineHeightSp = fontSizeSp * 1.25f
    val cellMetrics = remember(fontSizeSp) {
        measurer.measure(
            text = "M",
            style = TextStyle(
                fontFamily = RedstartMonoFontFamily,
                fontSize = fontSizeSp.sp,
                lineHeight = lineHeightSp.sp,
            ),
        )
    }
    val cellW = cellMetrics.size.width.coerceAtLeast(1)
    val cellH = cellMetrics.size.height.coerceAtLeast(1)
    val latestSnapshot by rememberUpdatedState(snapshot)
    val latestCellH by rememberUpdatedState(cellH)
    val latestOnScrollback by rememberUpdatedState(onScrollback)
    val canScrollback = snapshot != null && !snapshot.alternateScreen && snapshot.scrollbackLen > 0u

    BoxWithConstraints(
        modifier = modifier
            .background(bg)
            .pointerInput(canScrollback) {
                if (!canScrollback) return@pointerInput
                var accumPx = 0f
                detectVerticalDragGestures(
                    onDragEnd = { accumPx = 0f },
                    onDragCancel = { accumPx = 0f },
                    onVerticalDrag = { change, dragAmount ->
                        val cur = latestSnapshot ?: return@detectVerticalDragGestures
                        if (cur.alternateScreen || cur.scrollbackLen == 0u) return@detectVerticalDragGestures
                        change.consume()
                        accumPx += dragAmount
                        val rowPx = latestCellH.toFloat().coerceAtLeast(1f)
                        val delta = (accumPx / rowPx).toInt()
                        if (delta != 0) {
                            accumPx -= delta * rowPx
                            val next = (cur.scrollbackOffset.toLong() + delta)
                                .coerceIn(0L, cur.scrollbackLen.toLong())
                                .toUInt()
                            if (next != cur.scrollbackOffset) latestOnScrollback(next)
                        }
                    },
                )
            }
            .clickable(
                interactionSource = remember { MutableInteractionSource() },
                indication = null,
                onClick = onTapGrid,
            )
            .padding(horizontal = 6.dp, vertical = 4.dp),
    ) {
        val availW = constraints.maxWidth.coerceAtLeast(1)
        val availH = constraints.maxHeight.coerceAtLeast(1)
        val computedCols = (availW / cellW).coerceIn(20, 240).toUShort()
        val computedRows = (availH / cellH).coerceIn(6, 120).toUShort()

        LaunchedEffect(computedCols, computedRows) {
            onResize(computedCols, computedRows)
        }

        Column(modifier = Modifier.fillMaxSize()) {
            val lines = snapshot?.lines.orEmpty()
            for (rowIdx in lines.indices) {
                val annotated = buildPtyRowAnnotatedString(
                    row = lines[rowIdx],
                    defaultFg = fg,
                    defaultBg = bg,
                    cursorBg = cursorBg,
                    cursorFg = cursorFg,
                    darkTheme = darkTheme,
                )
                Text(
                    text = annotated,
                    fontFamily = RedstartMonoFontFamily,
                    fontSize = fontSizeSp.sp,
                    lineHeight = lineHeightSp.sp,
                    softWrap = false,
                    maxLines = 1,
                    overflow = TextOverflow.Clip,
                )
            }
        }

        val scrollOffset = snapshot?.scrollbackOffset ?: 0u
        if (scrollOffset > 0u) {
            Surface(
                shape = RoundedCornerShape(999.dp),
                color = MaterialTheme.colorScheme.primaryContainer,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.5f)),
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .padding(8.dp)
                    .clickable { onScrollback(0u) },
            ) {
                Text(
                    text = "Jump to live",
                    style = MaterialTheme.typography.labelSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onPrimaryContainer,
                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                )
            }
        }
    }
}
