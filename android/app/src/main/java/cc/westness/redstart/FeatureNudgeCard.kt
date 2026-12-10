package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AutoAwesome
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Download
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

@Stable
internal class NudgeAnchorRegistry {
    private val entries = LinkedHashMap<NudgeId, LinkedHashMap<Any, Rect>>()
    private val activeOverlays = LinkedHashSet<Any>()
    var version by mutableIntStateOf(0)
        private set

    val hasRegisteredOverlay: Boolean
        get() {
            val rev = version
            return rev >= 0 && activeOverlays.isNotEmpty()
        }

    fun update(id: NudgeId, rect: Rect, token: Any = id) {
        if (rect.width > 0f && rect.height > 0f) {
            val bucket = entries.getOrPut(id) { LinkedHashMap() }
            if (bucket[token] != rect) {
                bucket[token] = rect
                version++
            }
        } else {
            remove(id, token)
        }
    }

    fun remove(id: NudgeId, token: Any = id) {
        val bucket = entries[id] ?: return
        if (bucket.remove(token) != null) {
            if (bucket.isEmpty()) entries.remove(id)
            version++
        }
    }

    fun registerOverlay(token: Any) {
        if (activeOverlays.add(token)) version++
    }

    fun unregisterOverlay(token: Any) {
        if (activeOverlays.remove(token)) version++
    }

    fun availableIds(viewportWidthPx: Int = 0, viewportHeightPx: Int = 0): Set<NudgeId> {
        val rev = version
        if (rev < 0) return emptySet()
        return entries.keys.filterTo(LinkedHashSet()) { id ->
            resolveRect(id, viewportWidthPx, viewportHeightPx) != null
        }
    }

    fun resolveRect(id: NudgeId, viewportWidthPx: Int = 0, viewportHeightPx: Int = 0): Rect? {
        val rev = version
        if (rev < 0) return null
        val bucket = entries[id] ?: return null
        if (viewportWidthPx <= 0 || viewportHeightPx <= 0) {
            return bucket.values.lastOrNull()
        }
        val vw = viewportWidthPx.toFloat()
        val vh = viewportHeightPx.toFloat()
        return bucket.values.lastOrNull { r ->
            r.right > 0f && r.left < vw && r.bottom > 0f && r.top < vh
        }
    }
}

internal data class NudgePlacement(
    val leftPx: Int,
    val topPx: Int,
    val cardWidthPx: Int,
    val arrowLocalXPx: Float,
    val placeAbove: Boolean,
)

internal fun computeNudgePlacement(
    anchorRect: Rect,
    containerWidthPx: Int,
    containerHeightPx: Int,
    maxCardWidthPx: Int,
    estCardHeightPx: Int,
    marginPx: Int,
    gapPx: Int,
    topInsetPx: Int = 0,
    bottomInsetPx: Int = 0,
): NudgePlacement {
    val cardWidthPx = minOf(maxCardWidthPx, (containerWidthPx - marginPx * 2).coerceAtLeast(180))
    val safeTop = topInsetPx + marginPx
    val safeBottom = (containerHeightPx - bottomInsetPx - marginPx).coerceAtLeast(safeTop)
    val spaceBelow = safeBottom - (anchorRect.bottom + gapPx)
    val spaceAbove = (anchorRect.top - gapPx) - safeTop
    val fitsBelow = spaceBelow >= estCardHeightPx
    val fitsAbove = spaceAbove >= estCardHeightPx
    val placeAbove = when {
        fitsBelow -> false
        fitsAbove -> true
        else -> spaceAbove > spaceBelow
    }
    val maxTop = (safeBottom - estCardHeightPx).coerceAtLeast(safeTop)
    val rawTop = if (placeAbove) {
        (anchorRect.top - estCardHeightPx - gapPx).roundToInt()
    } else {
        (anchorRect.bottom + gapPx).roundToInt()
    }
    val clampedTop = rawTop.coerceIn(safeTop, maxTop)
    val anchorCenterX = (anchorRect.left + anchorRect.right) / 2f
    val maxLeft = (containerWidthPx - cardWidthPx - marginPx).coerceAtLeast(marginPx)
    val clampedLeft = (anchorCenterX - cardWidthPx / 2f).roundToInt().coerceIn(marginPx, maxLeft)
    val arrowLocalX = (anchorCenterX - clampedLeft).coerceIn(28f, (cardWidthPx - 28).toFloat())
    return NudgePlacement(
        leftPx = clampedLeft,
        topPx = clampedTop,
        cardWidthPx = cardWidthPx,
        arrowLocalXPx = arrowLocalX,
        placeAbove = placeAbove,
    )
}

