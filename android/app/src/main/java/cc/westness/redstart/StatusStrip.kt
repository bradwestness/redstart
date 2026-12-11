package cc.westness.redstart

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandHorizontally
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.CallSplit
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.DataUsage
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import uniffi.redstart_core.ConfigOptionInfo

private fun hasStatusStripContent(
    activityLabel: String?,
    configOptions: List<ConfigOptionInfo>,
    usedTokens: ULong?,
    hasRateLimitOnly: Boolean,
    gitBranchLabel: String?,
    planBadgeLabel: String?,
    hasActiveDownloads: Boolean,
): Boolean = activityLabel != null ||
    hasActiveDownloads ||
    configOptions.isNotEmpty() ||
    usedTokens != null ||
    hasRateLimitOnly ||
    gitBranchLabel != null ||
    planBadgeLabel != null

@Composable
internal fun TuiStatusStrip(
    activityLabel: String?,
    configOptions: List<ConfigOptionInfo>,
    usedTokens: ULong?,
    maxTokens: ULong?,
    onSelectConfig: (ConfigOptionInfo) -> Unit,
    modifier: Modifier = Modifier,
    hasRateLimitOnly: Boolean = false,
    sessionCostAmount: Double? = null,
    sessionCostCurrency: String? = null,
    onOpenUsage: (() -> Unit)? = null,
    gitBranchLabel: String? = null,
    onOpenWorkspace: (() -> Unit)? = null,
    planBadgeLabel: String? = null,
    planVisible: Boolean = false,
    planAllDone: Boolean = false,
    onTogglePlan: (() -> Unit)? = null,
    activeDownloads: List<ActiveDownloadUi> = emptyList(),
    onCancelDownload: ((Int?) -> Unit)? = null,
    changesPill: ChangesPillUiData? = null,
) {
    if (!hasStatusStripContent(activityLabel, configOptions, usedTokens, hasRateLimitOnly, gitBranchLabel, planBadgeLabel, activeDownloads.isNotEmpty() || changesPill != null)) {
        return
    }

    Row(
        modifier = modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        AnimatedVisibility(
            visible = activityLabel != null,
            enter = fadeIn(tween(RedstartMotion.DUR_FAST_MS, easing = FastOutSlowInEasing)) +
                expandHorizontally(tween(RedstartMotion.DUR_MED_MS, easing = FastOutSlowInEasing)),
            exit = fadeOut(tween(RedstartMotion.DUR_FAST_MS, easing = FastOutSlowInEasing)) +
                shrinkHorizontally(tween(RedstartMotion.DUR_FAST_MS, easing = FastOutSlowInEasing)),
        ) {
            Row(
                modifier = Modifier
                    .animateContentSize(
                        animationSpec = tween(RedstartMotion.DUR_FAST_MS, easing = FastOutSlowInEasing),
                    )
                    .padding(horizontal = 2.dp, vertical = 3.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                CircularProgressIndicator(
                    strokeWidth = 1.8.dp,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.size(11.dp),
                )
                AnimatedContent(
                    targetState = activityLabel ?: "",
                    transitionSpec = {
                        fadeIn(tween(RedstartMotion.DUR_FAST_MS, easing = FastOutSlowInEasing)) togetherWith
                            fadeOut(tween(RedstartMotion.DUR_FAST_MS / 2, easing = FastOutSlowInEasing))
                    },
                    label = "activity_label_swap",
                ) { labelText ->
                    Text(
                        text = labelText,
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.primary,
                        maxLines = 1,
                    )
                }
            }
        }

        Row(
            modifier = Modifier
                .weight(1f)
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (activeDownloads.isNotEmpty() && onCancelDownload != null) {
                ActiveDownloadStatusChip(downloads = activeDownloads, onCancel = onCancelDownload)
            }
            if (planBadgeLabel != null && onTogglePlan != null) {
                PlanStatusChip(
                    label = planBadgeLabel,
                    planVisible = planVisible,
                    planAllDone = planAllDone,
                    onClick = onTogglePlan,
                )
            }
            if (gitBranchLabel != null && onOpenWorkspace != null) {
                BranchStatusChip(label = gitBranchLabel, onClick = onOpenWorkspace)
            }
            ChangesReviewPillRow(changesPill)
            configOptions.forEach { opt ->
                ConfigOptionChip(opt = opt, onSelect = { onSelectConfig(opt) })
            }
            if (usedTokens != null || hasRateLimitOnly) {
                UsageStatusChip(
                    usedTokens = usedTokens ?: 0uL,
                    maxTokens = maxTokens,
                    costAmount = sessionCostAmount,
                    costCurrency = sessionCostCurrency,
                    onClick = onOpenUsage,
                )
            }
        }
    }
}

@Composable
private fun PlanStatusChip(
    label: String,
    planVisible: Boolean,
    planAllDone: Boolean,
    onClick: () -> Unit,
) {
    val isLight = MaterialTheme.colorScheme.surface.luminance() >= 0.5f
    val doneGreen = if (isLight) Color(0xFF15803D) else Color(0xFF4ADE80)
    val accentColor = if (planAllDone) doneGreen else MaterialTheme.colorScheme.primary
    val contentColor = if (planVisible || planAllDone) accentColor else MaterialTheme.colorScheme.onSurfaceVariant
    val bgColor = if (planVisible) accentColor.copy(alpha = 0.14f) else Color.Transparent
    Surface(
        color = bgColor,
        shape = MaterialTheme.shapes.small,
        modifier = Modifier.clickable(onClick = onClick),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 5.dp, vertical = 3.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (planAllDone) {
                Icon(
                    imageVector = Icons.Default.Check,
                    contentDescription = null,
                    tint = contentColor,
                    modifier = Modifier.size(12.dp),
                )
            }
            Text(
                text = label,
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                color = contentColor,
                maxLines = 1,
            )
        }
    }
}

