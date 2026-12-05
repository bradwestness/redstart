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
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import org.json.JSONObject

data class PendingPhoneClipboard(
    val text: String,
    val label: String,
    val sensitive: Boolean,
)

data class PendingPhoneFile(
    val cwd: String,
    val path: String,
    val filename: String,
    val sizeBytes: Long,
    val label: String,
)

sealed class PhoneBridgeEvent {
    data class OpenUrl(val url: String) : PhoneBridgeEvent()
    data class Speak(val text: String, val interrupt: Boolean) : PhoneBridgeEvent()
    data class CopyClipboard(val clip: PendingPhoneClipboard) : PhoneBridgeEvent()
    data class ReceiveFile(val file: PendingPhoneFile) : PhoneBridgeEvent()
}

private const val MAX_PREVIEW_CHARS = 320

fun parsePhoneBridgeEvent(params: JSONObject): PhoneBridgeEvent? = when (params.optString("action")) {
    "open_url" -> {
        val url = params.optString("url").trim()
        if (url.startsWith("http://") || url.startsWith("https://")) PhoneBridgeEvent.OpenUrl(url) else null
    }
    "speak" -> {
        val text = params.optString("text").trim()
        if (text.isNotEmpty()) {
            PhoneBridgeEvent.Speak(text = text, interrupt = params.optBoolean("interrupt", false))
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
                ),
            )
        } else {
            null
        }
    }
    else -> null
}

fun applyPhoneBridgeEventToState(current: RedstartUiState, ev: PhoneBridgeEvent): RedstartUiState = when (ev) {
    is PhoneBridgeEvent.OpenUrl -> current.copy(pendingPhoneUrl = ev.url, hapticEventSeq = current.hapticEventSeq + 1)
    is PhoneBridgeEvent.Speak -> current.copy(bannerMessage = ev.text, bannerSessionId = null)
    is PhoneBridgeEvent.CopyClipboard -> current.copy(pendingPhoneClipboard = ev.clip, hapticEventSeq = current.hapticEventSeq + 1)
    is PhoneBridgeEvent.ReceiveFile -> current.copy(pendingPhoneFile = ev.file, hapticEventSeq = current.hapticEventSeq + 1)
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
}
