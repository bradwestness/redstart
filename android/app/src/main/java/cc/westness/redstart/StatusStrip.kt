package cc.westness.redstart

import cc.westness.redstart.ui.theme.ThemePreference

import android.content.Intent
import android.net.Uri
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandHorizontally
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkHorizontally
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
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.DocumentScanner
import androidx.compose.material.icons.filled.Folder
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
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.foundation.shape.RoundedCornerShape
import kotlinx.coroutines.delay
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import uniffi.redstart_core.ConfigOptionInfo
import uniffi.redstart_core.SessionInfo

@Composable
fun TuiStatusStrip(
    activityLabel: String?,
    configOptions: List<ConfigOptionInfo>,
    usedTokens: ULong?,
    maxTokens: ULong?,
    onSelectConfig: (ConfigOptionInfo) -> Unit,
    modifier: Modifier = Modifier,
    gitBranchLabel: String? = null,
    onOpenWorkspace: (() -> Unit)? = null,
    planBadgeLabel: String? = null,
    planVisible: Boolean = false,
    planAllDone: Boolean = false,
    onTogglePlan: (() -> Unit)? = null,
) {
    if (activityLabel == null &&
        configOptions.isEmpty() &&
        usedTokens == null &&
        gitBranchLabel == null &&
        planBadgeLabel == null
    ) {
        return
    }

    Row(
        modifier = modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        AnimatedVisibility(
            visible = activityLabel != null,
            enter = fadeIn() + expandHorizontally(),
            exit = fadeOut() + shrinkHorizontally(),
        ) {
            Surface(
                color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.55f),
                shape = MaterialTheme.shapes.small,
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
                    Text(
                        text = activityLabel ?: "",
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.onPrimaryContainer,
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
            if (planBadgeLabel != null && onTogglePlan != null) {
                val accentColor = if (planAllDone) Color(0xFF4ADE80) else MaterialTheme.colorScheme.primary
                Surface(
                    color = if (planVisible) accentColor.copy(alpha = 0.16f) else MaterialTheme.colorScheme.surface.copy(alpha = 0.72f),
                    shape = MaterialTheme.shapes.small,
                    border = BorderStroke(
                        1.dp,
                        if (planVisible || planAllDone) accentColor.copy(alpha = 0.55f) else MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.8f),
                    ),
                    modifier = Modifier.clickable(onClick = onTogglePlan),
                ) {
                    Text(
                        text = planBadgeLabel,
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = if (planVisible || planAllDone) accentColor else MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        modifier = Modifier.padding(horizontal = 7.dp, vertical = 4.dp),
                    )
                }
            }
            if (gitBranchLabel != null && onOpenWorkspace != null) {
                Surface(
                    color = MaterialTheme.colorScheme.surface.copy(alpha = 0.72f),
                    shape = MaterialTheme.shapes.small,
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.8f)),
                    modifier = Modifier.clickable(onClick = onOpenWorkspace),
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
                            text = gitBranchLabel,
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                        )
                    }
                }
            }
            configOptions.forEach { opt ->
                val currentLabel = opt.options
                    .firstOrNull { it.value == opt.currentValue }
                    ?.name ?: opt.currentValue
                val chipLabel = formatConfigChipLabel(opt.name, currentLabel)
                Surface(
                    color = MaterialTheme.colorScheme.surface.copy(alpha = 0.72f),
                    shape = MaterialTheme.shapes.small,
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.8f)),
                    modifier = Modifier.clickable(enabled = opt.options.size > 1) {
                        onSelectConfig(opt)
                    },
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

            if (usedTokens != null) {
                val label = formatUsage(usedTokens, maxTokens)
                val highUsage = maxTokens != null && maxTokens > 0u &&
                    (usedTokens.toDouble() / maxTokens.toDouble()) >= 0.75
                Surface(
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.7f),
                    shape = MaterialTheme.shapes.small,
                    border = BorderStroke(
                        1.dp,
                        if (highUsage) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant,
                    ),
                ) {
                    Text(
                        text = label,
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = if (highUsage) Color(0xFFF59E0B) else MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                    )
                }
            }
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
    handsFreeEnabled: Boolean,
    rawAudioPromptsEnabled: Boolean,
    volumeKeyPttEnabled: Boolean,
    mediaButtonEnabled: Boolean,
    pttAutoSendEnabled: Boolean,
    enterToSendEnabled: Boolean,
    busySendMode: BusySendMode,
    themePreference: ThemePreference,
    agentSupportsAudio: Boolean,
    isSpeaking: Boolean,
    onToggleVoiceReplies: () -> Unit,
    onHandsFreeChange: (Boolean) -> Unit,
    onRawAudioChange: (Boolean) -> Unit,
    onVolumeKeyPttChange: (Boolean) -> Unit,
    onMediaButtonChange: (Boolean) -> Unit,
    onPttAutoSendChange: (Boolean) -> Unit,
    onEnterToSendChange: (Boolean) -> Unit,
    onBusySendModeChange: (BusySendMode) -> Unit,
    onThemePreferenceChange: (ThemePreference) -> Unit,
    onOpenAbout: () -> Unit,
    onStopSpeaking: () -> Unit,
    onOpenVoiceSettings: () -> Unit,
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
) {
    val context = LocalContext.current
    var showLicenses by remember { mutableStateOf(false) }
    val openUrl: (String) -> Unit = { url ->
        runCatching {
            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
        }
    }

    if (showLicenses) {
        val catalog = remember(context) { OssLicensesLoader.load(context) }
        OssLicensesBottomSheet(
            catalog = catalog,
            onOpenUrl = openUrl,
            onDismiss = { showLicenses = false },
        )
    } else {
        ModalBottomSheet(onDismissRequest = onDismiss) {
            AboutSheetContent(
                versionName = versionName,
                birdDrawableRes = birdDrawableRes,
                onOpenUrl = openUrl,
                onOpenLicenses = { showLicenses = true },
            )
        }
    }
}

