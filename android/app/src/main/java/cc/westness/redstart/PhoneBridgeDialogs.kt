package cc.westness.redstart

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.PersistableBundle
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import org.json.JSONObject

data class PendingPhoneClipboard(
    val text: String,
    val label: String,
    val sensitive: Boolean,
    val sessionId: String? = null,
)

data class PendingPhoneFile(
    val cwd: String,
    val path: String,
    val filename: String,
    val sizeBytes: Long,
    val label: String,
    val sessionId: String? = null,
)

sealed class PhoneBridgeEvent {
    data class OpenUrl(val url: String, val sessionId: String? = null) : PhoneBridgeEvent()
    data class Speak(val text: String, val interrupt: Boolean, val sessionId: String? = null) : PhoneBridgeEvent()
    data class CopyClipboard(val clip: PendingPhoneClipboard) : PhoneBridgeEvent()
    data class ReceiveFile(val file: PendingPhoneFile) : PhoneBridgeEvent()
    data class HumanOpRequested(val op: PendingHumanOpUi) : PhoneBridgeEvent()
    data class HumanOpResolved(val id: String) : PhoneBridgeEvent()
    data class McpReconnectNeeded(val req: PendingMcpReconnectUi) : PhoneBridgeEvent()
    data class SuggestTerminalCommand(val suggestion: PendingSuggestedTerminalCommand) : PhoneBridgeEvent()
}

private const val MAX_PREVIEW_CHARS = 320


fun parsePhoneBridgeEvent(params: JSONObject): PhoneBridgeEvent? {
    val sid = params.optString("sessionId").trim().ifBlank { null }
    return when (params.optString("action")) {
        "open_url" -> {
            val url = params.optString("url").trim()
            if (url.startsWith("http://") || url.startsWith("https://")) PhoneBridgeEvent.OpenUrl(url, sid) else null
        }
        "speak" -> {
            val text = params.optString("text").trim()
            if (text.isNotEmpty()) {
                PhoneBridgeEvent.Speak(text = text, interrupt = params.optBoolean("interrupt", false), sessionId = sid)
            } else {
                null
            }
        }
        "copy_clipboard" -> {
            val text = params.optString("text")
            if (text.isNotEmpty()) {
                val label = params.optString("label").trim().ifBlank { "Snippet from workstation" }
                PhoneBridgeEvent.CopyClipboard(
                    PendingPhoneClipboard(
                        text = text,
                        label = label,
                        sensitive = params.optBoolean("sensitive", false),
                        sessionId = sid,
                    ),
                )
            } else {
                null
            }
        }
        "receive_file" -> {
            val cwd = params.optString("cwd").trim()
            val path = params.optString("path").trim()
            if (cwd.isNotEmpty() && path.isNotEmpty()) {
                val filename = params.optString("filename").trim()
                    .ifBlank { path.substringAfterLast('/').ifBlank { "download.bin" } }
                val label = params.optString("label").trim().ifBlank { filename }
                PhoneBridgeEvent.ReceiveFile(
                    PendingPhoneFile(
                        cwd = cwd,
                        path = path,
                        filename = filename,
                        sizeBytes = params.optLong("sizeBytes", 0L).coerceAtLeast(0L),
                        label = label,
                        sessionId = sid,
                    ),
                )
            } else {
                null
            }
        }
        "request_phone_input", "homelab_op_approval" -> parsePendingHumanOp(params)?.let {
            PhoneBridgeEvent.HumanOpRequested(it)
        }
        "human_op_resolved" -> params.optString("id").trim().takeIf { it.isNotEmpty() }?.let {
            PhoneBridgeEvent.HumanOpResolved(it)
        }
        "mcp_reconnect_needed" -> parseMcpReconnectEvent(params)?.let {
            PhoneBridgeEvent.McpReconnectNeeded(it)
        }
        else -> null
    }
}

internal fun shouldHandlePhoneBridgeSession(current: RedstartUiState, targetSessionId: String?): Boolean {
    val target = targetSessionId?.trim().orEmpty()
    val active = current.sessionId?.trim().orEmpty()
    return target.isEmpty() || active.isEmpty() || target == active
}

