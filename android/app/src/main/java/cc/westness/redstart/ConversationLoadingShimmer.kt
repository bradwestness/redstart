package cc.westness.redstart

import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.foundation.layout.size
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.LocalRedstartTokens

@Composable
internal fun ConversationLoadingShimmer(modifier: Modifier = Modifier) {
    val transition = rememberInfiniteTransition(label = "conversationShimmer")
    val shift by transition.animateFloat(
        initialValue = -350f,
        targetValue = 1150f,
        animationSpec = infiniteRepeatable(
            animation = tween(durationMillis = 1350, easing = LinearEasing),
            repeatMode = RepeatMode.Restart,
        ),
        label = "shimmerShift",
    )

    val base = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.10f)
    val highlight = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.24f)
    val brush = Brush.linearGradient(
        colors = listOf(base, highlight, base),
        start = Offset(shift - 260f, 0f),
        end = Offset(shift, 140f),
    )

    Column(
        modifier = modifier
            .fillMaxSize()
            .clipToBounds()
            .padding(start = 4.dp, end = 4.dp, top = 6.dp, bottom = 12.dp)
            .semantics { contentDescription = "Loading conversation" },
        verticalArrangement = Arrangement.spacedBy(10.dp, Alignment.Bottom),
    ) {
        ShimmerUserBubble(
            brush = brush,
            twoLines = true,
            modifier = Modifier.testTag("shimmerFirstBlock"),
        )
        ShimmerAgentBlock(brush = brush, includeToolRow = true)
        ShimmerUserBubble(brush = brush, twoLines = false)
        ShimmerAgentBlock(brush = brush, includeToolRow = false)
    }
}

@Composable
private fun ShimmerUserBubble(
    brush: Brush,
    twoLines: Boolean,
    modifier: Modifier = Modifier,
) {
    val tokens = LocalRedstartTokens.current
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = tokens.tonalFill,
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            ShimmerBar(brush = brush, modifier = Modifier.fillMaxWidth(0.76f).height(12.dp))
            if (twoLines) {
                ShimmerBar(brush = brush, modifier = Modifier.fillMaxWidth(0.48f).height(12.dp))
            }
        }
    }
}

@Composable
private fun ShimmerAgentBlock(
    brush: Brush,
    includeToolRow: Boolean,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 4.dp, vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(9.dp),
    ) {
        if (includeToolRow) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.padding(bottom = 2.dp),
            ) {
                ShimmerBar(brush = brush, modifier = Modifier.size(14.dp), radiusDp = 999)
                ShimmerBar(brush = brush, modifier = Modifier.width(136.dp).height(11.dp))
            }
        }
        ShimmerBar(brush = brush, modifier = Modifier.fillMaxWidth(0.95f).height(12.dp))
        ShimmerBar(brush = brush, modifier = Modifier.fillMaxWidth(0.86f).height(12.dp))
        ShimmerBar(brush = brush, modifier = Modifier.fillMaxWidth(0.60f).height(12.dp))
    }
}

@Composable
private fun ShimmerBar(
    brush: Brush,
    modifier: Modifier,
    radiusDp: Int = 6,
) {
    Box(
        modifier = modifier
            .clip(RoundedCornerShape(radiusDp.dp))
            .background(brush),
    )
}

@Composable
internal fun FilePreviewLoadingPane(
    title: String,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Column(modifier = modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            IconButton(onClick = onBack) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back")
            }
            Text(
                text = title,
                style = MaterialTheme.typography.titleSmall.copy(fontFamily = FontFamily.Monospace),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
        }
        HorizontalDivider()
        FileViewerLoadingShimmer(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 14.dp),
        )
    }
}

@Composable
internal fun FilePreviewErrorPane(
    error: FilePreviewErrorUi,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Column(modifier = modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            IconButton(onClick = onBack) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back")
            }
            Text(
                text = error.title,
                style = MaterialTheme.typography.titleSmall.copy(fontFamily = FontFamily.Monospace),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
        }
        HorizontalDivider()
        Surface(
            shape = RoundedCornerShape(12.dp),
            color = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.55f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.45f)),
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp)
                .testTag("fileViewerPreviewError"),
        ) {
            Row(
                modifier = Modifier.padding(14.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Icon(
                    imageVector = Icons.Default.ErrorOutline,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.error,
                    modifier = Modifier.size(22.dp),
                )
                Text(
                    text = error.message,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onErrorContainer,
                )
            }
        }
    }
}

