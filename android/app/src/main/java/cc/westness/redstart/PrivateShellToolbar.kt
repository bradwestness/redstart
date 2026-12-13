package cc.westness.redstart

import android.content.ClipboardManager
import android.content.Context
import android.graphics.Color as AndroidColor
import android.os.Build
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView

private data class ExtraKeySpec(
    val label: String,
    val bytes: ByteArray,
)

private val EXTRA_KEYS: List<ExtraKeySpec> = listOf(
    ExtraKeySpec("Esc", byteArrayOf(0x1B)),
    ExtraKeySpec("Tab", byteArrayOf(0x09)),
    ExtraKeySpec("↑", byteArrayOf(0x1B, '['.code.toByte(), 'A'.code.toByte())),
    ExtraKeySpec("↓", byteArrayOf(0x1B, '['.code.toByte(), 'B'.code.toByte())),
    ExtraKeySpec("←", byteArrayOf(0x1B, '['.code.toByte(), 'D'.code.toByte())),
    ExtraKeySpec("→", byteArrayOf(0x1B, '['.code.toByte(), 'C'.code.toByte())),
    ExtraKeySpec("|", "|".toByteArray()),
    ExtraKeySpec("/", "/".toByteArray()),
    ExtraKeySpec("-", "-".toByteArray()),
    ExtraKeySpec("~", "~".toByteArray()),
    ExtraKeySpec("Ctrl+C", byteArrayOf(0x03)),
    ExtraKeySpec("Ctrl+D", byteArrayOf(0x04)),
)

@Composable
internal fun PrivateShellExtraKeyToolbar(
    ctrlArmed: Boolean,
    onToggleCtrl: () -> Unit,
    onSendBytes: (ByteArray) -> Unit,
    onFocusKeyboard: () -> Unit,
) {
    val context = LocalContext.current
    Column(modifier = Modifier.fillMaxWidth()) {
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 8.dp, vertical = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            ExtraKeyChip(
                label = "Ctrl",
                active = ctrlArmed,
                onClick = {
                    onToggleCtrl()
                    onFocusKeyboard()
                },
            )
            for (key in EXTRA_KEYS) {
                ExtraKeyChip(
                    label = key.label,
                    active = false,
                    onClick = { onSendBytes(key.bytes) },
                )
            }
            ExtraKeyChip(
                label = "Paste",
                active = false,
                onClick = {
                    val clip = readExplicitClipboardText(context)
                    if (!clip.isNullOrEmpty()) {
                        onSendBytes(normalizeTerminalNewlines(clip).toByteArray(Charsets.UTF_8))
                    }
                },
            )
        }
    }
}

@Composable
private fun ExtraKeyChip(
    label: String,
    active: Boolean,
    onClick: () -> Unit,
) {
    val bg = if (active) {
        MaterialTheme.colorScheme.primary.copy(alpha = 0.24f)
    } else {
        MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f)
    }
    val border = if (active) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant
    val fg = if (active) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = bg,
        border = BorderStroke(1.dp, border),
        modifier = Modifier.clickable(onClick = onClick),
    ) {
        Text(
            text = label,
            fontSize = 12.sp,
            fontFamily = FontFamily.Monospace,
            fontWeight = if (active) FontWeight.Bold else FontWeight.Medium,
            color = fg,
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
        )
    }
}

/**
 * Hidden zero-learning Android `EditText` bridge so the soft keyboard emits keystrokes directly
 * into the encrypted PTY while explicitly setting `IME_FLAG_NO_PERSONALIZED_LEARNING` and
 * `TYPE_TEXT_FLAG_NO_SUGGESTIONS` (prevents IMEs from recording typed secrets or passwords).
 */
