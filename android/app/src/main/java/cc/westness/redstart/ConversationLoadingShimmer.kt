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
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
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
import androidx.compose.ui.unit.dp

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
            widthFraction = 0.78f,
            twoLines = true,
            modifier = Modifier.testTag("shimmerFirstBlock"),
        )
        ShimmerAgentBlock(brush = brush, includeCard = true)
        ShimmerUserBubble(brush = brush, widthFraction = 0.62f, twoLines = false)
        ShimmerAgentBlock(brush = brush, includeCard = false)
    }
}

@Composable
private fun ShimmerUserBubble(
    brush: Brush,
    widthFraction: Float,
    twoLines: Boolean,
    modifier: Modifier = Modifier,
) {
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.22f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.22f)),
        modifier = modifier.fillMaxWidth(widthFraction),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            ShimmerBar(brush = brush, modifier = Modifier.fillMaxWidth(0.88f).height(12.dp))
            if (twoLines) {
                ShimmerBar(brush = brush, modifier = Modifier.fillMaxWidth(0.54f).height(12.dp))
            }
        }
    }
}

@Composable
private fun ShimmerAgentBlock(
    brush: Brush,
    includeCard: Boolean,
) {
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.32f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.55f)),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(9.dp),
        ) {
            if (includeCard) {
                ShimmerBar(
                    brush = brush,
                    modifier = Modifier
                        .width(96.dp)
                        .height(18.dp),
                    radiusDp = 999,
                )
            }
            ShimmerBar(brush = brush, modifier = Modifier.fillMaxWidth(0.95f).height(12.dp))
            ShimmerBar(brush = brush, modifier = Modifier.fillMaxWidth(0.86f).height(12.dp))
            ShimmerBar(brush = brush, modifier = Modifier.fillMaxWidth(0.60f).height(12.dp))
            if (includeCard) {
                ShimmerBar(
                    brush = brush,
                    modifier = Modifier
                        .padding(top = 4.dp)
                        .fillMaxWidth()
                        .height(52.dp),
                    radiusDp = 10,
                )
            }
        }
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