fun applyPhoneBridgeEventToState(current: RedstartUiState, ev: PhoneBridgeEvent): RedstartUiState = when (ev) {
    is PhoneBridgeEvent.OpenUrl ->
        if (!shouldHandlePhoneBridgeSession(current, ev.sessionId)) current
        else current.copy(pendingPhoneUrl = ev.url, hapticEventSeq = current.hapticEventSeq + 1)
    is PhoneBridgeEvent.Speak ->
        if (!shouldHandlePhoneBridgeSession(current, ev.sessionId)) current else current.withBanner(ev.text)
    is PhoneBridgeEvent.CopyClipboard ->
        if (!shouldHandlePhoneBridgeSession(current, ev.clip.sessionId)) current
        else current.copy(pendingPhoneClipboard = ev.clip, hapticEventSeq = current.hapticEventSeq + 1)
    is PhoneBridgeEvent.ReceiveFile -> applyReceiveFilePhoneEvent(current, ev.file)
    is PhoneBridgeEvent.HumanOpRequested -> {
        if (ev.op.id in current.resolvedHumanOpIds || current.pendingHumanOps.any { it.id == ev.op.id }) {
            current
        } else {
            current.copy(
                pendingHumanOps = current.pendingHumanOps + ev.op,
                hapticEventSeq = current.hapticEventSeq + 1,
            )
        }
    }
    is PhoneBridgeEvent.HumanOpResolved -> dismissPendingHumanOpInState(current, ev.id)
    is PhoneBridgeEvent.McpReconnectNeeded -> current.copy(
        pendingMcpReconnect = ev.req,
        hapticEventSeq = current.hapticEventSeq + 1,
    )
    is PhoneBridgeEvent.SuggestTerminalCommand ->
        if (!shouldHandlePhoneBridgeSession(current, ev.suggestion.sessionId)) current
        else current.copy(
            pendingSuggestedCommand = ev.suggestion,
            hapticEventSeq = current.hapticEventSeq + 1,
        )
}

internal fun resolveInlineSharedMediaForState(current: RedstartUiState, file: PendingPhoneFile): TimelineItem.SharedMedia? {
    if (current.sessionId.isNullOrBlank() || !shouldHandlePhoneBridgeSession(current, file.sessionId)) return null
    val mediaTarget = resolveWorkspaceMediaFile(file.path, file.cwd) ?: return null
    val curCwd = normalizeMediaCwdKey(current.cwd)
    if (curCwd.isNotEmpty() && normalizeMediaCwdKey(mediaTarget.fetchCwd) != curCwd) return null
    return TimelineItem.SharedMedia(
        id = "media:${mediaTarget.fetchCwd}:${mediaTarget.fetchPath}:${current.items.size}",
        cwd = mediaTarget.fetchCwd,
        path = mediaTarget.fetchPath,
        filename = file.filename,
        label = file.label,
    )
}

private fun applyReceiveFilePhoneEvent(current: RedstartUiState, file: PendingPhoneFile): RedstartUiState {
    if (!shouldHandlePhoneBridgeSession(current, file.sessionId)) return current
    val item = resolveInlineSharedMediaForState(current, file)
        ?: return current.copy(pendingPhoneFile = file, hapticEventSeq = current.hapticEventSeq + 1)
    if (hasSharedOrEmbeddedMedia(current.items, item.cwd, item.path, current.cwd)) return current
    return current.copy(items = current.items + item, hapticEventSeq = current.hapticEventSeq + 1)
}

internal fun hasSharedOrEmbeddedMedia(
    items: List<TimelineItem>,
    cwd: String,
    path: String,
    sessionCwd: String = cwd,
): Boolean {
    val wantCwd = normalizeMediaCwdKey(cwd)
    val normPath = normalizePosixPath(path).trimStart('/')
    return items.any { item ->
        when (item) {
            is TimelineItem.SharedMedia ->
                normalizeMediaCwdKey(item.cwd) == wantCwd && normalizePosixPath(item.path).trimStart('/') == normPath
            is TimelineItem.Chat ->
                item.sender == "Agent" && markdownBodyEmbedsWorkspaceMedia(item.body, cwd, normPath, sessionCwd)
            else -> false
        }
    }
}

