package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.DataUsage
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.LocalRedstartTokens
import androidx.compose.ui.unit.sp
import kotlin.math.roundToInt

/**
 * Always-visible TopAppBar circular context & quota ring button.
 * Displays radial context fill percentage when token telemetry is available, or a subtle gauge
 * ring when idle so users can open Context & Account Quota in one tap without scrolling chips.
 */
@Composable
internal fun TopBarContextRingButton(
    usedTokens: ULong?,
    maxTokens: ULong?,
    rateLimitUtilization: Double?,
    isActive: Boolean,
    onClick: () -> Unit,
) {
    val pct: Int? = when {
        usedTokens != null && maxTokens != null && maxTokens > 0u ->
            ((usedTokens.toDouble() / maxTokens.toDouble()) * 100.0).roundToInt().coerceIn(0, 100)
        rateLimitUtilization != null ->
            (rateLimitUtilization * 100.0).roundToInt().coerceIn(0, 100)
        else -> null
    }
    val ringTint = contextRingTint(pct, isActive)
    val trackColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.24f)
    val description = if (pct != null) {
        "Context usage $pct percent, open usage and account quota"
    } else {
        "Inspect context usage and account quota"
    }

    IconButton(
        onClick = onClick,
        modifier = Modifier.semantics { contentDescription = description },
    ) {
        Box(
            modifier = Modifier.size(26.dp),
            contentAlignment = Alignment.Center,
        ) {
            Canvas(modifier = Modifier.size(24.dp)) {
                val strokeWidth = 2.4.dp.toPx()
                drawArc(
                    color = trackColor,
                    startAngle = 0f,
                    sweepAngle = 360f,
                    useCenter = false,
                    style = Stroke(width = strokeWidth),
                )
                if (pct != null && pct > 0) {
                    val sweep = (pct / 100f).coerceIn(0.03f, 1f) * 360f
                    drawArc(
                        color = ringTint,
                        startAngle = -90f,
                        sweepAngle = sweep,
                        useCenter = false,
                        style = Stroke(width = strokeWidth, cap = StrokeCap.Round),
                    )
                }
            }
            if (pct != null) {
                Text(
                    text = if (pct >= 100) "99" else pct.toString(),
                    style = MaterialTheme.typography.labelSmall.copy(
                        fontSize = 8.5.sp,
                        lineHeight = 9.sp,
                        fontFamily = FontFamily.Monospace,
                        fontWeight = FontWeight.Bold,
                    ),
                    color = ringTint,
                    maxLines = 1,
                )
            } else {
                Icon(
                    imageVector = Icons.Default.DataUsage,
                    contentDescription = null,
                    tint = ringTint,
                    modifier = Modifier.size(13.dp),
                )
            }
        }
    }
}

@Composable
private fun contextRingTint(pct: Int?, isActive: Boolean): Color = when {
    pct != null && pct >= 95 -> Color(0xFFF87171)
    pct != null && pct >= 90 -> Color(0xFFFB923C)
    pct != null && pct >= 75 -> Color(0xFFF59E0B)
    pct != null || isActive -> MaterialTheme.colorScheme.primary
    else -> MaterialTheme.colorScheme.onSurfaceVariant
}

