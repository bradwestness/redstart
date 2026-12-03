package cc.westness.redstart

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.automirrored.filled.VolumeOff
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Keyboard
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.QrCodeScanner
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.ui.draw.scale
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.core.content.ContextCompat
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.NavigationDrawerItem
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.rememberDrawerState
import cc.westness.redstart.ui.theme.RedstartTheme
import cc.westness.redstart.ui.theme.ThemePreference
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.google.mlkit.vision.barcode.common.Barcode
import com.google.mlkit.vision.codescanner.GmsBarcodeScannerOptions
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning
import kotlinx.coroutines.launch
import uniffi.redstart_core.ConfigOptionInfo

class MainActivity : ComponentActivity() {
    private val vm: RedstartViewModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        handleIncomingIntent(intent)
        enableEdgeToEdge()
        setContent {
            val state by vm.state.collectAsState()
            RedstartTheme(preference = state.themePreference) {
                RedstartApp(
                    vm = vm,
                    onScanQr = ::launchQrScanner,
                )
            }
        }
    }

    override fun onResume() {
        super.onResume()
        vm.onAppForegrounded()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleIncomingIntent(intent)
    }

    private fun handleIncomingIntent(intent: Intent?) {
        val data = intent?.dataString ?: return
        if (data.startsWith("redstart://connect")) {
            vm.applyPairingPayload(data)
        }
    }

    private fun launchQrScanner() {
        val options = GmsBarcodeScannerOptions.Builder()
            .setBarcodeFormats(Barcode.FORMAT_QR_CODE)
            .enableAutoZoom()
            .build()
        val scanner = GmsBarcodeScanning.getClient(this, options)
        scanner.startScan()
            .addOnSuccessListener { barcode ->
                barcode.rawValue?.let { vm.applyPairingPayload(it) }
            }
    }
}

