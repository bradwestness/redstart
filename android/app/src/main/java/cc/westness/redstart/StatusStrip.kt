package cc.westness.redstart

import cc.westness.redstart.ui.theme.ThemePreference

import android.content.Intent
import android.net.Uri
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
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.CallSplit
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.filled.KeyboardReturn
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.filled.Archive
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.DataUsage
import androidx.compose.material.icons.filled.DirectionsCar
import androidx.compose.material.icons.filled.DocumentScanner
import androidx.compose.material.icons.filled.GraphicEq
import androidx.compose.material.icons.filled.HeadsetMic
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MyLocation
import androidx.compose.material.icons.filled.PhotoCamera
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.RecordVoiceOver
import androidx.compose.material.icons.filled.TextFields
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material.icons.filled.Unarchive
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import uniffi.redstart_core.ConfigOptionInfo
import uniffi.redstart_core.SessionInfo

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
            Surface(
                color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.55f),
                shape = MaterialTheme.shapes.small,
                modifier = Modifier.animateContentSize(
                    animationSpec = tween(RedstartMotion.DUR_FAST_MS, easing = FastOutSlowInEasing),
                ),
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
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
                            color = MaterialTheme.colorScheme.onPrimaryContainer,
                            maxLines = 1,
                        )
                    }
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
    val accentColor = if (planAllDone) Color(0xFF4ADE80) else MaterialTheme.colorScheme.primary
    val contentColor = if (planVisible || planAllDone) accentColor else MaterialTheme.colorScheme.onSurfaceVariant
    Surface(
        color = if (planVisible) accentColor.copy(alpha = 0.16f) else MaterialTheme.colorScheme.surface.copy(alpha = 0.72f),
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(
            1.dp,
            if (planVisible || planAllDone) accentColor.copy(alpha = 0.55f) else MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.8f),
        ),
        modifier = Modifier.clickable(onClick = onClick),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 7.dp, vertical = 4.dp),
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
    Surface(
        color = MaterialTheme.colorScheme.surface.copy(alpha = 0.72f),
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.8f)),
        modifier = Modifier.clickable(onClick = onClick),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 7.dp, vertical = 4.dp),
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
            )
        }
    }
}