@Composable
internal fun AccountQuotaPanel(
    activeAgentId: String?,
    hasMultipleAgents: Boolean,
    onFetchQuota: suspend (String?, Boolean, String?) -> AgentQuotaSnapshotUi?,
) {
    val hostKey = LocalWorkspaceMediaContext.current?.wsUrl?.let(ServerUrlResolver::canonicalHostBaseUrl).orEmpty()
    val latestFetchQuota by rememberUpdatedState(onFetchQuota)
    var showAllAgents by remember(hostKey, activeAgentId) { mutableStateOf(false) }
    var showAllHosts by remember(hostKey, activeAgentId) { mutableStateOf(false) }
    var refreshNonce by remember(hostKey, activeAgentId) { mutableIntStateOf(0) }
    var forceRefresh by remember(hostKey, activeAgentId) { mutableStateOf(false) }
    var quotaSnapshot by remember(hostKey, activeAgentId) { mutableStateOf<AgentQuotaSnapshotUi?>(null) }
    var knownHostCount by remember(hostKey, activeAgentId) { mutableIntStateOf(1) }
    var quotaLoading by remember(hostKey, activeAgentId) { mutableStateOf(true) }
    var quotaFailed by remember(hostKey, activeAgentId) { mutableStateOf(false) }

    LaunchedEffect(hostKey, activeAgentId, showAllAgents, showAllHosts, refreshNonce) {
        val isManualRefresh = forceRefresh
        quotaLoading = true
        quotaFailed = false
        val targetAgent = if (showAllAgents) null else activeAgentId
        val scope = if (showAllHosts) "all" else null
        val fetched = latestFetchQuota(targetAgent, isManualRefresh, scope)
        if (fetched != null) {
            knownHostCount = fetched.hostCount.coerceAtLeast(1)
        }
        if (fetched != null || !isManualRefresh) {
            quotaSnapshot = fetched
        }
        quotaFailed = fetched == null
        quotaLoading = false
    }

    AccountQuotaSection(
        snapshot = quotaSnapshot,
        isLoading = quotaLoading,
        loadFailed = quotaFailed,
        showAllAgents = showAllAgents,
        canToggleAllAgents = hasMultipleAgents && !activeAgentId.isNullOrBlank(),
        onToggleAllAgents = {
            forceRefresh = false
            showAllAgents = !showAllAgents
        },
        showAllHosts = showAllHosts,
        canToggleAllHosts = showAllHosts || knownHostCount > 1,
        onToggleAllHosts = {
            forceRefresh = false
            showAllHosts = !showAllHosts
        },
        onRefresh = {
            if (!quotaLoading) {
                forceRefresh = true
                refreshNonce += 1
            }
        },
    )
}

@Composable
@Suppress("LongParameterList")
internal fun AccountQuotaSection(
    snapshot: AgentQuotaSnapshotUi?,
    isLoading: Boolean,
    loadFailed: Boolean,
    showAllAgents: Boolean = false,
    canToggleAllAgents: Boolean = false,
    onToggleAllAgents: (() -> Unit)? = null,
    showAllHosts: Boolean = false,
    canToggleAllHosts: Boolean = false,
    onToggleAllHosts: (() -> Unit)? = null,
    onRefresh: () -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "ACCOUNT QUOTA",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (canToggleAllHosts && onToggleAllHosts != null) {
                    QuotaToggleChip(
                        active = showAllHosts,
                        label = if (showAllHosts) "This host" else "All hosts",
                        enabled = !isLoading,
                        onClick = onToggleAllHosts,
                    )
                }
                if (canToggleAllAgents && onToggleAllAgents != null) {
                    QuotaToggleChip(
                        active = showAllAgents,
                        label = if (showAllAgents) "Current" else "All agents",
                        enabled = !isLoading,
                        onClick = onToggleAllAgents,
                    )
                }
                IconButton(
                    onClick = onRefresh,
                    enabled = !isLoading,
                    modifier = Modifier.size(28.dp),
                ) {
                    Icon(
                        imageVector = Icons.Default.Refresh,
                        contentDescription = "Refresh account quota",
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
        }

        when {
            isLoading -> {
                AccountQuotaLoadingShimmer()
            }
            loadFailed && snapshot == null -> {
                Text(
                    text = "Unable to load account quota from server.",
                    style = MaterialTheme.typography.bodySmall,
                    color = LocalRedstartTokens.current.cautionText,
                )
            }
            snapshot == null || snapshot.agents.isEmpty() -> {
                Text(
                    text = "No matching agent configured.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            else -> {
                val showHeader = snapshot.agents.size > 1
                snapshot.agents.forEach { entry ->
                    AgentQuotaEntryCard(entry = entry, showAgentHeader = showHeader)
                }
            }
        }
    }
}

@Composable
private fun QuotaToggleChip(
    active: Boolean,
    label: String,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val bg = if (active) {
        MaterialTheme.colorScheme.primary.copy(alpha = 0.14f)
    } else {
        MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f)
    }
    val border = if (active) {
        MaterialTheme.colorScheme.primary.copy(alpha = 0.45f)
    } else {
        MaterialTheme.colorScheme.outlineVariant
    }
    val tint = if (active) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant
    Surface(
        shape = RoundedCornerShape(999.dp),
        color = bg,
        border = BorderStroke(1.dp, border),
        modifier = Modifier
            .clip(RoundedCornerShape(999.dp))
            .clickable(enabled = enabled, onClick = onClick),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = tint,
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
        )
    }
}

