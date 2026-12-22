package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.automirrored.filled.Backspace
import androidx.compose.material.icons.automirrored.filled.KeyboardReturn
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.DeleteOutline
import androidx.compose.material.icons.filled.DesktopWindows
import androidx.compose.material.icons.filled.PanTool
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy

@Composable
internal fun VirtualDisplaySheetHost(
    state: RedstartUiState,
    modals: RedstartModalState,
) {
    if (!modals.showVirtualBrowser) return
    VirtualDisplayDialog(
        baseWsUrl = state.url,
        token = state.token,
        preferredDisplayId = modals.virtualBrowserDisplayId,
        vdisplayChangedSeq = state.vdisplayChangedSeq,
        onDismiss = {
            modals.showVirtualBrowser = false
            modals.virtualBrowserDisplayId = null
        },
    )
}

@Composable
internal fun VirtualDisplayDialog(
    baseWsUrl: String,
    token: String?,
    preferredDisplayId: String? = null,
    vdisplayChangedSeq: Long = 0L,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val controller = remember(baseWsUrl, token) {
        VirtualDisplayController(baseWsUrl, token, scope)
    }
    val ui by controller.uiState.collectAsState()
    var urlInput by remember { mutableStateOf("") }
    var textInput by remember { mutableStateOf("") }
    var lastHandledChangeSeq by remember(controller) { mutableLongStateOf(vdisplayChangedSeq) }

    LaunchedEffect(controller, preferredDisplayId) {
        controller.refreshAndAttach(preferredDisplayId)
    }
    LaunchedEffect(controller, vdisplayChangedSeq) {
        if (vdisplayChangedSeq != lastHandledChangeSeq) {
            lastHandledChangeSeq = vdisplayChangedSeq
            controller.refreshSessionsOnChange(preferredDisplayId)
        }
    }
    LaunchedEffect(ui.activeSummary?.url) {
        val current = ui.activeSummary?.url
        if (!current.isNullOrBlank()) urlInput = current
    }
    DisposableEffect(controller) {
        onDispose { controller.dispose() }
    }

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(
            usePlatformDefaultWidth = false,
            decorFitsSystemWindows = false,
            securePolicy = SecureFlagPolicy.SecureOn,
        ),
    ) {
        Surface(
            modifier = Modifier
                .fillMaxSize()
                .systemBarsPadding()
                .imePadding(),
            color = MaterialTheme.colorScheme.background,
        ) {
            Column(modifier = Modifier.fillMaxSize()) {
                VirtualDisplayHeader(
                    ui = ui,
                    onNew = { controller.launchNew() },
                    onDismiss = onDismiss,
                )
                HorizontalDivider()
                VirtualDisplayAddressBar(
                    urlInput = urlInput,
                    onUrlChange = { urlInput = it },
                    onGo = { controller.navigate(urlInput) },
                    onBack = { controller.history("back") },
                    onForward = { controller.history("forward") },
                    onReload = { controller.history("reload") },
                )
                VirtualDisplayControlBar(
                    ui = ui,
                    onTakeControl = { controller.setControlMode("human_control") },
                    onPause = { controller.setControlMode("paused") },
                    onHandBack = { controller.setControlMode("agent_autonomous") },
                    onDestroy = { controller.destroyActive() },
                )
                ui.activeSummary?.takeoverReason?.takeIf { ui.activeSummary?.controlMode == "human_control" }?.let { reason ->
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.4f),
                    ) {
                        Text(
                            text = "Agent needs your help: $reason",
                            style = MaterialTheme.typography.labelMedium,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                        )
                    }
                }
                ui.error?.let { err ->
                    Text(
                        text = err,
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.labelSmall,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
                    )
                }
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .background(Color(0xFF0D1117)),
                    contentAlignment = Alignment.Center,
                ) {
                    VirtualDisplayViewport(
                        ui = ui,
                        onLaunch = { controller.launchNew() },
                        onClick = controller::sendClick,
                        onScroll = controller::sendScroll,
                    )
                }
                if (ui.activeSummary?.controlMode == "human_control") {
                    VirtualDisplayQuickInputBar(
                        text = textInput,
                        onTextChange = { textInput = it },
                        onSendText = {
                            if (textInput.isNotEmpty()) {
                                controller.sendText(textInput)
                                textInput = ""
                            }
                        },
                        onKey = controller::sendKey,
                    )
                }
            }
        }
    }
}