@Composable
private fun ConfigOptionChip(
    opt: ConfigOptionInfo,
    onSelect: () -> Unit,
) {
    val currentLabel = opt.options.firstOrNull { it.value == opt.currentValue }?.name ?: opt.currentValue
    val chipLabel = formatConfigChipLabel(opt.name, currentLabel, opt.category, opt.id)
    Surface(
        color = MaterialTheme.colorScheme.surface.copy(alpha = 0.72f),
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.8f)),
        modifier = Modifier.clickable(enabled = opt.options.size > 1, onClick = onSelect),
    ) {
        Row(
            modifier = Modifier.padding(
                start = 8.dp,
                end = if (opt.options.size > 1) 4.dp else 8.dp,
                top = 4.dp,
                bottom = 4.dp,
            ),
            horizontalArrangement = Arrangement.spacedBy(2.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = chipLabel,
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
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
    val usageBorder = if (pct >= 75) usageTint.copy(alpha = 0.65f) else MaterialTheme.colorScheme.outlineVariant
    Surface(
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.7f),
        shape = MaterialTheme.shapes.small,
        border = BorderStroke(1.dp, usageBorder),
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

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SessionAudioBottomSheet(
    voiceRepliesEnabled: Boolean,
    conciseModeEnabled: Boolean,
    handsFreeEnabled: Boolean,
    rawAudioPromptsEnabled: Boolean,
    volumeKeyPttEnabled: Boolean,
    mediaButtonEnabled: Boolean,
    pttAutoSendEnabled: Boolean,
    enterToSendEnabled: Boolean,
    busySendMode: BusySendMode,
    themePreference: ThemePreference,
    agentSupportsAudio: Boolean,
    authSupportsLogout: Boolean,
    authMethodsCount: Int,
    isSpeaking: Boolean,
    onToggleVoiceReplies: () -> Unit,
    onConciseModeChange: (Boolean) -> Unit,
    onHandsFreeChange: (Boolean) -> Unit,
    onRawAudioChange: (Boolean) -> Unit,
    onVolumeKeyPttChange: (Boolean) -> Unit,
    onMediaButtonChange: (Boolean) -> Unit,
    onPttAutoSendChange: (Boolean) -> Unit,
    onEnterToSendChange: (Boolean) -> Unit,
    onBusySendModeChange: (BusySendMode) -> Unit,
    onThemePreferenceChange: (ThemePreference) -> Unit,
    onOpenAbout: () -> Unit,
    onOpenAuth: () -> Unit,
    onStopSpeaking: () -> Unit,
    onOpenVoiceSettings: () -> Unit,
    onEnterDrivingMode: () -> Unit = {},
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 24.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(text = "Preferences", style = MaterialTheme.typography.titleMedium)
                if (isSpeaking) TextButton(onClick = onStopSpeaking) { Text("Stop speaking") }
            }
            HorizontalDivider()

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable(onClick = onToggleVoiceReplies)
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Filled.VolumeUp,
                    contentDescription = null,
                    tint = if (voiceRepliesEnabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text("Spoken Replies", style = MaterialTheme.typography.bodyLarge)
                    Text(
                        text = "Read assistant replies aloud as they stream",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(
                    checked = voiceRepliesEnabled,
                    onCheckedChange = { onToggleVoiceReplies() },
                )
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { onHandsFreeChange(!handsFreeEnabled) }
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Default.RecordVoiceOver,
                    contentDescription = null,
                    tint = if (handsFreeEnabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text("Hands-Free Loop", style = MaterialTheme.typography.bodyLarge)
                    Text(
                        text = "Auto-listen again after each spoken reply",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(
                    checked = handsFreeEnabled,
                    onCheckedChange = onHandsFreeChange,
                )
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable {
                        onDismiss()
                        onEnterDrivingMode()
                    }
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Default.DirectionsCar,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text("Driving Mode", style = MaterialTheme.typography.bodyLarge)
                    Text(
                        text = "Full-screen eyes-free oscilloscope — or swipe up on mic",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Icon(
                    imageVector = Icons.AutoMirrored.Filled.KeyboardArrowRight,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { onRawAudioChange(!rawAudioPromptsEnabled) }
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Default.GraphicEq,
                    contentDescription = null,
                    tint = if (rawAudioPromptsEnabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text("Direct Audio Input", style = MaterialTheme.typography.bodyLarge)
                    Text(
                        text = if (agentSupportsAudio) {
                            "Send raw voice clips (supported by this agent)"
                        } else {
                            "Uses on-device STT until an audio-capable agent connects"
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(
                    checked = rawAudioPromptsEnabled,
                    onCheckedChange = onRawAudioChange,
                )
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { onVolumeKeyPttChange(!volumeKeyPttEnabled) }
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Default.Mic,
                    contentDescription = null,
                    tint = if (volumeKeyPttEnabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text("Volume-Key Push-to-Talk", style = MaterialTheme.typography.bodyLarge)
                    Text(
                        text = "Hold Volume Up or Down to talk eyes-free",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(
                    checked = volumeKeyPttEnabled,
                    onCheckedChange = onVolumeKeyPttChange,
                )
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { onMediaButtonChange(!mediaButtonEnabled) }
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Default.HeadsetMic,
                    contentDescription = null,
                    tint = if (mediaButtonEnabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text("Bluetooth / Earbuds Button", style = MaterialTheme.typography.bodyLarge)
                    Text(
                        text = "Tap Pixel Buds or headset button to talk or interrupt TTS",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(
                    checked = mediaButtonEnabled,
                    onCheckedChange = onMediaButtonChange,
                )
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { onPttAutoSendChange(!pttAutoSendEnabled) }
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Filled.Send,
                    contentDescription = null,
                    tint = if (pttAutoSendEnabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text("Auto-Send Push-to-Talk", style = MaterialTheme.typography.bodyLarge)
                    Text(
                        text = "Send automatically when voice dictation finishes; turn off to edit first",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(
                    checked = pttAutoSendEnabled,
                    onCheckedChange = onPttAutoSendChange,
                )
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { onEnterToSendChange(!enterToSendEnabled) }
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Filled.KeyboardReturn,
                    contentDescription = null,
                    tint = if (enterToSendEnabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text("Send on Enter", style = MaterialTheme.typography.bodyLarge)
                    Text(
                        text = "Enter key sends messages (Shift+Enter inserts a newline)",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(checked = enterToSendEnabled, onCheckedChange = onEnterToSendChange)
            }
            BusySendModeSettingRow(mode = busySendMode, onModeChange = onBusySendModeChange)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { onConciseModeChange(!conciseModeEnabled) }
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Default.Tune,
                    contentDescription = null,
                    tint = if (conciseModeEnabled) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text("Voice / Mobile Concise Mode", style = MaterialTheme.typography.bodyLarge)
                    Text(
                        text = "Append a concise, speakable style instruction to new sessions",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(checked = conciseModeEnabled, onCheckedChange = onConciseModeChange)
            }
            AgentAuthSettingRow(
                supportsLogout = authSupportsLogout,
                methodsCount = authMethodsCount,
                onOpenAuth = {
                    onDismiss()
                    onOpenAuth()
                },
            )
            HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable {
                        onDismiss()
                        onOpenVoiceSettings()
                    }
                    .padding(horizontal = 20.dp, vertical = 14.dp),
                horizontalArrangement = Arrangement.spacedBy(14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Default.Tune,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Text(
                    text = "Voice, Speed & Pitch…",
                    style = MaterialTheme.typography.bodyLarge,
                    modifier = Modifier.weight(1f),
                )
                Icon(
                    imageVector = Icons.AutoMirrored.Filled.KeyboardArrowRight,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            AppearanceAndAboutSection(
                themePreference = themePreference,
                onThemePreferenceChange = onThemePreferenceChange,
                onOpenAbout = {
                    onDismiss()
                    onOpenAbout()
                },
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AttachActionBottomSheet(
    canAttachImages: Boolean,
    onTakePhoto: () -> Unit,
    onScanDocument: () -> Unit,
    onScanTextOcr: () -> Unit,
    onPickPhoto: () -> Unit,
    onAttachLocation: () -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(bottom = 24.dp),
        ) {
            Text(
                text = "Attach & Capture",
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
            )
            HorizontalDivider()

            if (canAttachImages) {
                AttachSheetRow(
                    icon = Icons.Default.PhotoCamera,
                    title = "Take Photo",
                    subtitle = "Snap a whiteboard, monitor error, or hardware rack",
                    onClick = {
                        onDismiss()
                        onTakePhoto()
                    },
                )
                AttachSheetRow(
                    icon = Icons.Default.DocumentScanner,
                    title = "Scan Document",
                    subtitle = "Auto-crop, deskew, and multi-page ML Kit scanner",
                    onClick = {
                        onDismiss()
                        onScanDocument()
                    },
                )
            }
            AttachSheetRow(
                icon = Icons.Default.TextFields,
                title = "Scan Text (OCR)",
                subtitle = "Extract serial numbers, labels, or stack traces into prompt",
                onClick = {
                    onDismiss()
                    onScanTextOcr()
                },
            )
            if (canAttachImages) {
                AttachSheetRow(
                    icon = Icons.Default.Image,
                    title = "Photo Library",
                    subtitle = "Attach an existing screenshot or image",
                    onClick = {
                        onDismiss()
                        onPickPhoto()
                    },
                )
            }
            AttachSheetRow(
                icon = Icons.Default.MyLocation,
                title = "Attach Location",
                subtitle = "One-tap opt-in city & GPS context (never tracked)",
                onClick = {
                    onDismiss()
                    onAttachLocation()
                },
            )
        }
    }
}

@Composable
private fun AttachSheetRow(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    title: String,
    subtitle: String,
    onClick: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .padding(horizontal = 20.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.primary,
        )
        Column(modifier = Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Icon(
            imageVector = Icons.AutoMirrored.Filled.KeyboardArrowRight,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun VoiceSettingsBottomSheet(
    voices: List<TtsVoiceOption>,
    selectedVoiceName: String?,
    speechRate: Float,
    speechPitch: Float,
    onSelectVoice: (String?) -> Unit,
    onSpeechRateChange: (Float) -> Unit,
    onSpeechPitchChange: (Float) -> Unit,
    onPreview: () -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(bottom = 24.dp),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = "Voice & Speech",
                    style = MaterialTheme.typography.titleMedium,
                )
                TextButton(onClick = onPreview) {
                    Text("Preview")
                }
            }
            HorizontalDivider()

            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text("Speed", style = MaterialTheme.typography.labelLarge)
                    Text(
                        text = String.format("%.2fx", speechRate),
                        style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Slider(
                    value = speechRate,
                    onValueChange = onSpeechRateChange,
                    onValueChangeFinished = onPreview,
                    valueRange = 0.75f..1.75f,
                )

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text("Pitch", style = MaterialTheme.typography.labelLarge)
                    Text(
                        text = String.format("%.2fx", speechPitch),
                        style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Slider(
                    value = speechPitch,
                    onValueChange = onSpeechPitchChange,
                    onValueChangeFinished = onPreview,
                    valueRange = 0.80f..1.25f,
                )
            }

            HorizontalDivider()
            Text(
                text = "Voice (${voices.size} available)",
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 10.dp),
            )

            LazyColumn(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = 300.dp),
            ) {
                item(key = "system_default") {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { onSelectVoice(null) }
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        RadioButton(selected = selectedVoiceName.isNullOrBlank(), onClick = null)
                        Column(modifier = Modifier.weight(1f)) {
                            Text("System default", style = MaterialTheme.typography.bodyMedium)
                            Text(
                                "Uses your Android device's preferred TTS voice",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
                items(voices, key = { it.name }) { voice ->
                    val selected = voice.name == selectedVoiceName
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { onSelectVoice(voice.name) }
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        RadioButton(selected = selected, onClick = null)
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = voice.displayName,
                                style = MaterialTheme.typography.bodyMedium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                text = voice.detail,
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

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AboutBottomSheet(
    versionName: String,
    birdDrawableRes: Int,
    onDismiss: () -> Unit,
    serverSection: (@Composable () -> Unit)? = null,
) {
    val context = LocalContext.current
    var showLicenses by remember { mutableStateOf(false) }
    val openUrl: (String) -> Unit = { url -> runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) } }
    if (showLicenses) {
        val catalog = remember(context) { OssLicensesLoader.load(context) }
        OssLicensesBottomSheet(catalog = catalog, onOpenUrl = openUrl, onDismiss = { showLicenses = false })
    } else {
        ModalBottomSheet(onDismissRequest = onDismiss) {
            AboutSheetContent(versionName, birdDrawableRes, openUrl, { showLicenses = true }, serverSection)
        }
    }
}

@Composable
internal fun AboutSheetContent(
    versionName: String,
    birdDrawableRes: Int,
    onOpenUrl: (String) -> Unit,
    onOpenLicenses: () -> Unit = {},
    serverSection: (@Composable () -> Unit)? = null,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 24.dp)
            .padding(bottom = 28.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Image(
            painter = painterResource(birdDrawableRes),
            contentDescription = "Redstart logo",
            modifier = Modifier.size(64.dp),
        )
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = "Redstart",
                style = MaterialTheme.typography.headlineSmall,
            )
            if (BuildConfig.DEBUG) {
                Surface(
                    shape = RoundedCornerShape(999.dp),
                    color = MaterialTheme.colorScheme.tertiaryContainer,
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.tertiary.copy(alpha = 0.5f)),
                ) {
                    Text(
                        text = "DEV",
                        style = MaterialTheme.typography.labelSmall.copy(
                            fontFamily = FontFamily.Monospace,
                            fontWeight = FontWeight.Bold,
                        ),
                        color = MaterialTheme.colorScheme.onTertiaryContainer,
                        modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                    )
                }
            }
        }
        Text(
            text = "Version $versionName",
            style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Text(
            text = "Tailscale-native voice & mobile client for Agent Client Protocol (ACP) coding agents.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        serverSection?.invoke()
        Surface(
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f),
            shape = MaterialTheme.shapes.small,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                Text(
                    text = "Why Redstart?",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                )
                Text(
                    text = "Named after the redstart—a songbird known for its bright flame-orange tail. The name comes from Old English rēadsteort (steort = \"tail\"), a nod to staying privately connected over your Tailscale tailnet.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))

        val links = listOf(
            "Project Website" to "https://redstart.westness.cc",
            "Documentation & Wiki" to "https://github.com/bradwestness/redstart/wiki",
            "GitHub Repository" to "https://github.com/bradwestness/redstart",
        )
        links.forEach { (label, url) ->
            Surface(
                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f),
                shape = MaterialTheme.shapes.small,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { onOpenUrl(url) },
            ) {
                Column(modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp)) {
                    Text(text = label, style = MaterialTheme.typography.bodyMedium)
                    Text(
                        text = url.removePrefix("https://"),
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
            }
        }

        Surface(
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f),
            shape = MaterialTheme.shapes.small,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier
                .fillMaxWidth()
                .clickable(onClick = onOpenLicenses),
        ) {
            Column(modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp)) {
                Text(text = "Open Source Licenses", style = MaterialTheme.typography.bodyMedium)
                Text(
                    text = "Rust crates & Android libraries (generated at build time)",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }

        Text(
            text = "MIT Licensed · Built with Rust, UniFFI & Jetpack Compose",
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(top = 6.dp),
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ConnectionSettingsBottomSheet(
    url: String,
    cwd: String,
    additionalDirs: String,
    mcpServers: String,
    discoveredHosts: List<DiscoveredLanHost>,
    onUrlChange: (String) -> Unit,
    onCwdChange: (String) -> Unit,
    onAdditionalDirsChange: (String) -> Unit,
    onMcpServersChange: (String) -> Unit,
    onConnect: () -> Unit,
    onScanQr: () -> Unit,
    onSelectDiscoveredHost: (DiscoveredLanHost) -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        ConnectionSettingsContent(
            url = url,
            cwd = cwd,
            additionalDirs = additionalDirs,
            mcpServers = mcpServers,
            discoveredHosts = discoveredHosts,
            onUrlChange = onUrlChange,
            onCwdChange = onCwdChange,
            onAdditionalDirsChange = onAdditionalDirsChange,
            onMcpServersChange = onMcpServersChange,
            onConnect = onConnect,
            onScanQr = onScanQr,
            onSelectDiscoveredHost = onSelectDiscoveredHost,
        )
    }
}

@Composable
internal fun ConnectionSettingsContent(
    url: String,
    cwd: String,
    additionalDirs: String,
    mcpServers: String = "",
    discoveredHosts: List<DiscoveredLanHost>,
    onUrlChange: (String) -> Unit,
    onCwdChange: (String) -> Unit,
    onAdditionalDirsChange: (String) -> Unit,
    onMcpServersChange: (String) -> Unit = {},
    onConnect: () -> Unit,
    onScanQr: () -> Unit,
    onSelectDiscoveredHost: (DiscoveredLanHost) -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .padding(bottom = 28.dp),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp, vertical = 4.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "Connection Settings",
                style = MaterialTheme.typography.titleMedium,
            )
            TextButton(onClick = onScanQr) {
                Text("Scan QR")
            }
        }
        HorizontalDivider()

        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (discoveredHosts.isNotEmpty()) {
                Text(
                    text = "Nearby on LAN",
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.primary,
                )
                discoveredHosts.forEach { host ->
                    Surface(
                        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.7f),
                        shape = MaterialTheme.shapes.small,
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { onSelectDiscoveredHost(host) },
                    ) {
                        Column(modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp)) {
                            Text(text = host.name, style = MaterialTheme.typography.titleSmall)
                            Text(
                                text = host.url,
                                style = MaterialTheme.typography.labelSmall.copy(
                                    fontFamily = FontFamily.Monospace,
                                ),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
                HorizontalDivider(modifier = Modifier.padding(vertical = 2.dp))
            }

            OutlinedTextField(
                value = url,
                onValueChange = onUrlChange,
                label = { Text("Tailscale ACP URL") },
                placeholder = { Text("wss://my-host.tail12345.ts.net:8444/acp") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = cwd,
                onValueChange = onCwdChange,
                label = { Text("Workspace Directory") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = additionalDirs,
                onValueChange = onAdditionalDirsChange,
                label = { Text("Additional Directories (optional, comma-separated)") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = mcpServers,
                onValueChange = onMcpServersChange,
                label = { Text("MCP Servers (optional, name=https://…)") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(top = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Button(
                    onClick = onConnect,
                    modifier = Modifier.weight(1f),
                ) {
                    Text("Connect")
                }
                Button(
                    onClick = onScanQr,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = MaterialTheme.colorScheme.secondary,
                    ),
                ) {
                    Text("Scan QR")
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SessionActionsBottomSheet(
    session: SessionInfo,
    isPinned: Boolean,
    isArchived: Boolean,
    canFork: Boolean,
    canClose: Boolean,
    onTogglePin: () -> Unit,
    onToggleArchive: () -> Unit,
    onFork: () -> Unit,
    onClose: () -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        SessionActionsContent(
            session = session,
            isPinned = isPinned,
            isArchived = isArchived,
            canFork = canFork,
            canClose = canClose,
            onTogglePin = {
                onTogglePin()
                onDismiss()
            },
            onToggleArchive = {
                onToggleArchive()
                onDismiss()
            },
            onFork = {
                onFork()
                onDismiss()
            },
            onClose = {
                onClose()
                onDismiss()
            },
        )
    }
}

@Composable
internal fun SessionActionsContent(
    session: SessionInfo,
    isPinned: Boolean,
    isArchived: Boolean,
    canFork: Boolean,
    canClose: Boolean,
    onTogglePin: () -> Unit,
    onToggleArchive: () -> Unit,
    onFork: () -> Unit,
    onClose: () -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(bottom = 24.dp),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                text = session.title?.takeIf { it.isNotBlank() } ?: session.id.take(12),
                style = MaterialTheme.typography.titleMedium,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            session.cwd?.takeIf { it.isNotBlank() }?.let { cwd ->
                Text(
                    text = cwd,
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clickable(onClick = onTogglePin)
                .padding(horizontal = 20.dp, vertical = 14.dp),
            horizontalArrangement = Arrangement.spacedBy(16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = Icons.Default.PushPin,
                contentDescription = null,
                tint = if (isPinned) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = if (isPinned) "Unpin session" else "Pin to top",
                    style = MaterialTheme.typography.bodyLarge,
                )
                Text(
                    text = if (isPinned) {
                        "Remove from pinned threads"
                    } else {
                        "Keep this session at the top of your list"
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clickable(onClick = onToggleArchive)
                .padding(horizontal = 20.dp, vertical = 14.dp),
            horizontalArrangement = Arrangement.spacedBy(16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                imageVector = if (isArchived) Icons.Default.Unarchive else Icons.Default.Archive,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurface,
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = if (isArchived) "Unarchive session" else "Archive session",
                    style = MaterialTheme.typography.bodyLarge,
                )
                Text(
                    text = if (isArchived) {
                        "Restore to your main session list"
                    } else {
                        "Hide in this app without closing on host"
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }

        if (canFork) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable(onClick = onFork)
                    .padding(horizontal = 20.dp, vertical = 14.dp),
                horizontalArrangement = Arrangement.spacedBy(16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Filled.CallSplit,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurface,
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = "Fork session",
                        style = MaterialTheme.typography.bodyLarge,
                    )
                    Text(
                        text = "Branch conversation into a new session",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }

        if (canClose) {
            HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable(onClick = onClose)
                    .padding(horizontal = 20.dp, vertical = 14.dp),
                horizontalArrangement = Arrangement.spacedBy(16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = Icons.Default.Close,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.error,
                )
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = "Close session on host",
                        style = MaterialTheme.typography.bodyLarge,
                        color = MaterialTheme.colorScheme.error,
                    )
                    Text(
                        text = "End session via ACP session/close",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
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
