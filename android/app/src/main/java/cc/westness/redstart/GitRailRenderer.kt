package cc.westness.redstart

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.width
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import uniffi.redstart_core.CoreRailNodeKind
import uniffi.redstart_core.CoreRailTrackKind
import uniffi.redstart_core.CoreSemanticRailRow

private val FALLBACK_RAIL_PALETTE = listOf(
    Color(0xFFF05A28),
    Color(0xFF38BDF8),
    Color(0xFF4ADE80),
    Color(0xFFC084FC),
    Color(0xFFFBBF24),
    Color(0xFFF472B6),
    Color(0xFF2DD4BF),
    Color(0xFFA3E635),
)

internal fun parseRailTrackKind(raw: String): RailTrackKindUi? = when (raw.lowercase()) {
    "pass_through" -> RailTrackKindUi.PASS_THROUGH
    "in_straight" -> RailTrackKindUi.IN_STRAIGHT
    "in_merge" -> RailTrackKindUi.IN_MERGE
    "out_straight" -> RailTrackKindUi.OUT_STRAIGHT
    "out_fork" -> RailTrackKindUi.OUT_FORK
    "out_join" -> RailTrackKindUi.OUT_JOIN
    else -> null
}

internal fun parseRailNodeKind(raw: String): RailNodeKindUi = when (raw.lowercase()) {
    "merge" -> RailNodeKindUi.MERGE
    "root" -> RailNodeKindUi.ROOT
    "tip" -> RailNodeKindUi.TIP
    else -> RailNodeKindUi.COMMIT
}

internal fun parseSemanticRailRow(obj: JSONObject?): SemanticRailRowUi? {
    if (obj == null) return null
    val nodeObj = obj.optJSONObject("node") ?: return null
    val tracksArr = obj.optJSONArray("tracks")
    val tracks = buildList {
        if (tracksArr != null) {
            for (i in 0 until tracksArr.length()) {
                val t = tracksArr.optJSONObject(i) ?: continue
                val kind = parseRailTrackKind(t.optString("kind", "")) ?: continue
                add(
                    RailTrackUi(
                        kind = kind,
                        fromLane = t.optInt("from_lane", 0).coerceAtLeast(0),
                        toLane = t.optInt("to_lane", 0).coerceAtLeast(0),
                        colorIdx = t.optInt("color_idx", 0).coerceAtLeast(0),
                    ),
                )
            }
        }
    }
    return SemanticRailRowUi(
        lanes = obj.optInt("lanes", 1).coerceIn(1, 10),
        node = RailNodeUi(
            lane = nodeObj.optInt("lane", 0).coerceAtLeast(0),
            colorIdx = nodeObj.optInt("color_idx", 0).coerceAtLeast(0),
            kind = parseRailNodeKind(nodeObj.optString("kind", "commit")),
        ),
        tracks = tracks,
    )
}

internal fun fallbackSemanticRailRow(commit: GitGraphCommitUi, maxLanes: Int): SemanticRailRowUi {
    val tracks = buildList {
        commit.passThrough.forEach { col ->
            add(RailTrackUi(RailTrackKindUi.PASS_THROUGH, col, col, col))
        }
        commit.inEdges.forEach { e ->
            val kind = if (e.fromCol == e.toCol) RailTrackKindUi.IN_STRAIGHT else RailTrackKindUi.IN_MERGE
            add(RailTrackUi(kind, e.fromCol, e.toCol, e.colorIdx))
        }
        commit.outEdges.forEach { e ->
            val kind = if (e.fromCol == e.toCol) RailTrackKindUi.OUT_STRAIGHT else RailTrackKindUi.OUT_FORK
            add(RailTrackUi(kind, e.fromCol, e.toCol, e.colorIdx))
        }
    }
    val nodeKind = when {
        commit.parents.size > 1 -> RailNodeKindUi.MERGE
        commit.parents.isEmpty() -> RailNodeKindUi.ROOT
        commit.inEdges.isEmpty() -> RailNodeKindUi.TIP
        else -> RailNodeKindUi.COMMIT
    }
    return SemanticRailRowUi(
        lanes = maxLanes.coerceIn(1, 10),
        node = RailNodeUi(commit.col, commit.colorIdx, nodeKind),
        tracks = tracks,
    )
}

internal fun parseRailPaletteColors(hexList: List<String>): List<Color> {
    if (hexList.isEmpty()) return FALLBACK_RAIL_PALETTE
    val parsed = hexList.mapNotNull { hex ->
        val clean = hex.trim().removePrefix("#")
        if (clean.length != 6) return@mapNotNull null
        val rgb = clean.toLongOrNull(16) ?: return@mapNotNull null
        Color(0xFF000000L or rgb)
    }
    return parsed.ifEmpty { FALLBACK_RAIL_PALETTE }
}