fun copySnippetToClipboard(context: Context, clip: PendingPhoneClipboard) {
    val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
    val data = ClipData.newPlainText(clip.label, clip.text)
    if (clip.sensitive && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        data.description.extras = PersistableBundle().apply {
            putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true)
        }
    }
    cm.setPrimaryClip(data)
}

@Composable
fun PhoneBridgeActionDialogs(
    state: RedstartUiState,
    vm: RedstartViewModel,
    onOpenPrivateShell: (String?, PendingSuggestedTerminalCommand?) -> Unit = { _, _ -> },
) {
    val context = LocalContext.current

    state.pendingPhoneUrl?.let { remoteUrl ->
        AlertDialog(
            onDismissRequest = vm::consumePhoneUrl,
            title = { Text("Open Link from Workstation?") },
            text = {
                Text(
                    text = remoteUrl,
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        vm.consumePhoneUrl()
                        runCatching {
                            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(remoteUrl)))
                        }
                    },
                ) { Text("Open") }
            },
            dismissButton = { TextButton(onClick = vm::consumePhoneUrl) { Text("Dismiss") } },
        )
    }

    state.pendingPhoneClipboard?.let { clip ->
        val preview = if (clip.sensitive) {
            "•••••••••••• (sensitive — hidden from clipboard preview)"
        } else {
            clip.text.take(MAX_PREVIEW_CHARS) + if (clip.text.length > MAX_PREVIEW_CHARS) "…" else ""
        }
        AlertDialog(
            onDismissRequest = vm::consumePhoneClipboard,
            title = { Text(clip.label) },
            text = {
                Text(
                    text = preview,
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        copySnippetToClipboard(context, clip)
                        vm.consumePhoneClipboard()
                        vm.showBannerNotice("Copied to clipboard")
                    },
                ) { Text("Copy") }
            },
            dismissButton = { TextButton(onClick = vm::consumePhoneClipboard) { Text("Dismiss") } },
        )
    }

    state.pendingPhoneFile?.let { file ->
        AlertDialog(
            onDismissRequest = vm::consumePhoneFile,
            title = { Text("Save File from Workstation?") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(file.label, style = MaterialTheme.typography.bodyMedium)
                    Text(
                        text = "${file.filename} · ${formatDownloadSize(file.sizeBytes)}",
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    )
                }
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        vm.consumePhoneFile()
                        WorkspaceDownloadCoordinator.enqueue(vm, file.path, file.cwd)
                    },
                ) { Text("Save to Downloads") }
            },
            dismissButton = { TextButton(onClick = vm::consumePhoneFile) { Text("Dismiss") } },
        )
    }

    state.pendingSuggestedCommand?.let { suggestion ->
        AlertDialog(
            onDismissRequest = vm::consumeSuggestedCommand,
            title = { Text("Private Shell Command") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(
                        text = suggestion.reason ?: "Review and confirm in Private Shell (never auto-executed):",
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    Text(
                        text = suggestion.command,
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    )
                }
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        vm.consumeSuggestedCommand()
                        onOpenPrivateShell(suggestion.cwd, suggestion)
                    },
                ) { Text("Review in Private Shell") }
            },
            dismissButton = { TextButton(onClick = vm::consumeSuggestedCommand) { Text("Dismiss") } },
        )
    }
}

@Composable
internal fun RedstartAlertDialogs(
    state: RedstartUiState,
    vm: RedstartViewModel,
    pendingChatDownloadPath: String?,
    onDismissChatDownload: () -> Unit,
    onConfirmChatDownload: (String) -> Unit,
    onOpenPrivateShell: (String?, PendingSuggestedTerminalCommand?) -> Unit = { _, _ -> },
) {
    state.errorDialogMessage?.let { errorText ->
        ConnectionErrorAlertDialog(state = state, errorText = errorText, vm = vm)
    }
    PhoneBridgeActionDialogs(state = state, vm = vm, onOpenPrivateShell = onOpenPrivateShell)
    FleetOpsActionDialog(state = state, vm = vm)
    state.pendingPairingConfirmation?.let { req ->
        PairingConfirmationAlertDialog(req = req, vm = vm)
    }
    pendingChatDownloadPath?.let { targetPath ->
        ChatDownloadAlertDialog(
            targetPath = targetPath,
            onDismiss = onDismissChatDownload,
            onConfirm = onConfirmChatDownload,
        )
    }
    state.pendingTriggerConfirmation?.let { trigger ->
        TriggerConfirmationAlertDialog(trigger = trigger, vm = vm)
    }
}