private fun isVpnActive(context: Context): Boolean {
    val cm = context.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
        ?: return false
    val active = cm.activeNetwork ?: return false
    val caps = cm.getNetworkCapabilities(active) ?: return false
    return caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun RedstartApp(
    vm: RedstartViewModel,
    onScanQr: () -> Unit,
) {
    val state by vm.state.collectAsState()
    val context = LocalContext.current
    val drawerState = rememberDrawerState(DrawerValue.Closed)
    val scope = rememberCoroutineScope()
    val haptics = LocalHapticFeedback.current
    val micPermissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission(),
    ) { granted ->
        if (!granted) {
            vm.dismissBanner()
        }
    }

    var urlInput by remember(state.url) { mutableStateOf(state.url) }
    var cwdInput by remember(state.cwd) { mutableStateOf(state.cwd) }
    var promptInput by remember { mutableStateOf("") }
    var isTypingMode by remember { mutableStateOf(false) }
    var showAllSessions by remember { mutableStateOf(false) }
    var activeConfigSheet by remember { mutableStateOf<ConfigOptionInfo?>(null) }
    var showVoiceSettingsSheet by remember { mutableStateOf(false) }

    val showVpnHint = state.url.contains(".ts.net") && !isVpnActive(context)
    val isDark = when (state.themePreference) {
        ThemePreference.SYSTEM -> isSystemInDarkTheme()
        ThemePreference.LIGHT -> false
        ThemePreference.DARK -> true
    }
    val birdRes = if (isDark) R.drawable.ic_redstart_bird_dark else R.drawable.ic_redstart_bird_light
    val visibleSessions = remember(state.sessions, state.sessionId, showAllSessions) {
        val active = state.sessions.filter { it.id == state.sessionId }
        val others = state.sessions.filterNot { it.id == state.sessionId }
        val combined = active + others
        if (showAllSessions) combined else combined.take(8)
    }

    ModalNavigationDrawer(
        drawerState = drawerState,
        drawerContent = {
            ModalDrawerSheet {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 4.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    IconButton(onClick = { scope.launch { drawerState.close() } }) {
                        Icon(Icons.Default.Close, contentDescription = "Close menu")
                    }
                    Text(
                        text = "Sessions",
                        style = MaterialTheme.typography.titleMedium,
                        modifier = Modifier
                            .weight(1f)
                            .padding(start = 8.dp),
                    )
                    IconButton(
                        onClick = {
                            vm.startNewSession()
                            scope.launch { drawerState.close() }
                        },
                    ) {
                        Icon(Icons.Default.Add, contentDescription = "New session")
                    }
                }
                HorizontalDivider()
                if (state.availableAgents.isNotEmpty()) {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = "Agents on ${state.hostName}",
                            style = MaterialTheme.typography.labelLarge,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        LazyRow(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            items(state.availableAgents, key = { it.id }) { agent ->
                                FilterChip(
                                    selected = agent.id == state.activeAgentId,
                                    onClick = {
                                        if (agent.id != state.activeAgentId) {
                                            vm.selectAgent(agent)
                                        }
                                        scope.launch { drawerState.close() }
                                    },
                                    label = { Text(agent.label) },
                                )
                            }
                        }
                    }
                    HorizontalDivider()
                }
                if (visibleSessions.isEmpty()) {
                    Text(
                        text = "No saved sessions yet.",
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.padding(16.dp),
                    )
                } else {
                    LazyColumn(modifier = Modifier.weight(1f, fill = false)) {
                        items(visibleSessions, key = { it.id }) { session ->
                            NavigationDrawerItem(
                                label = {
                                    Text(
                                        text = session.title?.takeIf { it.isNotBlank() } ?: session.id.take(12),
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                },
                                selected = session.id == state.sessionId,
                                onClick = {
                                    vm.selectSession(session)
                                    scope.launch { drawerState.close() }
                                },
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 2.dp),
                            )
                        }
                    }
                    if (state.sessions.size > 8) {
                        TextButton(
                            onClick = { showAllSessions = !showAllSessions },
                            modifier = Modifier.padding(horizontal = 12.dp),
                        ) {
                            Text(
                                if (showAllSessions) {
                                    "Show recent only"
                                } else {
                                    "Show all (${state.sessions.size})"
                                },
                            )
                        }
                    }
                }
                HorizontalDivider(modifier = Modifier.padding(vertical = 8.dp))
                NavigationDrawerItem(
                    icon = { Icon(Icons.AutoMirrored.Filled.VolumeUp, contentDescription = null) },
                    label = { Text("Voice & Speech") },
                    selected = showVoiceSettingsSheet,
                    onClick = {
                        scope.launch { drawerState.close() }
                        showVoiceSettingsSheet = true
                    },
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 2.dp),
                )
                NavigationDrawerItem(
                    icon = { Icon(Icons.Default.QrCodeScanner, contentDescription = null) },
                    label = { Text("Scan Pairing QR") },
                    selected = false,
                    onClick = {
                        scope.launch { drawerState.close() }
                        onScanQr()
                    },
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 2.dp),
                )
                NavigationDrawerItem(
                    icon = { Icon(Icons.Default.Settings, contentDescription = null) },
                    label = { Text("Connection Settings") },
                    selected = state.showConnectionEditor,
                    onClick = {
                        scope.launch { drawerState.close() }
                        vm.toggleConnectionEditor()
                    },
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 2.dp),
                )
                HorizontalDivider(modifier = Modifier.padding(vertical = 8.dp))
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 16.dp, vertical = 4.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text("Appearance", style = MaterialTheme.typography.titleSmall)
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        ThemePreference.entries.forEach { pref ->
                            FilterChip(
                                selected = state.themePreference == pref,
                                onClick = { vm.setThemePreference(pref) },
                                label = {
                                    Text(pref.name.lowercase().replaceFirstChar { it.uppercase() })
                                },
                            )
                        }
                    }
                }
            }
        },
    ) {
        state.errorDialogMessage?.let { errorText ->
            AlertDialog(
                onDismissRequest = vm::dismissErrorDialog,
                title = { Text("Connection Error") },
                text = {
                    SelectionContainer {
                        Text(errorText, style = MaterialTheme.typography.bodySmall)
                    }
                },
                confirmButton = {
                    TextButton(
                        onClick = {
                            vm.dismissErrorDialog()
                            if (state.url.isNotBlank()) {
                                vm.connect(state.url, state.cwd)
                            }
                        },
                    ) {
                        Text("Retry")
                    }
                },
                dismissButton = {
                    TextButton(onClick = vm::dismissErrorDialog) {
                        Text("Dismiss")
                    }
                },
            )
        }

        Scaffold(
            topBar = {
                TopAppBar(
                    navigationIcon = {
                        IconButton(
                            onClick = {
                                vm.refreshSessions()
                                scope.launch { drawerState.open() }
                            },
                        ) {
                            Image(
                                painter = painterResource(birdRes),
                                contentDescription = "Open Redstart menu",
                                modifier = Modifier.size(30.dp),
                            )
                        }
                    },
                    title = {
                        val activeSessionTitle = state.sessions
                            .firstOrNull { it.id == state.sessionId }
                            ?.title
                            ?.takeIf { it.isNotBlank() }
                        val primaryTitle = if (state.sessionId != null) {
                            activeSessionTitle ?: "New session"
                        } else {
                            state.hostName
                        }
                        val subtitle = if (state.isConnected) {
                            "${state.hostName} · ${state.connectionState}"
                        } else {
                            state.connectionState
                        }
                        Column {
                            Text(
                                text = primaryTitle,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                text = subtitle,
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    },
                    actions = {
                        IconButton(
                            onClick = {
                                if (state.isSpeaking) {
                                    vm.stopSpeaking()
                                } else {
                                    vm.toggleVoiceReplies()
                                }
                            },
                        ) {
                            Icon(
                                imageVector = if (state.voiceRepliesEnabled) {
                                    Icons.AutoMirrored.Filled.VolumeUp
                                } else {
                                    Icons.AutoMirrored.Filled.VolumeOff
                                },
                                contentDescription = if (state.voiceRepliesEnabled) {
                                    "Voice replies enabled (tap to mute)"
                                } else {
                                    "Voice replies muted (tap to enable)"
                                },
                                tint = if (state.voiceRepliesEnabled) {
                                    MaterialTheme.colorScheme.primary
                                } else {
                                    MaterialTheme.colorScheme.onSurfaceVariant
                                },
                            )
                        }
                    },
                )
            },
        ) { padding ->
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(padding)
                    .imePadding()
                    .padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (showVpnHint) {
                    Surface(
                        color = MaterialTheme.colorScheme.secondaryContainer,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            text = "Tailscale VPN doesn't appear active. Turn on Tailscale to reach .ts.net hosts.",
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.padding(10.dp),
                        )
                    }
                }

                if (!state.isConnected && state.url.isNotBlank() && !state.showConnectionEditor) {
                    Surface(
                        color = MaterialTheme.colorScheme.surfaceVariant,
                        shape = MaterialTheme.shapes.small,
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 12.dp, vertical = 4.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                text = state.connectionState,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.weight(1f),
                            )
                            TextButton(onClick = vm::reconnectNow) {
                                Text("Reconnect")
                            }
                        }
                    }
                }

                state.bannerMessage?.let { msg ->
                    Surface(
                        color = MaterialTheme.colorScheme.errorContainer,
                        shape = MaterialTheme.shapes.small,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 10.dp, vertical = 6.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(msg, style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(1f))
                            TextButton(onClick = vm::dismissBanner) { Text("Dismiss") }
                        }
                    }
                }

                if (state.showConnectionEditor) {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedTextField(
                            value = urlInput,
                            onValueChange = { urlInput = it },
                            label = { Text("Tailscale ACP URL") },
                            placeholder = { Text("wss://bazzite.tailc8ba29.ts.net:8444/acp") },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        OutlinedTextField(
                            value = cwdInput,
                            onValueChange = { cwdInput = it },
                            label = { Text("Workspace Directory") },
                            singleLine = true,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Button(
                                onClick = { vm.connect(urlInput, cwdInput) },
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

                PlanTrackerBanner(state.planSteps)

                val listState = rememberLazyListState()
                val lastItemTail = (state.items.lastOrNull() as? TimelineItem.Chat)?.body?.length ?: 0
                LaunchedEffect(state.items.size, lastItemTail) {
                    if (state.items.isNotEmpty()) {
                        listState.animateScrollToItem(state.items.lastIndex)
                    }
                }

                if (state.items.isEmpty() && state.isConnected) {
                    Column(
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxWidth()
                            .padding(24.dp),
                        verticalArrangement = Arrangement.Center,
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        Text(
                            text = "Connected to ${state.hostName}",
                            style = MaterialTheme.typography.titleMedium,
                        )
                        Text(
                            text = state.cwd,
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(top = 4.dp),
                        )
                        Text(
                            text = "Send a prompt below or type / for agent commands.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(top = 12.dp),
                        )
                    }
                } else {
                    LazyColumn(
                        state = listState,
                        modifier = Modifier.weight(1f),
                        verticalArrangement = Arrangement.spacedBy(10.dp, Alignment.Bottom),
                    ) {
                        items(state.items, key = { it.id }) { item ->
                            when (item) {
                                is TimelineItem.Chat -> ChatMessageCard(item)
                                is TimelineItem.Tool -> ToolCallCard(item)
                                is TimelineItem.Permission -> PermissionRequestCard(
                                    item = item,
                                    onRespond = vm::respondToPermission,
                                )
                            }
                        }
                    }
                }

                if (state.isGenerating) {
                    LinearProgressIndicator(
                        modifier = Modifier.fillMaxWidth(),
                        color = MaterialTheme.colorScheme.primary,
                    )
                }

                TuiStatusStrip(
                    activityLabel = state.activityLabel ?: if (state.isSpeaking) "Speaking…" else null,
                    configOptions = state.configOptions,
                    usedTokens = state.usedTokens,
                    maxTokens = state.maxTokens,
                    onSelectConfig = { activeConfigSheet = it },
                )

                activeConfigSheet?.let { opt ->
                    ConfigOptionBottomSheet(
                        option = opt,
                        onDismiss = { activeConfigSheet = null },
                        onChoose = { value -> vm.setConfigOption(opt.id, value) },
                    )
                }

                if (showVoiceSettingsSheet) {
                    VoiceSettingsBottomSheet(
                        voices = state.availableVoices,
                        selectedVoiceName = state.selectedVoiceName,
                        speechRate = state.speechRate,
                        speechPitch = state.speechPitch,
                        onSelectVoice = vm::selectVoice,
                        onSpeechRateChange = vm::setSpeechRate,
                        onSpeechPitchChange = vm::setSpeechPitch,
                        onPreview = vm::previewVoice,
                        onDismiss = { showVoiceSettingsSheet = false },
                    )
                }

                val filteredCommands = remember(promptInput, state.slashCommands) {
                    if (promptInput.startsWith("/")) {
                        val query = promptInput.trim().lowercase()
                        state.slashCommands.filter { it.name.lowercase().startsWith(query) }
                    } else {
                        emptyList()
                    }
                }

                if (filteredCommands.isNotEmpty()) {
                    Surface(
                        color = MaterialTheme.colorScheme.surface,
                        shape = MaterialTheme.shapes.medium,
                        tonalElevation = 4.dp,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(modifier = Modifier.padding(vertical = 4.dp)) {
                            filteredCommands.take(6).forEach { cmd ->
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable { promptInput = "${cmd.name} " }
                                        .padding(horizontal = 12.dp, vertical = 8.dp),
                                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Text(
                                        text = cmd.name,
                                        style = MaterialTheme.typography.bodySmall.copy(
                                            fontFamily = FontFamily.Monospace,
                                        ),
                                        color = MaterialTheme.colorScheme.primary,
                                    )
                                    if (cmd.description.isNotBlank()) {
                                        Text(
                                            text = cmd.description,
                                            style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                            modifier = Modifier.weight(1f),
                                        )
                                    }
                                }
                            }
                        }
                    }
                }

                AnimatedVisibility(visible = state.isListening) {
                    Surface(
                        color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.7f),
                        shape = MaterialTheme.shapes.medium,
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Icon(
                                    imageVector = Icons.Default.Mic,
                                    contentDescription = null,
                                    tint = MaterialTheme.colorScheme.primary,
                                    modifier = Modifier.size(16.dp),
                                )
                                Text(
                                    text = "Listening… release to send",
                                    style = MaterialTheme.typography.labelMedium.copy(
                                        fontFamily = FontFamily.Monospace,
                                    ),
                                    color = MaterialTheme.colorScheme.onPrimaryContainer,
                                    modifier = Modifier.weight(1f),
                                )
                                LinearProgressIndicator(
                                    progress = { (state.voiceRmsDb / 10f).coerceIn(0.08f, 1f) },
                                    color = MaterialTheme.colorScheme.primary,
                                    modifier = Modifier.size(width = 48.dp, height = 4.dp),
                                )
                            }
                            if (state.partialTranscript.isNotBlank()) {
                                Text(
                                    text = state.partialTranscript,
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = MaterialTheme.colorScheme.onPrimaryContainer,
                                )
                            }
                        }
                    }
                }

                val canSend = state.sessionId != null && state.isConnected
                val pttScale by animateFloatAsState(
                    targetValue = if (state.isListening) 1.02f else 1f,
                    label = "pttScale",
                )

                if (state.isGenerating) {
                    Surface(
                        shape = RoundedCornerShape(20.dp),
                        color = MaterialTheme.colorScheme.secondaryContainer,
                        tonalElevation = 2.dp,
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(58.dp)
                            .clickable(onClick = vm::cancelActiveTurn),
                    ) {
                        Row(
                            modifier = Modifier.fillMaxSize(),
                            horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterHorizontally),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(
                                imageVector = Icons.Default.Stop,
                                contentDescription = "Stop turn",
                                tint = MaterialTheme.colorScheme.onSecondaryContainer,
                                modifier = Modifier.size(22.dp),
                            )
                            Text(
                                text = "Stop response",
                                style = MaterialTheme.typography.titleSmall,
                                color = MaterialTheme.colorScheme.onSecondaryContainer,
                            )
                        }
                    }
                } else if (isTypingMode || promptInput.isNotBlank()) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        FilledTonalIconButton(
                            onClick = { isTypingMode = false },
                            modifier = Modifier.size(50.dp),
                        ) {
                            Icon(Icons.Default.Mic, contentDescription = "Switch to Push-to-Talk")
                        }
                        OutlinedTextField(
                            value = promptInput,
                            onValueChange = { promptInput = it },
                            placeholder = { Text("Type a prompt or /command…") },
                            modifier = Modifier.weight(1f),
                        )
                        FilledIconButton(
                            enabled = canSend && promptInput.isNotBlank(),
                            onClick = {
                                vm.sendPrompt(promptInput)
                                promptInput = ""
                                isTypingMode = false
                            },
                            modifier = Modifier.size(50.dp),
                        ) {
                            Icon(Icons.AutoMirrored.Filled.Send, contentDescription = "Send")
                        }
                    }
                } else {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        FilledTonalIconButton(
                            onClick = { isTypingMode = true },
                            modifier = Modifier.size(56.dp),
                        ) {
                            Icon(Icons.Default.Keyboard, contentDescription = "Type a prompt")
                        }
                        Surface(
                            shape = RoundedCornerShape(22.dp),
                            color = if (state.isListening) {
                                MaterialTheme.colorScheme.primary
                            } else if (canSend) {
                                MaterialTheme.colorScheme.primary
                            } else {
                                MaterialTheme.colorScheme.surfaceVariant
                            },
                            tonalElevation = if (state.isListening) 6.dp else 2.dp,
                            shadowElevation = if (state.isListening) 8.dp else 3.dp,
                            modifier = Modifier
                                .weight(1f)
                                .height(64.dp)
                                .scale(pttScale)
                                .pointerInput(canSend, state.sessionId) {
                                    awaitEachGesture {
                                        awaitFirstDown(requireUnconsumed = false)
                                        if (!canSend) return@awaitEachGesture
                                        val hasMic = ContextCompat.checkSelfPermission(
                                            context,
                                            Manifest.permission.RECORD_AUDIO,
                                        ) == PackageManager.PERMISSION_GRANTED
                                        if (!hasMic) {
                                            micPermissionLauncher.launch(Manifest.permission.RECORD_AUDIO)
                                            waitForUpOrCancellation()
                                            return@awaitEachGesture
                                        }
                                        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                                        vm.startPushToTalk(
                                            draftPrefix = promptInput,
                                            onSent = { promptInput = "" },
                                        )
                                        val up = waitForUpOrCancellation()
                                        if (up != null) {
                                            vm.stopPushToTalk()
                                        } else {
                                            vm.cancelPushToTalk()
                                        }
                                    }
                                },
                        ) {
                            Row(
                                modifier = Modifier.fillMaxSize(),
                                horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterHorizontally),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Icon(
                                    imageVector = Icons.Default.Mic,
                                    contentDescription = "Hold to talk",
                                    tint = if (canSend) {
                                        MaterialTheme.colorScheme.onPrimary
                                    } else {
                                        MaterialTheme.colorScheme.onSurfaceVariant
                                    },
                                    modifier = Modifier.size(26.dp),
                                )
                                Text(
                                    text = if (state.isListening) {
                                        "Listening… Release to Send"
                                    } else {
                                        "Hold to Talk"
                                    },
                                    style = MaterialTheme.typography.titleMedium,
                                    color = if (canSend) {
                                        MaterialTheme.colorScheme.onPrimary
                                    } else {
                                        MaterialTheme.colorScheme.onSurfaceVariant
                                    },
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}