@Composable
internal fun rememberAvailableServerUpdate(
    state: RedstartUiState,
    transport: ServerSelfUpdateTransport = ServerSelfUpdateApi,
): ServerUpdateNudgeInfo? {
    val selfUpdateSupported = state.serverHandshake?.isSelfUpdateSupported() == true
    val serverVersion = state.serverHandshake?.serverVersion.orEmpty()
    val url = state.url.trim()
    val latestToken by rememberUpdatedState(state.token)
    var available by remember(url, serverVersion, selfUpdateSupported) {
        mutableStateOf<ServerUpdateNudgeInfo?>(null)
    }

    LaunchedEffect(state.isConnected, url, serverVersion, selfUpdateSupported, state.isUpdatingServer) {
        if (!state.isConnected || url.isEmpty() || !selfUpdateSupported || serverVersion.isBlank()) {
            available = null
            return@LaunchedEffect
        }
        if (state.isUpdatingServer) return@LaunchedEffect
        delay(2_400L)
        val outcome = withContext(Dispatchers.IO) {
            runCatching { transport.checkForUpdate(url, latestToken, force = false) }.getOrNull()
        } ?: return@LaunchedEffect
        if (ServerSelfUpdateCoordinator.isInstallableUpdate(outcome)) {
            val res = (outcome as ServerUpdateCheckOutcome.Checked).result
            val latest = normalizeReleaseVersion(res.latestVersion)
            val current = normalizeReleaseVersion(res.currentVersion).ifEmpty { normalizeReleaseVersion(serverVersion) }
            available = if (latest.isNotEmpty() && current == normalizeReleaseVersion(serverVersion)) {
                ServerUpdateNudgeInfo(latestVersion = latest, currentVersion = current)
            } else {
                null
            }
        } else {
            available = null
        }
    }
    return available
}

@Composable
internal fun FeatureNudgeTooltipCard(
    coachMark: ActiveCoachMark,
    placement: NudgePlacement,
    onCardHeightMeasured: (Int) -> Unit,
    onDismiss: () -> Unit,
    onPrimaryAction: () -> Unit,
    onSecondaryAction: () -> Unit,
) {
    val density = LocalDensity.current
    val primaryColor = MaterialTheme.colorScheme.primary
    val surfaceColor = MaterialTheme.colorScheme.surface
    val isUpdate = coachMark is ActiveCoachMark.ServerUpdate
    val headerIcon = if (isUpdate) Icons.Default.Download else Icons.Default.AutoAwesome
    val primaryLabel = if (isUpdate) "Update now" else "Got it"
    val secondaryLabel = if (isUpdate) "Later" else "Turn off tips"

    Column(
        modifier = Modifier
            .offset { IntOffset(placement.leftPx, placement.topPx) }
            .width(with(density) { placement.cardWidthPx.toDp() })
            .onSizeChanged { onCardHeightMeasured(it.height) },
    ) {
        if (!placement.placeAbove) {
            NudgePointerArrow(
                pointingUp = true,
                arrowCenterXPx = placement.arrowLocalXPx,
                fillColor = surfaceColor,
                borderColor = primaryColor.copy(alpha = 0.6f),
            )
        }
        Surface(
            shape = RoundedCornerShape(12.dp),
            color = surfaceColor,
            shadowElevation = 8.dp,
            border = BorderStroke(1.dp, primaryColor.copy(alpha = 0.6f)),
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        imageVector = headerIcon,
                        contentDescription = null,
                        tint = primaryColor,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = coachMark.title,
                        style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                        color = primaryColor,
                        modifier = Modifier.weight(1f),
                    )
                    IconButton(
                        onClick = onDismiss,
                        modifier = Modifier.size(24.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Default.Close,
                            contentDescription = "Dismiss tip",
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.size(15.dp),
                        )
                    }
                }
                Text(
                    text = coachMark.body,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    TextButton(onClick = onSecondaryAction) {
                        Text(
                            text = secondaryLabel,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Button(onClick = onPrimaryAction) {
                        Text(primaryLabel, style = MaterialTheme.typography.labelMedium)
                    }
                }
            }
        }
        if (placement.placeAbove) {
            NudgePointerArrow(
                pointingUp = false,
                arrowCenterXPx = placement.arrowLocalXPx,
                fillColor = surfaceColor,
                borderColor = primaryColor.copy(alpha = 0.6f),
            )
        }
    }
}

@Composable
private fun NudgePointerArrow(
    pointingUp: Boolean,
    arrowCenterXPx: Float,
    fillColor: Color,
    borderColor: Color,
) {
    Canvas(
        modifier = Modifier
            .fillMaxWidth()
            .height(7.dp),
    ) {
        val halfBase = 7.dp.toPx()
        val h = size.height
        val path = Path().apply {
            if (pointingUp) {
                moveTo(arrowCenterXPx - halfBase, h)
                lineTo(arrowCenterXPx, 0f)
                lineTo(arrowCenterXPx + halfBase, h)
            } else {
                moveTo(arrowCenterXPx - halfBase, 0f)
                lineTo(arrowCenterXPx, h)
                lineTo(arrowCenterXPx + halfBase, 0f)
            }
            close()
        }
        drawPath(path = path, color = fillColor)
        if (pointingUp) {
            drawLine(borderColor, Offset(arrowCenterXPx - halfBase, h), Offset(arrowCenterXPx, 0f), strokeWidth = 1.dp.toPx())
            drawLine(borderColor, Offset(arrowCenterXPx, 0f), Offset(arrowCenterXPx + halfBase, h), strokeWidth = 1.dp.toPx())
        } else {
            drawLine(borderColor, Offset(arrowCenterXPx - halfBase, 0f), Offset(arrowCenterXPx, h), strokeWidth = 1.dp.toPx())
            drawLine(borderColor, Offset(arrowCenterXPx, h), Offset(arrowCenterXPx + halfBase, 0f), strokeWidth = 1.dp.toPx())
        }
    }
}
