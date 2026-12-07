package cc.westness.redstart

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.unit.dp

internal val PanelRightOpenIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "PanelRightOpen",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        val stroke = SolidColor(Color.Black)
        path(
            stroke = stroke,
            strokeLineWidth = 2f,
            strokeLineCap = StrokeCap.Round,
            strokeLineJoin = StrokeJoin.Round,
        ) {
            moveTo(5f, 3f)
            horizontalLineTo(19f)
            quadTo(21f, 3f, 21f, 5f)
            verticalLineTo(19f)
            quadTo(21f, 21f, 19f, 21f)
            horizontalLineTo(5f)
            quadTo(3f, 21f, 3f, 19f)
            verticalLineTo(5f)
            quadTo(3f, 3f, 5f, 3f)
            close()
            moveTo(15f, 3f)
            verticalLineTo(21f)
            moveTo(10f, 15f)
            lineTo(7f, 12f)
            lineTo(10f, 9f)
        }
    }.build()
}

internal val PanelRightCloseIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "PanelRightClose",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).apply {
        val stroke = SolidColor(Color.Black)
        path(
            stroke = stroke,
            strokeLineWidth = 2f,
            strokeLineCap = StrokeCap.Round,
            strokeLineJoin = StrokeJoin.Round,
        ) {
            moveTo(5f, 3f)
            horizontalLineTo(19f)
            quadTo(21f, 3f, 21f, 5f)
            verticalLineTo(19f)
            quadTo(21f, 21f, 19f, 21f)
            horizontalLineTo(5f)
            quadTo(3f, 21f, 3f, 19f)
            verticalLineTo(5f)
            quadTo(3f, 3f, 5f, 3f)
            close()
            moveTo(15f, 3f)
            verticalLineTo(21f)
            moveTo(8f, 9f)
            lineTo(11f, 12f)
            lineTo(8f, 15f)
        }
    }.build()
}

private fun lucideStrokeVector(
    name: String,
    block: androidx.compose.ui.graphics.vector.PathBuilder.() -> Unit,
): ImageVector = ImageVector.Builder(
    name = name,
    defaultWidth = 24.dp,
    defaultHeight = 24.dp,
    viewportWidth = 24f,
    viewportHeight = 24f,
).apply {
    path(
        stroke = SolidColor(Color.Black),
        strokeLineWidth = 2f,
        strokeLineCap = StrokeCap.Round,
        strokeLineJoin = StrokeJoin.Round,
        pathBuilder = block,
    )
}.build()

private fun androidx.compose.ui.graphics.vector.PathBuilder.foldedFileOutline() {
    moveTo(15f, 2f)
    horizontalLineTo(6f)
    quadTo(4f, 2f, 4f, 4f)
    verticalLineTo(20f)
    quadTo(4f, 22f, 6f, 22f)
    horizontalLineTo(18f)
    quadTo(20f, 22f, 20f, 20f)
    verticalLineTo(7f)
    close()
    moveTo(14f, 2f)
    verticalLineTo(6f)
    quadTo(14f, 8f, 16f, 8f)
    horizontalLineTo(20f)
}

internal val FileCleanIcon: ImageVector by lazy {
    lucideStrokeVector("FileClean") {
        foldedFileOutline()
    }
}

internal val FilePlusIcon: ImageVector by lazy {
    lucideStrokeVector("FilePlus") {
        foldedFileOutline()
        moveTo(9f, 15f)
        horizontalLineTo(15f)
        moveTo(12f, 12f)
        verticalLineTo(18f)
    }
}

internal val FileMinusIcon: ImageVector by lazy {
    lucideStrokeVector("FileMinus") {
        foldedFileOutline()
        moveTo(9f, 15f)
        horizontalLineTo(15f)
    }
}

internal val FileDiffIcon: ImageVector by lazy {
    lucideStrokeVector("FileDiff") {
        foldedFileOutline()
        moveTo(9f, 10f)
        horizontalLineTo(15f)
        moveTo(12f, 7f)
        verticalLineTo(13f)
        moveTo(9f, 17f)
        horizontalLineTo(15f)
    }
}

internal val FileInputIcon: ImageVector by lazy {
    lucideStrokeVector("FileInput") {
        moveTo(4f, 22f)
        horizontalLineTo(18f)
        quadTo(20f, 22f, 20f, 20f)
        verticalLineTo(7f)
        lineTo(15f, 2f)
        horizontalLineTo(6f)
        quadTo(4f, 2f, 4f, 4f)
        verticalLineTo(8f)
        moveTo(14f, 2f)
        verticalLineTo(6f)
        quadTo(14f, 8f, 16f, 8f)
        horizontalLineTo(20f)
        moveTo(2f, 15f)
        horizontalLineTo(12f)
        moveTo(9f, 18f)
        lineTo(12f, 15f)
        lineTo(9f, 12f)
    }
}

internal val GitBranchIcon: ImageVector by lazy {
    lucideStrokeVector("GitBranch") {
        moveTo(6f, 3f)
        verticalLineTo(15f)
        // Top-right branch dot (cx=18, cy=6, r=3)
        moveTo(21f, 6f)
        arcTo(3f, 3f, 0f, isMoreThanHalf = true, isPositiveArc = true, 15f, 6f)
        arcTo(3f, 3f, 0f, isMoreThanHalf = true, isPositiveArc = true, 21f, 6f)
        // Bottom-left dot (cx=6, cy=18, r=3)
        moveTo(9f, 18f)
        arcTo(3f, 3f, 0f, isMoreThanHalf = true, isPositiveArc = true, 3f, 18f)
        arcTo(3f, 3f, 0f, isMoreThanHalf = true, isPositiveArc = true, 9f, 18f)
        // Connecting curve from (18,9) to (9,18)
        moveTo(18f, 9f)
        quadTo(18f, 18f, 9f, 18f)
    }
}