@Composable
private fun BranchStatusChip(
    label: String,
    onClick: () -> Unit,
) {
    Row(
        modifier = Modifier
            .clip(MaterialTheme.shapes.small)
            .clickable(onClick = onClick)
            .padding(horizontal = 5.dp, vertical = 3.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = Icons.AutoMirrored.Filled.CallSplit,
            contentDescription = "Open workspace",
            tint = MaterialTheme.colorScheme.primary,
            modifier = Modifier.size(12.dp),
        )
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.widthIn(max = 136.dp),
        )
    }
}

@Composable
private fun ConfigOptionChip(
    opt: ConfigOptionInfo,
    onSelect: () -> Unit,
) {
    val currentLabel = opt.options.firstOrNull { it.value == opt.currentValue }?.name ?: opt.currentValue
    val chipLabel = formatConfigChipLabel(opt.name, currentLabel, opt.category, opt.id)
    Row(
        modifier = Modifier
            .clip(MaterialTheme.shapes.small)
            .clickable(enabled = opt.options.size > 1, onClick = onSelect)
            .padding(horizontal = 5.dp, vertical = 3.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = chipLabel,
            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.widthIn(max = 156.dp),
        )
        if (opt.options.size > 1) {
            Icon(
                imageVector = Icons.Default.KeyboardArrowDown,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.8f),
                modifier = Modifier.size(14.dp),
            )
        }
    }
}