@Composable
private fun VirtualDisplayHeader(
    ui: VirtualDisplayUiState,
    onNew: () -> Unit,
    onDismiss: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.weight(1f),
        ) {
            Icon(
                imageVector = Icons.Default.DesktopWindows,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.primary,
                modifier = Modifier.size(20.dp),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = "Virtual Browser",
                    style = MaterialTheme.typography.titleSmall,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                val fp = ui.fingerprint?.let { "E2EE $it · " } ?: ""
                Text(
                    text = "$fp${VirtualDisplayMath.controlModeLabel(ui.activeSummary?.controlMode)}",
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = onNew) {
                Icon(Icons.Default.Add, contentDescription = "Launch new sandboxed browser")
            }
            IconButton(onClick = onDismiss) {
                Icon(Icons.Default.Close, contentDescription = "Close virtual browser")
            }
        }
    }
}

@Composable
private fun VirtualDisplayAddressBar(
    urlInput: String,
    onUrlChange: (String) -> Unit,
    onGo: () -> Unit,
    onBack: () -> Unit,
    onForward: () -> Unit,
    onReload: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 8.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        IconButton(onClick = onBack, modifier = Modifier.size(34.dp)) {
            Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back", modifier = Modifier.size(18.dp))
        }
        IconButton(onClick = onForward, modifier = Modifier.size(34.dp)) {
            Icon(Icons.AutoMirrored.Filled.ArrowForward, contentDescription = "Forward", modifier = Modifier.size(18.dp))
        }
        IconButton(onClick = onReload, modifier = Modifier.size(34.dp)) {
            Icon(Icons.Default.Refresh, contentDescription = "Reload", modifier = Modifier.size(18.dp))
        }
        OutlinedTextField(
            value = urlInput,
            onValueChange = onUrlChange,
            singleLine = true,
            placeholder = { Text("https://...", style = MaterialTheme.typography.bodySmall) },
            textStyle = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Go),
            keyboardActions = KeyboardActions(onGo = { onGo() }),
            modifier = Modifier.weight(1f),
        )
    }
}

@Composable
private fun VirtualDisplayControlBar(
    ui: VirtualDisplayUiState,
    onTakeControl: () -> Unit,
    onPause: () -> Unit,
    onHandBack: () -> Unit,
    onDestroy: () -> Unit,
) {
    val summary = ui.activeSummary ?: return
    val mode = summary.controlMode
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 10.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (mode != "human_control") {
            Button(onClick = onTakeControl) {
                Icon(Icons.Default.PanTool, contentDescription = null, modifier = Modifier.size(15.dp))
                Text(" Take Control", style = MaterialTheme.typography.labelSmall)
            }
        }
        OutlinedButton(onClick = onPause, enabled = mode != "paused") {
            Icon(Icons.Default.Pause, contentDescription = null, modifier = Modifier.size(15.dp))
            Text(" Pause", style = MaterialTheme.typography.labelSmall)
        }
        if (summary.computerUseEnabled && mode != "agent_autonomous") {
            FilledTonalButton(onClick = onHandBack) {
                Icon(Icons.Default.PlayArrow, contentDescription = null, modifier = Modifier.size(15.dp))
                Text(" Hand Back", style = MaterialTheme.typography.labelSmall)
            }
        }
        IconButton(onClick = onDestroy) {
            Icon(Icons.Default.DeleteOutline, contentDescription = "Destroy sandboxed browser")
        }
    }
}