@Composable
internal fun FileViewerLoadingShimmer(modifier: Modifier = Modifier) {
    val transition = rememberInfiniteTransition(label = "fileViewerShimmer")
    val shift by transition.animateFloat(
        initialValue = -350f,
        targetValue = 1150f,
        animationSpec = infiniteRepeatable(
            animation = tween(durationMillis = 1350, easing = LinearEasing),
            repeatMode = RepeatMode.Restart,
        ),
        label = "fileShimmerShift",
    )
    val base = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.10f)
    val highlight = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.24f)
    val brush = Brush.linearGradient(
        colors = listOf(base, highlight, base),
        start = Offset(shift - 260f, 0f),
        end = Offset(shift, 120f),
    )
    val lineWidths = listOf(0.36f, 0.72f, 0.86f, 0.54f, 0.78f, 0.28f, 0.90f, 0.64f, 0.74f, 0.46f, 0.82f, 0.58f)

    Surface(
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.30f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.55f)),
        modifier = modifier
            .testTag("fileViewerLoadingShimmer")
            .semantics { contentDescription = "Loading file contents" },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            lineWidths.forEachIndexed { idx, widthFrac ->
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    ShimmerBar(brush = brush, modifier = Modifier.width(24.dp).height(10.dp), radiusDp = 4)
                    if (idx % 4 == 2) Spacer(Modifier.width(16.dp))
                    ShimmerBar(brush = brush, modifier = Modifier.fillMaxWidth(widthFrac).height(11.dp), radiusDp = 5)
                }
            }
        }
    }
}

@Composable
internal fun AccountQuotaLoadingShimmer(modifier: Modifier = Modifier) {
    val transition = rememberInfiniteTransition(label = "accountQuotaShimmer")
    val shift by transition.animateFloat(
        initialValue = -350f,
        targetValue = 1150f,
        animationSpec = infiniteRepeatable(
            animation = tween(durationMillis = 1350, easing = LinearEasing),
            repeatMode = RepeatMode.Restart,
        ),
        label = "quotaShimmerShift",
    )
    val base = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.10f)
    val highlight = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.24f)
    val brush = Brush.linearGradient(
        colors = listOf(base, highlight, base),
        start = Offset(shift - 260f, 0f),
        end = Offset(shift, 100f),
    )
    val bucketShapes = listOf(
        Triple(0.44f, 0.26f, 0.30f),
        Triple(0.52f, 0.22f, 0.26f),
    )

    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("accountQuotaLoadingShimmer")
            .semantics { contentDescription = "Checking account quota" },
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        ShimmerBar(
            brush = brush,
            modifier = Modifier
                .fillMaxWidth(0.36f)
                .height(11.dp),
            radiusDp = 5,
        )
        bucketShapes.forEach { (labelWeight, gapWeight, metaWeight) ->
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    ShimmerBar(
                        brush = brush,
                        modifier = Modifier
                            .weight(labelWeight)
                            .height(10.dp),
                        radiusDp = 5,
                    )
                    Spacer(Modifier.weight(gapWeight))
                    ShimmerBar(
                        brush = brush,
                        modifier = Modifier
                            .weight(metaWeight)
                            .height(10.dp),
                        radiusDp = 5,
                    )
                }
                ShimmerBar(
                    brush = brush,
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(6.dp),
                    radiusDp = 999,
                )
            }
        }
    }
}

@Composable
internal fun AgentHubLoadingShimmer(modifier: Modifier = Modifier) {
    val transition = rememberInfiniteTransition(label = "agentHubShimmer")
    val shift by transition.animateFloat(
        initialValue = -320f,
        targetValue = 980f,
        animationSpec = infiniteRepeatable(
            animation = tween(durationMillis = 1250, easing = LinearEasing),
            repeatMode = RepeatMode.Restart,
        ),
        label = "agentHubShimmerShift",
    )
    val base = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.10f)
    val highlight = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.24f)
    val brush = Brush.linearGradient(
        colors = listOf(base, highlight, base),
        start = Offset(shift - 260f, 0f),
        end = Offset(shift, 120f),
    )
    val rowShapes = listOf(
        Pair(0.54f, 0.68f),
        Pair(0.66f, 0.52f),
        Pair(0.46f, 0.74f),
        Pair(0.60f, 0.58f),
    )

    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("agentHubLoadingShimmer")
            .semantics { contentDescription = "Loading Agent Hub" }
            .padding(horizontal = 14.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        rowShapes.forEach { (titleFraction, metaFraction) ->
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                verticalAlignment = Alignment.Top,
            ) {
                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                    modifier = Modifier.padding(top = 2.dp),
                ) {
                    ShimmerBar(brush = brush, modifier = Modifier.size(12.dp), radiusDp = 999)
                    ShimmerBar(brush = brush, modifier = Modifier.width(2.dp).height(34.dp), radiusDp = 999)
                }
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(7.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        ShimmerBar(brush = brush, modifier = Modifier.width(46.dp).height(14.dp), radiusDp = 999)
                        ShimmerBar(
                            brush = brush,
                            modifier = Modifier.weight(1f).fillMaxWidth(titleFraction).height(12.dp),
                            radiusDp = 6,
                        )
                        ShimmerBar(brush = brush, modifier = Modifier.width(52.dp).height(14.dp), radiusDp = 999)
                    }
                    ShimmerBar(
                        brush = brush,
                        modifier = Modifier.fillMaxWidth(metaFraction).height(10.dp),
                        radiusDp = 5,
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        ShimmerBar(brush = brush, modifier = Modifier.width(54.dp).height(20.dp), radiusDp = 999)
                        ShimmerBar(brush = brush, modifier = Modifier.width(48.dp).height(20.dp), radiusDp = 999)
                    }
                }
            }
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
        }
    }
}