@Composable
private fun UsageStatusChip(
    usedTokens: ULong,
    maxTokens: ULong?,
    costAmount: Double?,
    costCurrency: String?,
    onClick: (() -> Unit)? = null,
) {
    val label = formatUsage(usedTokens, maxTokens, costAmount, costCurrency)
    val pct = if (maxTokens != null && maxTokens > 0u) {
        ((usedTokens.toDouble() / maxTokens.toDouble()) * 100.0).toInt().coerceIn(0, 100)
    } else {
        0
    }
    val usageTint = when {
        pct >= 95 -> Color(0xFFF87171)
        pct >= 90 -> Color(0xFFFB923C)
        pct >= 75 -> Color(0xFFF59E0B)
        else -> MaterialTheme.colorScheme.onSurfaceVariant
    }
    val chipFill = if (pct >= 75) usageTint.copy(alpha = 0.14f) else Color.Transparent
    Surface(
        color = chipFill,
        shape = MaterialTheme.shapes.small,
        modifier = if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier,
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 7.dp, vertical = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = Icons.Default.DataUsage,
                contentDescription = "Inspect context usage",
                tint = usageTint,
                modifier = Modifier.size(12.dp),
            )
            Text(
                text = label,
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                color = usageTint,
                maxLines = 1,
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ConfigOptionBottomSheet(
    option: ConfigOptionInfo,
    onDismiss: () -> Unit,
    onChoose: (String) -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(bottom = 24.dp),
        ) {
            Text(
                text = option.name,
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
            )
            HorizontalDivider()
            option.options.forEach { choice ->
                val selected = choice.value == option.currentValue
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable {
                            onChoose(choice.value)
                            onDismiss()
                        }
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    RadioButton(selected = selected, onClick = null)
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = choice.name,
                            style = MaterialTheme.typography.bodyMedium,
                        )
                        choice.description?.takeIf { it.isNotBlank() }?.let { desc ->
                            Text(
                                text = desc,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
        }
    }
}

private fun formatConfigChipLabel(
    optionName: String,
    currentValue: String,
    category: String? = null,
    optionId: String? = null,
): String {
    val trimmedVal = currentValue.trim()
    if (category == "_redstart_fast_model" ||
        optionId == "fast_model" ||
        optionName.trim().equals("Fast Model", ignoreCase = true)
    ) {
        return if (trimmedVal.isNotEmpty() && !trimmedVal.startsWith("Fast:", ignoreCase = true)) {
            "Fast: $trimmedVal"
        } else {
            trimmedVal.ifEmpty { "Fast" }
        }
    }
    val ambiguous = setOf(
        "auto", "off", "on", "default", "low", "medium", "high", "none", "ask", "allow", "deny", "enabled", "disabled",
    )
    if (trimmedVal.lowercase() !in ambiguous) return currentValue
    val shortName = optionName
        .replace("Reasoning ", "", ignoreCase = true)
        .replace("Thinking ", "", ignoreCase = true)
        .replace("Approval ", "", ignoreCase = true)
        .trim()
        .ifBlank { optionName.trim() }
    return if (shortName.isNotEmpty() && !shortName.equals(currentValue, ignoreCase = true)) {
        "$shortName: $currentValue"
    } else {
        currentValue
    }
}

internal fun formatUsage(
    used: ULong,
    max: ULong?,
    costAmount: Double? = null,
    costCurrency: String? = null,
): String {
    fun shortNum(v: ULong): String = when {
        v >= 1_000_000u -> String.format("%.1fM", v.toDouble() / 1_000_000.0)
        v >= 1_000u -> "${v / 1_000u}k"
        else -> v.toString()
    }
    val costSuffix = costAmount?.takeIf { it.isFinite() && it >= 0.0 }?.let { amt ->
        val cur = (costCurrency?.takeIf { it.isNotBlank() } ?: "USD").uppercase()
        val formatted = if (amt >= 0.01) String.format("%.2f", amt) else String.format("%.4f", amt)
        if (cur == "USD") " · \$$formatted" else " · $formatted $cur"
    }.orEmpty()
    return if (max != null && max > 0u) {
        val remaining = if (max > used) max - used else 0u
        "${shortNum(used)}/${shortNum(max)} · ${shortNum(remaining)} left$costSuffix"
    } else {
        "${shortNum(used)} tok$costSuffix"
    }
}