@Composable
private fun AgentQuotaEntryCard(
    entry: AgentQuotaEntryUi,
    showAgentHeader: Boolean,
) {
    val hasHost = !entry.hostName.isNullOrBlank()
    Surface(
        shape = MaterialTheme.shapes.medium,
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (showAgentHeader || !entry.planType.isNullOrBlank() || hasHost) {
                AgentQuotaEntryHeader(entry = entry, showAgentHeader = showAgentHeader || hasHost)
            }
            AgentQuotaEntryBody(entry = entry)
        }
    }
}

@Composable
private fun AgentQuotaEntryHeader(
    entry: AgentQuotaEntryUi,
    showAgentHeader: Boolean,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (showAgentHeader) {
                Text(text = entry.label, style = MaterialTheme.typography.labelLarge)
            }
            entry.hostName?.takeIf { it.isNotBlank() }?.let { host ->
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.7f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                ) {
                    Text(
                        text = "@$host",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                    )
                }
            }
        }
        entry.planType?.let { plan ->
            Surface(
                shape = RoundedCornerShape(999.dp),
                color = MaterialTheme.colorScheme.primary.copy(alpha = 0.14f),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.38f)),
            ) {
                Text(
                    text = plan,
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                )
            }
        }
    }
}

@Composable
private fun AgentQuotaEntryBody(entry: AgentQuotaEntryUi) {
    when {
        entry.status == "ok" && entry.groups.isNotEmpty() -> {
            entry.groups.forEach { group ->
                AgentQuotaGroupBlock(entry = entry, group = group)
            }
        }
        entry.status == "ok" && !entry.description.isNullOrBlank() -> {
            Text(
                text = entry.description,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        !entry.error.isNullOrBlank() -> {
            Text(
                text = entry.error,
                style = MaterialTheme.typography.bodySmall,
                color = LocalRedstartTokens.current.cautionText,
            )
        }
        !entry.description.isNullOrBlank() -> {
            Text(
                text = entry.description,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun AgentQuotaGroupBlock(
    entry: AgentQuotaEntryUi,
    group: AgentQuotaGroupUi,
) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (entry.groups.size > 1 || !group.name.equals(entry.label, ignoreCase = true)) {
            Text(
                text = group.name,
                style = MaterialTheme.typography.labelMedium,
                fontWeight = FontWeight.SemiBold,
            )
        }
        group.buckets.forEach { bucket ->
            QuotaBucketRow(bucket = bucket)
        }
    }
}

@Composable
private fun QuotaBucketRow(bucket: AgentQuotaBucketUi) {
    val leftPct = (bucket.remainingFraction ?: bucket.usedFraction?.let { 1.0 - it })
        ?.let { (it * 100.0).roundToInt().coerceIn(0, 100) }
    val tokens = LocalRedstartTokens.current
    val tint = when {
        leftPct == null -> MaterialTheme.colorScheme.primary
        leftPct <= 5 -> tokens.errText
        leftPct <= 15 -> tokens.cautionText
        leftPct <= 30 -> tokens.warnText
        else -> tokens.okText
    }
    val resetCountdown = bucket.resetTime?.let(::formatResetCountdown)
    val rightText = buildList {
        if (leftPct != null) add("$leftPct% left")
        if (!resetCountdown.isNullOrBlank()) add("resets $resetCountdown")
    }.joinToString(" · ")

    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = bucket.label,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (rightText.isNotEmpty()) {
                Text(
                    text = rightText,
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = tint,
                )
            }
        }
        if (leftPct != null) {
            val remainingFrac = (leftPct / 100f).coerceIn(0f, 1f)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(6.dp)
                    .clip(RoundedCornerShape(999.dp))
                    .background(MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.35f))
                    .semantics { contentDescription = "${bucket.label}: $leftPct percent remaining" },
            ) {
                if (remainingFrac > 0.001f) {
                    Box(modifier = Modifier.weight(remainingFrac).fillMaxHeight().background(tint))
                }
                if (1f - remainingFrac > 0.001f) {
                    Box(modifier = Modifier.weight(1f - remainingFrac).fillMaxHeight())
                }
            }
        }
    }
}