internal fun CoreSemanticRailRow.toSemanticRailRowUi(): SemanticRailRowUi = SemanticRailRowUi(
    lanes = lanes.coerceIn(1, 10),
    node = RailNodeUi(
        lane = node.lane.coerceAtLeast(0),
        colorIdx = node.colorIdx.coerceAtLeast(0),
        kind = when (node.kind) {
            CoreRailNodeKind.MERGE -> RailNodeKindUi.MERGE
            CoreRailNodeKind.ROOT -> RailNodeKindUi.ROOT
            CoreRailNodeKind.TIP -> RailNodeKindUi.TIP
            CoreRailNodeKind.COMMIT -> RailNodeKindUi.COMMIT
        },
    ),
    tracks = tracks.map { t ->
        RailTrackUi(
            kind = when (t.kind) {
                CoreRailTrackKind.PASS_THROUGH -> RailTrackKindUi.PASS_THROUGH
                CoreRailTrackKind.IN_STRAIGHT -> RailTrackKindUi.IN_STRAIGHT
                CoreRailTrackKind.IN_MERGE -> RailTrackKindUi.IN_MERGE
                CoreRailTrackKind.OUT_STRAIGHT -> RailTrackKindUi.OUT_STRAIGHT
                CoreRailTrackKind.OUT_FORK -> RailTrackKindUi.OUT_FORK
                CoreRailTrackKind.OUT_JOIN -> RailTrackKindUi.OUT_JOIN
            },
            fromLane = t.fromLane.coerceAtLeast(0),
            toLane = t.toLane.coerceAtLeast(0),
            colorIdx = t.colorIdx.coerceAtLeast(0),
        )
    },
)

@Composable
internal fun CommitGraphRailCanvas(
    commit: GitGraphCommitUi,
    maxLanes: Int,
    railPaletteHex: List<String> = emptyList(),
) {
    val row = remember(commit, maxLanes) {
        commit.rail ?: fallbackSemanticRailRow(commit, maxLanes)
    }
    SemanticRailRowCanvas(row = row, railPaletteHex = railPaletteHex)
}

@Composable
internal fun SemanticRailRowCanvas(
    row: SemanticRailRowUi,
    railPaletteHex: List<String> = emptyList(),
) {
    val palette = remember(railPaletteHex) { parseRailPaletteColors(railPaletteHex) }
    val laneWidthDp = 14.dp
    val clampedLanes = row.lanes.coerceIn(1, 10)
    val canvasWidth = laneWidthDp * clampedLanes + 12.dp
    val surfaceColor = MaterialTheme.colorScheme.surface

    Canvas(
        modifier = Modifier
            .width(canvasWidth)
            .fillMaxHeight()
            .heightIn(min = 48.dp),
    ) {
        val lanePx = laneWidthDp.toPx()
        val cy = size.height / 2f
        val strokePx = 2.dp.toPx()
        fun xOf(lane: Int): Float = 10.dp.toPx() + lane * lanePx
        fun colorOf(idx: Int): Color = palette[idx.mod(palette.size)]

        row.tracks.forEach { track ->
            val x1 = xOf(track.fromLane)
            val x2 = xOf(track.toLane)
            val c = colorOf(track.colorIdx)
            when (track.kind) {
                RailTrackKindUi.PASS_THROUGH -> drawLine(
                    color = c.copy(alpha = 0.78f),
                    start = Offset(x1, 0f),
                    end = Offset(x1, size.height),
                    strokeWidth = strokePx,
                    cap = StrokeCap.Round,
                )
                RailTrackKindUi.IN_STRAIGHT -> drawLine(
                    color = c,
                    start = Offset(x1, 0f),
                    end = Offset(x2, cy),
                    strokeWidth = strokePx,
                )
                RailTrackKindUi.IN_MERGE -> {
                    val p = Path().apply {
                        moveTo(x1, 0f)
                        cubicTo(x1, cy * 0.65f, x2, cy * 0.35f, x2, cy)
                    }
                    drawPath(p, color = c, style = Stroke(width = strokePx, cap = StrokeCap.Round))
                }
                RailTrackKindUi.OUT_STRAIGHT -> drawLine(
                    color = c,
                    start = Offset(x1, cy),
                    end = Offset(x2, size.height),
                    strokeWidth = strokePx,
                )
                RailTrackKindUi.OUT_FORK, RailTrackKindUi.OUT_JOIN -> {
                    val p = Path().apply {
                        moveTo(x1, cy)
                        cubicTo(
                            x1,
                            cy + (size.height - cy) * 0.65f,
                            x2,
                            cy + (size.height - cy) * 0.35f,
                            x2,
                            size.height,
                        )
                    }
                    drawPath(p, color = c, style = Stroke(width = strokePx, cap = StrokeCap.Round))
                }
            }
        }

        val cx = xOf(row.node.lane)
        val nodeColor = colorOf(row.node.colorIdx)
        if (row.node.kind == RailNodeKindUi.MERGE) {
            drawCircle(color = surfaceColor, radius = 4.5.dp.toPx(), center = Offset(cx, cy))
            drawCircle(
                color = nodeColor,
                radius = 4.5.dp.toPx(),
                center = Offset(cx, cy),
                style = Stroke(width = 2.2.dp.toPx()),
            )
        } else {
            drawCircle(color = nodeColor, radius = 4.dp.toPx(), center = Offset(cx, cy))
        }
    }
}