@Composable
private fun ConnectionErrorAlertDialog(
    state: RedstartUiState,
    errorText: String,
    vm: RedstartViewModel,
) {
    val context = LocalContext.current
    val showTailscaleHint = !state.isVpnActive &&
        (TailscaleDetector.isTailscaleUrl(state.url) || TailscaleDetector.isLikelyUnreachableError(errorText))
    AlertDialog(
        onDismissRequest = vm::dismissErrorDialog,
        title = { Text("Connection Error") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (showTailscaleHint) {
                    Text(
                        text = "Tailscale VPN appears disconnected. Connect to Tailscale first, then retry.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
                SelectionContainer {
                    Text(errorText, style = MaterialTheme.typography.bodySmall)
                }
            }
        },
        confirmButton = {
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                if (!state.isVpnActive) {
                    TextButton(
                        onClick = {
                            vm.dismissErrorDialog()
                            TailscaleVpnMonitor.openTailscaleOrVpnSettings(context)
                        },
                    ) { Text("Open Tailscale") }
                }
                TextButton(
                    onClick = {
                        vm.dismissErrorDialog()
                        if (state.url.isNotBlank()) {
                            vm.connect(state.url, state.cwd, preferredSessionId = state.sessionId)
                        }
                    },
                ) { Text("Retry") }
            }
        },
        dismissButton = { TextButton(onClick = vm::dismissErrorDialog) { Text("Dismiss") } },
    )
}

@Composable
private fun PairingConfirmationAlertDialog(
    req: PairingConfirmationRequest,
    vm: RedstartViewModel,
) {
    AlertDialog(
        onDismissRequest = vm::dismissPendingPairing,
        title = { Text("Connect to Server?") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text("Host: ${req.name}", style = MaterialTheme.typography.bodySmall)
                Text(
                    text = req.url,
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                )
                Text("Workspace: ${req.cwd}", style = MaterialTheme.typography.bodySmall)
            }
        },
        confirmButton = { TextButton(onClick = vm::confirmPendingPairing) { Text("Connect") } },
        dismissButton = { TextButton(onClick = vm::dismissPendingPairing) { Text("Cancel") } },
    )
}

@Composable
private fun ChatDownloadAlertDialog(
    targetPath: String,
    onDismiss: () -> Unit,
    onConfirm: (String) -> Unit,
) {
    val fileName = targetPath.substringAfterLast('/').substringAfterLast('\\').ifBlank { targetPath }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Download $fileName?") },
        text = {
            Text(
                text = targetPath,
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
            )
        },
        confirmButton = {
            TextButton(
                onClick = {
                    onDismiss()
                    onConfirm(targetPath)
                },
            ) { Text("Download") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

@Composable
private fun TriggerConfirmationAlertDialog(
    trigger: RedstartTriggerPayload,
    vm: RedstartViewModel,
) {
    AlertDialog(
        onDismissRequest = vm::dismissPendingTrigger,
        title = { Text(if (trigger.autoSend) "Run Trigger Prompt?" else "Apply Trigger?") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                trigger.agent?.let { Text("Agent: $it", style = MaterialTheme.typography.bodySmall) }
                trigger.cwd?.let { Text("Workspace: $it", style = MaterialTheme.typography.bodySmall) }
                trigger.prompt?.let {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(max = 240.dp)
                            .verticalScroll(rememberScrollState()),
                    ) {
                        Text(
                            text = it,
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        )
                    }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = vm::confirmPendingTrigger) {
                Text(if (trigger.autoSend) "Send" else "Apply")
            }
        },
        dismissButton = { TextButton(onClick = vm::dismissPendingTrigger) { Text("Cancel") } },
    )
}