@Composable
internal fun PrivateShellImeBridge(
    onBindEditText: (EditText) -> Unit,
    onTypedText: (String) -> Unit,
    onSendRawBytes: (ByteArray) -> Unit,
) {
    val latestTyped by rememberUpdatedState(onTypedText)
    val latestRaw by rememberUpdatedState(onSendRawBytes)
    Box(
        modifier = Modifier
            .width(1.dp)
            .height(1.dp),
    ) {
        AndroidView(
            factory = { ctx ->
                buildNoLearningTerminalEditText(
                    context = ctx,
                    onTyped = { latestTyped(it) },
                    onRaw = { latestRaw(it) },
                ).also(onBindEditText)
            },
        )
    }
}

private const val SENTINEL_SPACE = " "

internal fun normalizeTerminalNewlines(text: String): String =
    text.replace("\r\n", "\r").replace("\n", "\r")

internal fun stripSentinelSpace(cur: String): String = when {
    cur.startsWith(SENTINEL_SPACE) -> cur.substring(SENTINEL_SPACE.length)
    cur.endsWith(SENTINEL_SPACE) -> cur.substring(0, cur.length - SENTINEL_SPACE.length)
    else -> cur
}

private fun buildNoLearningTerminalEditText(
    context: Context,
    onTyped: (String) -> Unit,
    onRaw: (ByteArray) -> Unit,
): EditText = EditText(context).apply {
    setBackgroundColor(AndroidColor.TRANSPARENT)
    setTextColor(AndroidColor.TRANSPARENT)
    isCursorVisible = false
    isSingleLine = true
    importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
        importantForContentCapture = View.IMPORTANT_FOR_CONTENT_CAPTURE_NO
    }
    inputType = InputType.TYPE_CLASS_TEXT or
        InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or
        InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
    imeOptions = EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING or
        EditorInfo.IME_FLAG_NO_EXTRACT_UI or
        EditorInfo.IME_ACTION_NONE
    setText(SENTINEL_SPACE)
    setSelection(SENTINEL_SPACE.length)

    var updating = false
    setOnKeyListener { _, keyCode, event ->
        if (event.action != KeyEvent.ACTION_DOWN) return@setOnKeyListener false
        when (keyCode) {
            KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> {
                onRaw(byteArrayOf('\r'.code.toByte()))
                true
            }
            KeyEvent.KEYCODE_DEL -> {
                onRaw(byteArrayOf(0x7F))
                true
            }
            KeyEvent.KEYCODE_ESCAPE -> {
                onRaw(byteArrayOf(0x1B))
                true
            }
            KeyEvent.KEYCODE_TAB -> {
                onRaw(byteArrayOf(0x09))
                true
            }
            else -> false
        }
    }
    setOnEditorActionListener { _, _, event ->
        if (event != null && event.action != KeyEvent.ACTION_DOWN) return@setOnEditorActionListener false
        onRaw(byteArrayOf('\r'.code.toByte()))
        true
    }

    addTextChangedListener(
        object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) = Unit
            override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) = Unit
            override fun afterTextChanged(s: Editable?) {
                if (updating || s == null) return
                val cur = s.toString()
                if (cur == SENTINEL_SPACE) return
                updating = true
                if (cur.isEmpty()) {
                    // Backspace deleted the sentinel space on soft keyboards that do not send KEYCODE_DEL.
                    onRaw(byteArrayOf(0x7F))
                } else {
                    val normalized = normalizeTerminalNewlines(stripSentinelSpace(cur))
                    if (normalized.isNotEmpty()) onTyped(normalized)
                }
                s.replace(0, s.length, SENTINEL_SPACE)
                setSelection(SENTINEL_SPACE.length)
                updating = false
            }
        },
    )
}


internal fun showPrivateShellKeyboard(editText: EditText?) {
    val target = editText ?: return
    target.requestFocus()
    val imm = target.context.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
    imm?.showSoftInput(target, 0)
}

private fun readExplicitClipboardText(context: Context): String? {
    val mgr = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return null
    val item = mgr.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0) ?: return null
    return item.coerceToText(context)?.toString()
}
