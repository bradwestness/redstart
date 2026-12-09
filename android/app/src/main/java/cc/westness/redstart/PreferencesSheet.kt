package cc.westness.redstart

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.filled.KeyboardReturn
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.filled.AutoAwesome
import androidx.compose.material.icons.filled.DirectionsCar
import androidx.compose.material.icons.filled.GraphicEq
import androidx.compose.material.icons.filled.HeadsetMic
import androidx.compose.material.icons.filled.Key
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.NotificationsActive
import androidx.compose.material.icons.filled.RecordVoiceOver
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.PrimaryTabRow
import androidx.compose.material3.Switch
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.ThemePreference

data class PushHostContext(
    val hostId: String,
    val hostName: String,
    val wsUrl: String,
    val token: String?,
)

enum class PreferencesTab(val label: String, val icon: ImageVector) {
    GENERAL("General", Icons.Default.Tune),
    VOICE("Voice", Icons.Default.Mic),
    AUTH("Auth", Icons.Default.Key),
}

@OptIn(ExperimentalMaterial3Api::class)
@Suppress("LongParameterList", "LongMethod")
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
    featureTipsEnabled: Boolean = true,
    onFeatureTipsEnabledChange: (Boolean) -> Unit = {},
    onResetFeatureTips: () -> Unit = {},
    pushHost: PushHostContext? = null,
    initialTab: PreferencesTab = PreferencesTab.GENERAL,
    onDismiss: () -> Unit,
) {
    var selectedTab by remember(initialTab) { mutableStateOf(initialTab) }
    var showPushSheet by remember { mutableStateOf(false) }

    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(modifier = Modifier.fillMaxWidth().padding(bottom = 20.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 4.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(text = "Preferences", style = MaterialTheme.typography.titleMedium)
                if (isSpeaking) TextButton(onClick = onStopSpeaking) { Text("Stop speaking") }
            }

            PrimaryTabRow(
                selectedTabIndex = selectedTab.ordinal,
                containerColor = MaterialTheme.colorScheme.surface,
                contentColor = MaterialTheme.colorScheme.onSurface,
            ) {
                PreferencesTab.entries.forEach { tab ->
                    Tab(
                        selected = selectedTab == tab,
                        onClick = { selectedTab = tab },
                        text = {
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Icon(
                                    imageVector = tab.icon,
                                    contentDescription = null,
                                    modifier = Modifier.size(16.dp),
                                )
                                Text(tab.label, style = MaterialTheme.typography.labelLarge)
                            }
                        },
                    )
                }
            }

            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState()),
            ) {
                when (selectedTab) {
                    PreferencesTab.GENERAL -> PreferencesGeneralTab(
                        enterToSendEnabled = enterToSendEnabled,
                        busySendMode = busySendMode,
                        themePreference = themePreference,
                        featureTipsEnabled = featureTipsEnabled,
                        pushHost = pushHost,
                        onEnterToSendChange = onEnterToSendChange,
                        onBusySendModeChange = onBusySendModeChange,
                        onThemePreferenceChange = onThemePreferenceChange,
                        onFeatureTipsEnabledChange = onFeatureTipsEnabledChange,
                        onResetFeatureTips = onResetFeatureTips,
                        onOpenPushNotifications = { showPushSheet = true },
                        onOpenAbout = {
                            onDismiss()
                            onOpenAbout()
                        },
                    )
                    PreferencesTab.VOICE -> PreferencesVoiceTab(
                        voiceRepliesEnabled = voiceRepliesEnabled,
                        conciseModeEnabled = conciseModeEnabled,
                        handsFreeEnabled = handsFreeEnabled,
                        rawAudioPromptsEnabled = rawAudioPromptsEnabled,
                        volumeKeyPttEnabled = volumeKeyPttEnabled,
                        mediaButtonEnabled = mediaButtonEnabled,
                        pttAutoSendEnabled = pttAutoSendEnabled,
                        agentSupportsAudio = agentSupportsAudio,
                        onToggleVoiceReplies = onToggleVoiceReplies,
                        onConciseModeChange = onConciseModeChange,
                        onHandsFreeChange = onHandsFreeChange,
                        onRawAudioChange = onRawAudioChange,
                        onVolumeKeyPttChange = onVolumeKeyPttChange,
                        onMediaButtonChange = onMediaButtonChange,
                        onPttAutoSendChange = onPttAutoSendChange,
                        onOpenVoiceSettings = {
                            onDismiss()
                            onOpenVoiceSettings()
                        },
                        onEnterDrivingMode = {
                            onDismiss()
                            onEnterDrivingMode()
                        },
                    )
                    PreferencesTab.AUTH -> PreferencesAuthTab(
                        authSupportsLogout = authSupportsLogout,
                        authMethodsCount = authMethodsCount,
                        pushHost = pushHost,
                        onOpenAuth = {
                            onDismiss()
                            onOpenAuth()
                        },
                    )
                }
            }
        }
    }

    if (showPushSheet && pushHost != null) {
        PushNotificationsBottomSheet(
            hostId = pushHost.hostId,
            hostName = pushHost.hostName,
            wsUrl = pushHost.wsUrl,
            token = pushHost.token,
            onDismiss = { showPushSheet = false },
        )
    }
}