@Composable
internal fun AboutSheetContent(
    versionName: String,
    birdDrawableRes: Int,
    onOpenUrl: (String) -> Unit,
    onOpenLicenses: () -> Unit = {},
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
        Text(
            text = "Redstart",
            style = MaterialTheme.typography.headlineSmall,
        )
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

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NewSessionRepoBottomSheet(
    currentCwd: String,
    knownCwds: List<String>,
    onStartInCwd: (String) -> Unit,
    onDismiss: () -> Unit,
    onBrowseDirs: suspend (String) -> DirectoryListUi? = { null },
) {
    var customCwd by remember(currentCwd) { mutableStateOf(currentCwd) }
    var dirListing by remember { mutableStateOf<DirectoryListUi?>(null) }
    var isBrowsing by remember { mutableStateOf(false) }

    LaunchedEffect(customCwd) {
        delay(140)
        isBrowsing = true
        dirListing = onBrowseDirs(customCwd)
        isBrowsing = false
    }

    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(bottom = 24.dp),
        ) {
            Text(
                text = "New Session Directory",
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
            )
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 6.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                OutlinedTextField(
                    value = customCwd,
                    onValueChange = { customCwd = it },
                    label = { Text("Working directory") },
                    singleLine = true,
                    modifier = Modifier.weight(1f),
                )
                Button(
                    enabled = customCwd.isNotBlank(),
                    onClick = {
                        onStartInCwd(customCwd.trim())
                        onDismiss()
                    },
                ) {
                    Text("Start")
                }
            }

            // Live folder browser & autocomplete list
            Surface(
                shape = RoundedCornerShape(10.dp),
                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 6.dp),
            ) {
                Column(modifier = Modifier.fillMaxWidth()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 12.dp, vertical = 6.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = dirListing?.currentDir ?: customCwd.ifBlank { "/" },
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                            val parent = dirListing?.parentDir
                            TextButton(
                                enabled = parent != null,
                                onClick = { if (parent != null) customCwd = parent },
                            ) {
                                Text("↑ Up")
                            }
                            TextButton(onClick = { customCwd = "~" }) {
                                Text("~")
                            }
                        }
                    }
                    HorizontalDivider()
                    val entries = dirListing?.entries.orEmpty()
                    when {
                        isBrowsing && entries.isEmpty() -> {
                            Text(
                                text = "Loading folders…",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(12.dp),
                            )
                        }
                        entries.isEmpty() -> {
                            Text(
                                text = if (!dirListing?.filter.isNullOrBlank()) {
                                    "No folders matching \"${dirListing?.filter}\""
                                } else {
                                    "No subdirectories"
                                },
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(12.dp),
                            )
                        }
                        else -> {
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(max = 220.dp)
                                    .verticalScroll(rememberScrollState()),
                            ) {
                                entries.forEach { entry ->
                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .clickable { customCwd = entry.path }
                                            .padding(horizontal = 12.dp, vertical = 10.dp),
                                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        Icon(
                                            imageVector = Icons.Default.Folder,
                                            contentDescription = null,
                                            tint = if (entry.isGitRepo) {
                                                MaterialTheme.colorScheme.primary
                                            } else {
                                                MaterialTheme.colorScheme.onSurfaceVariant
                                            },
                                            modifier = Modifier.size(18.dp),
                                        )
                                        Text(
                                            text = entry.name,
                                            style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                            modifier = Modifier.weight(1f),
                                        )
                                        if (entry.isGitRepo) {
                                            Surface(
                                                shape = RoundedCornerShape(6.dp),
                                                color = MaterialTheme.colorScheme.primary.copy(alpha = 0.16f),
                                                border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.45f)),
                                            ) {
                                                Text(
                                                    text = "git",
                                                    style = MaterialTheme.typography.labelSmall,
                                                    color = MaterialTheme.colorScheme.primary,
                                                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp),
                                                )
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if (knownCwds.isNotEmpty()) {
                HorizontalDivider(modifier = Modifier.padding(vertical = 6.dp))
                Text(
                    text = "Recent Directories",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp),
                )
                knownCwds.forEach { path ->
                    val shortLabel = path.trimEnd('/').substringAfterLast('/').ifBlank { path }
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable {
                                onStartInCwd(path)
                                onDismiss()
                            }
                            .padding(horizontal = 20.dp, vertical = 10.dp),
                        horizontalArrangement = Arrangement.spacedBy(14.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(
                            imageVector = Icons.Default.Folder,
                            contentDescription = null,
                            tint = if (path == currentCwd) {
                                MaterialTheme.colorScheme.primary
                            } else {
                                MaterialTheme.colorScheme.onSurfaceVariant
                            },
                        )
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = shortLabel,
                                style = MaterialTheme.typography.bodyLarge,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                text = path,
                                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }
        }
    }
}

private fun formatConfigChipLabel(optionName: String, currentValue: String): String {
    val ambiguous = setOf(
        "auto", "off", "on", "default", "low", "medium", "high", "none", "ask", "allow", "deny", "enabled", "disabled",
    )
    if (currentValue.trim().lowercase() !in ambiguous) return currentValue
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

private fun formatUsage(used: ULong, max: ULong?): String {
    fun shortNum(v: ULong): String = when {
        v >= 1_000_000u -> String.format("%.1fM", v.toDouble() / 1_000_000.0)
        v >= 1_000u -> "${v / 1_000u}k"
        else -> v.toString()
    }
    return if (max != null && max > 0u) {
        val pct = ((used.toDouble() / max.toDouble()) * 100.0).toInt().coerceIn(0, 100)
        "${shortNum(used)}/${shortNum(max)} ($pct%)"
    } else {
        "${shortNum(used)} tok"
    }
}
