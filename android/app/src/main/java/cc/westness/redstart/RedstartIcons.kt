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