@Suppress("LongParameterList")
@Composable
private fun PreferencesGeneralTab(
    enterToSendEnabled: Boolean,
    busySendMode: BusySendMode,
    themePreference: ThemePreference,
    featureTipsEnabled: Boolean,
    pushHost: PushHostContext?,
    onEnterToSendChange: (Boolean) -> Unit,
    onBusySendModeChange: (BusySendMode) -> Unit,
    onThemePreferenceChange: (ThemePreference) -> Unit,
    onFeatureTipsEnabledChange: (Boolean) -> Unit,
    onResetFeatureTips: () -> Unit,
    onOpenPushNotifications: () -> Unit,
    onOpenAbout: () -> Unit,
) {
    val context = LocalContext.current
    AppearanceAndAboutSection(
        themePreference = themePreference,
        onThemePreferenceChange = onThemePreferenceChange,
        onOpenAbout = onOpenAbout,
    )
    HorizontalDivider()
    BusySendModeSettingRow(mode = busySendMode, onModeChange = onBusySendModeChange)
    HorizontalDivider()
    PrefToggleRow(
        icon = Icons.AutoMirrored.Filled.KeyboardReturn,
        title = "Send on Enter",
        subtitle = "Enter key sends messages (Shift+Enter inserts a newline)",
        checked = enterToSendEnabled,
        onCheckedChange = onEnterToSendChange,
    )
    if (pushHost != null && pushHost.wsUrl.isNotBlank()) {
        val pushActive = UnifiedPushManager.hasEnabledPushForHost(context, pushHost.hostId)
        HorizontalDivider()
        PrefNavRow(
            icon = Icons.Default.NotificationsActive,
            title = "Wake-Up Push Notifications",
            subtitle = if (pushActive) {
                "Active on ${pushHost.hostName.ifBlank { "this host" }} · tap to manage ntfy / UnifiedPush"
            } else {
                "Configure zero-relay ntfy, UnifiedPush, or webhook wake-up alerts"
            },
            onClick = onOpenPushNotifications,
        )
    }
    HorizontalDivider()
    PrefToggleRow(
        icon = Icons.Default.AutoAwesome,
        title = "Feature Tips & Nudges",
        subtitle = "Show occasional in-context hints for gestures and shortcuts (synced)",
        checked = featureTipsEnabled,
        onCheckedChange = onFeatureTipsEnabledChange,
    )
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 52.dp, end = 20.dp, bottom = 8.dp),
        horizontalArrangement = Arrangement.Start,
    ) {
        TextButton(onClick = onResetFeatureTips) {
            Text("Reset tips")
        }
    }
}