@Composable
private fun VirtualDisplayViewport(
    ui: VirtualDisplayUiState,
    onLaunch: () -> Unit,
    onClick: (Double, Double) -> Unit,
    onScroll: (Double, Double, Double, Double) -> Unit,
) {
    if (ui.isLoading) {
        CircularProgressIndicator()
        return
    }
    val bmp = ui.frameBitmap
    if (bmp == null) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(10.dp),
            modifier = Modifier.padding(24.dp),
        ) {
            Icon(
                imageVector = Icons.Default.DesktopWindows,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.primary,
                modifier = Modifier.size(36.dp),
            )
            Text(
                text = if (ui.browserAvailable) "Sandboxed Virtual Browser" else "No Chromium Browser Found",
                style = MaterialTheme.typography.titleSmall,
                color = Color.White,
            )
            Text(
                text = "Isolated headless browser. Never touches your real desktop, cookies, or input devices.",
                style = MaterialTheme.typography.bodySmall,
                color = Color.LightGray,
            )
            if (ui.browserAvailable) {
                Button(onClick = onLaunch) { Text("Launch Sandboxed Browser") }
            }
        }
        return
    }

    var boxSize by remember { mutableStateOf(IntSize(1, 1)) }
    val ratio = (ui.frameWidth.toFloat() / ui.frameHeight.coerceAtLeast(1).toFloat()).coerceIn(0.5f, 2.5f)
    val canInteract = ui.activeSummary?.controlMode == "human_control"

    Box(
        modifier = Modifier
            .fillMaxWidth()
            .aspectRatio(ratio)
            .onSizeChanged { boxSize = it }
            .pointerInput(canInteract, ui.frameWidth, ui.frameHeight, boxSize) {
                if (!canInteract) return@pointerInput
                detectTapGestures { offset ->
                    val (vx, vy) = VirtualDisplayMath.mapTouchToViewport(
                        offset.x,
                        offset.y,
                        boxSize.width.toFloat(),
                        boxSize.height.toFloat(),
                        ui.frameWidth,
                        ui.frameHeight,
                    )
                    onClick(vx, vy)
                }
            }
            .pointerInput(canInteract, ui.frameWidth, ui.frameHeight, boxSize) {
                if (!canInteract) return@pointerInput
                detectDragGestures { change, dragAmount ->
                    change.consume()
                    val (vx, vy) = VirtualDisplayMath.mapTouchToViewport(
                        change.position.x,
                        change.position.y,
                        boxSize.width.toFloat(),
                        boxSize.height.toFloat(),
                        ui.frameWidth,
                        ui.frameHeight,
                    )
                    onScroll(vx, vy, (-dragAmount.x * 2.0), (-dragAmount.y * 2.0))
                }
            },
    ) {
        Image(
            bitmap = bmp,
            contentDescription = "Live sandboxed virtual browser viewport",
            contentScale = ContentScale.FillBounds,
            modifier = Modifier.fillMaxSize(),
        )
        ui.reticle?.let { reticle ->
            Canvas(modifier = Modifier.fillMaxSize()) {
                val rx = ((reticle.x / ui.frameWidth.coerceAtLeast(1)) * size.width).toFloat()
                val ry = ((reticle.y / ui.frameHeight.coerceAtLeast(1)) * size.height).toFloat()
                drawCircle(
                    color = Color(0x55F97316),
                    radius = 22f,
                    center = Offset(rx, ry),
                )
                drawCircle(
                    color = Color(0xFFF97316),
                    radius = 16f,
                    center = Offset(rx, ry),
                    style = Stroke(width = 4f),
                )
            }
        }
    }
}

@Composable
private fun VirtualDisplayQuickInputBar(
    text: String,
    onTextChange: (String) -> Unit,
    onSendText: () -> Unit,
    onKey: (String) -> Unit,
) {
    Surface(
        tonalElevation = 2.dp,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            OutlinedTextField(
                value = text,
                onValueChange = onTextChange,
                singleLine = true,
                placeholder = { Text("Type into focused field…", style = MaterialTheme.typography.bodySmall) },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                keyboardActions = KeyboardActions(onSend = { onSendText() }),
                modifier = Modifier.weight(1f),
            )
            FilledTonalButton(onClick = onSendText) { Text("Type", style = MaterialTheme.typography.labelSmall) }
            IconButton(onClick = { onKey("Enter") }) {
                Icon(Icons.AutoMirrored.Filled.KeyboardReturn, contentDescription = "Enter", modifier = Modifier.size(18.dp))
            }
            IconButton(onClick = { onKey("Backspace") }) {
                Icon(Icons.AutoMirrored.Filled.Backspace, contentDescription = "Backspace", modifier = Modifier.size(18.dp))
            }
        }
    }
}