@Suppress("LongParameterList")
@Composable
private fun PreferencesVoiceTab(
    voiceRepliesEnabled: Boolean,
    conciseModeEnabled: Boolean,
    handsFreeEnabled: Boolean,
    rawAudioPromptsEnabled: Boolean,
    volumeKeyPttEnabled: Boolean,
    mediaButtonEnabled: Boolean,
    pttAutoSendEnabled: Boolean,
    agentSupportsAudio: Boolean,
    onToggleVoiceReplies: () -> Unit,
    onConciseModeChange: (Boolean) -> Unit,
    onHandsFreeChange: (Boolean) -> Unit,
    onRawAudioChange: (Boolean) -> Unit,
    onVolumeKeyPttChange: (Boolean) -> Unit,
    onMediaButtonChange: (Boolean) -> Unit,
    onPttAutoSendChange: (Boolean) -> Unit,
    onOpenVoiceSettings: () -> Unit,
    onEnterDrivingMode: () -> Unit,
) {
    PrefToggleRow(
        icon = Icons.AutoMirrored.Filled.VolumeUp,
        title = "Spoken Replies",
        subtitle = "Read assistant replies aloud as they stream",
        checked = voiceRepliesEnabled,
        onCheckedChange = { onToggleVoiceReplies() },
    )
    if (voiceRepliesEnabled) {
        PrefNavRow(
            icon = Icons.Default.Tune,
            title = "Voice, Speed & Pitch…",
            subtitle = "Choose TTS voice, speaking rate, and pitch",
            onClick = onOpenVoiceSettings,
        )
    }
    HorizontalDivider()
    PrefToggleRow(
        icon = Icons.Default.RecordVoiceOver,
        title = "Hands-Free Loop",
        subtitle = "Auto-listen again after each spoken reply",
        checked = handsFreeEnabled,
        onCheckedChange = onHandsFreeChange,
    )
    PrefNavRow(
        icon = Icons.Default.DirectionsCar,
        title = "Driving Mode",
        subtitle = "Full-screen eyes-free oscilloscope — or swipe up on mic",
        onClick = onEnterDrivingMode,
    )
    HorizontalDivider()
    PrefToggleRow(
        icon = Icons.Default.Tune,
        title = "Voice / Mobile Concise Mode",
        subtitle = "Append a concise, speakable style instruction to new sessions",
        checked = conciseModeEnabled,
        onCheckedChange = onConciseModeChange,
    )
    PrefToggleRow(
        icon = Icons.AutoMirrored.Filled.Send,
        title = "Auto-Send Push-to-Talk",
        subtitle = "Send automatically when voice dictation finishes; turn off to edit first",
        checked = pttAutoSendEnabled,
        onCheckedChange = onPttAutoSendChange,
    )
    PrefToggleRow(
        icon = Icons.Default.GraphicEq,
        title = "Direct Audio Input",
        subtitle = if (agentSupportsAudio) {
            "Send raw voice clips (supported by this agent)"
        } else {
            "Uses on-device STT until an audio-capable agent connects"
        },
        checked = rawAudioPromptsEnabled,
        onCheckedChange = onRawAudioChange,
    )
    PrefToggleRow(
        icon = Icons.Default.Mic,
        title = "Volume-Key Push-to-Talk",
        subtitle = "Hold Volume Up or Down to talk eyes-free",
        checked = volumeKeyPttEnabled,
        onCheckedChange = onVolumeKeyPttChange,
    )
    PrefToggleRow(
        icon = Icons.Default.HeadsetMic,
        title = "Bluetooth / Earbuds Button",
        subtitle = "Tap Pixel Buds or headset button to talk or interrupt TTS",
        checked = mediaButtonEnabled,
        onCheckedChange = onMediaButtonChange,
    )
}

@Composable
private fun PreferencesAuthTab(
    authSupportsLogout: Boolean,
    authMethodsCount: Int,
    pushHost: PushHostContext?,
    onOpenAuth: () -> Unit,
) {
    var loading by remember(pushHost?.wsUrl, pushHost?.token) { mutableStateOf(!pushHost?.wsUrl.isNullOrBlank()) }
    var manifest by remember(pushHost?.wsUrl, pushHost?.token) { mutableStateOf<HostManifestInfo?>(null) }
    LaunchedEffect(pushHost?.wsUrl, pushHost?.token) {
        val host = pushHost?.takeIf { it.wsUrl.isNotBlank() }
        if (host == null) {
            manifest = null
            loading = false
        } else {
            loading = true
            manifest = HostManifestClient.fetch(host.wsUrl, host.token)
            loading = false
        }
    }
    val current = manifest
    val title = when {
        loading -> "Checking host authentication…"
        current != null -> current.summaryTitle()
        else -> "Host authentication status unavailable"
    }
    val subtitle = current?.summarySubtitle() ?: "Host Identity & Tailscale Auth"
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(Icons.Default.Key, contentDescription = null, modifier = Modifier.size(20.dp))
        Column(modifier = Modifier.weight(1f)) {
            Text(text = title, style = MaterialTheme.typography.bodyMedium)
            Text(text = subtitle, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
    HorizontalDivider()
    if (authSupportsLogout || authMethodsCount > 0) {
        AgentAuthSettingRow(
            supportsLogout = authSupportsLogout,
            methodsCount = authMethodsCount,
            onOpenAuth = onOpenAuth,
        )
    } else {
        Text(
            text = "The active agent does not advertise separate sign-in methods.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = 20.dp, vertical = 20.dp),
        )
    }
}

@Composable
private fun PrefToggleRow(
    icon: ImageVector,
    title: String,
    subtitle: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable { onCheckedChange(!checked) }
            .padding(horizontal = 20.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = if (checked) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Column(modifier = Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Switch(checked = checked, onCheckedChange = onCheckedChange)
    }
}

@Composable
private fun PrefNavRow(
    icon: ImageVector,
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
