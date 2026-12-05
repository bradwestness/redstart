package cc.westness.redstart

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.OpenInNew
import androidx.compose.material.icons.filled.Compress
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.snapshots.SnapshotStateMap
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import org.json.JSONObject
import uniffi.redstart_core.ElicitationFieldInfo

private const val MAX_ELICIT_URL_LEN = 2048

private fun isForbiddenElicitUrlChar(ch: Char): Boolean {
    val cp = ch.code
    return cp <= 0x20 ||
        cp == 0x7F ||
        cp in 0x80..0x9F ||
        cp in 0x202A..0x202E ||
        cp in 0x2066..0x2069 ||
        ch == '\\'
}

internal fun isSafeElicitationUri(raw: String?): Boolean {
    if (raw.isNullOrBlank()) return false
    val trimmed = raw.trim()
    if (trimmed.length > MAX_ELICIT_URL_LEN || trimmed.any(::isForbiddenElicitUrlChar)) return false
    val afterScheme = when {
        trimmed.startsWith("https://") -> trimmed.removePrefix("https://")
        trimmed.startsWith("http://") -> trimmed.removePrefix("http://")
        else -> return false
    }
    val authority = afterScheme.substringBefore('/').substringBefore('?').substringBefore('#')
    if (authority.isEmpty() || '@' in authority) return false
    val uri = runCatching { Uri.parse(trimmed) }.getOrNull() ?: return false
    val scheme = uri.scheme?.lowercase()
    return (scheme == "https" || scheme == "http") &&
        !uri.host.isNullOrBlank() &&
        uri.userInfo == null &&
        uri.authority?.contains('@') != true
}

internal fun isValidElicitationField(
    field: ElicitationFieldInfo,
    textValue: String?,
    selectedMulti: Set<String>?,
): Boolean {
    val raw = textValue?.trim().orEmpty()
    return when (field.fieldType) {
        "boolean" -> true
        "multi_enum" -> !field.required || !selectedMulti.isNullOrEmpty()
        "integer" -> if (raw.isEmpty()) !field.required else raw.toLongOrNull() != null
        "number" -> if (raw.isEmpty()) !field.required else raw.toDoubleOrNull()?.isFinite() == true
        else -> !field.required || raw.isNotEmpty()
    }
}

internal fun buildElicitationContentJson(
    fields: List<ElicitationFieldInfo>,
    textValues: Map<String, String>,
    boolValues: Map<String, Boolean>,
    multiValues: Map<String, Set<String>>,
): String {
    val obj = JSONObject()
    fields.forEach { putElicitationField(obj, it, textValues, boolValues, multiValues) }
    return obj.toString()
}

private fun putElicitationField(
    obj: JSONObject,
    field: ElicitationFieldInfo,
    textValues: Map<String, String>,
    boolValues: Map<String, Boolean>,
    multiValues: Map<String, Set<String>>,
) {
    when (field.fieldType) {
        "boolean" -> obj.put(field.name, boolValues[field.name] ?: field.defaultValue.equals("true", ignoreCase = true))
        "multi_enum" -> {
            val selected = multiValues[field.name].orEmpty()
            if (selected.isNotEmpty() || field.required) {
                obj.put(field.name, JSONArray(selected.toList()))
            }
        }
        "integer" -> textValues[field.name]?.trim()?.toLongOrNull()?.let { obj.put(field.name, it) }
        "number" -> textValues[field.name]?.trim()?.toDoubleOrNull()?.takeIf { it.isFinite() }?.let { obj.put(field.name, it) }
        else -> textValues[field.name]?.trim()?.takeIf { it.isNotEmpty() }?.let { obj.put(field.name, it) }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ElicitationRequestCard(
    item: TimelineItem.Elicitation,
    onRespond: (requestIdJson: String, action: String, contentJson: String?) -> Unit,
) {
    val context = LocalContext.current
    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.55f)),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                text = if (item.mode == "url") "External Auth / Link" else "Input Requested",
                style = MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold),
                color = MaterialTheme.colorScheme.primary,
            )
            Text(text = item.message, style = MaterialTheme.typography.bodyMedium)
            if (item.resolvedLabel != null) {
                Text(
                    text = item.resolvedLabel,
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            } else if (item.mode == "url") {
                ElicitationUrlBody(
                    url = item.url,
                    onOpenUrl = { safeUrl ->
                        runCatching {
                            val intent = Intent(Intent.ACTION_VIEW, Uri.parse(safeUrl))
                                .addCategory(Intent.CATEGORY_BROWSABLE)
                            context.startActivity(intent)
                        }
                    },
                    onAction = { act -> onRespond(item.requestIdJson, act, null) },
                )
            } else {
                ElicitationFormBody(
                    item = item,
                    onRespond = onRespond,
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ElicitationUrlBody(
    url: String?,
    onOpenUrl: (String) -> Unit,
    onAction: (String) -> Unit,
) {
    if (isSafeElicitationUri(url)) {
        val safeUrl = url!!.trim()
        val host = runCatching { Uri.parse(safeUrl).host }.getOrNull().orEmpty().ifBlank { safeUrl }
        OutlinedButton(onClick = { onOpenUrl(safeUrl) }) {
            Icon(
                imageVector = Icons.AutoMirrored.Filled.OpenInNew,
                contentDescription = null,
                modifier = Modifier.size(16.dp),
            )
            Text(text = "Open $host", modifier = Modifier.padding(start = 6.dp))
        }
    }
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Button(onClick = { onAction("accept") }) { Text("Continue") }
        OutlinedButton(onClick = { onAction("decline") }) { Text("Decline") }
        OutlinedButton(onClick = { onAction("cancel") }) { Text("Cancel") }
    }
}

private val stringMapSaver = listSaver<SnapshotStateMap<String, String>, String>(
    save = { map -> map.entries.flatMap { listOf(it.key, it.value) } },
    restore = { flat ->
        mutableStateMapOf<String, String>().apply {
            for (i in flat.indices step 2) if (i + 1 < flat.size) put(flat[i], flat[i + 1])
        }
    },
)

private val boolMapSaver = listSaver<SnapshotStateMap<String, Boolean>, Any>(
    save = { map -> map.entries.flatMap { listOf(it.key, it.value) } },
    restore = { flat ->
        mutableStateMapOf<String, Boolean>().apply {
            for (i in flat.indices step 2) {
                val k = flat[i] as? String
                val v = flat.getOrNull(i + 1) as? Boolean
                if (k != null && v != null) put(k, v)
            }
        }
    },
)

private val multiMapSaver = listSaver<SnapshotStateMap<String, Set<String>>, Any>(
    save = { map -> map.entries.flatMap { listOf(it.key, ArrayList(it.value)) } },
    restore = { flat ->
        mutableStateMapOf<String, Set<String>>().apply {
            for (i in flat.indices step 2) {
                val k = flat[i] as? String
                val v = (flat.getOrNull(i + 1) as? List<*>)?.filterIsInstance<String>()?.toSet()
                if (k != null && v != null) put(k, v)
            }
        }
    },
)

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ElicitationFormBody(
    item: TimelineItem.Elicitation,
    onRespond: (requestIdJson: String, action: String, contentJson: String?) -> Unit,
) {
    val textValues = rememberSaveable(item.id, saver = stringMapSaver) {
        mutableStateMapOf<String, String>().apply {
            item.fields.forEach { f ->
                val def = f.defaultValue?.takeIf { it.isNotBlank() }
                val initial = def ?: if (f.fieldType == "enum" && f.required) {
                    f.options.firstOrNull()?.value.orEmpty()
                } else {
                    ""
                }
                put(f.name, initial)
            }
        }
    }
    val boolValues = rememberSaveable(item.id, saver = boolMapSaver) {
        mutableStateMapOf<String, Boolean>().apply {
            item.fields.filter { it.fieldType == "boolean" }.forEach { f ->
                put(f.name, f.defaultValue.equals("true", ignoreCase = true))
            }
        }
    }
    val multiValues = rememberSaveable(item.id, saver = multiMapSaver) {
        mutableStateMapOf<String, Set<String>>()
    }

    item.fields.forEach { field ->
        val raw = textValues[field.name].orEmpty()
        val showError = raw.isNotBlank() && !isValidElicitationField(field, raw, multiValues[field.name])
        ElicitationFieldInput(
            field = field,
            textValue = raw,
            isError = showError,
            onTextChange = { textValues[field.name] = it },
            boolValue = boolValues[field.name] ?: false,
            onBoolChange = { boolValues[field.name] = it },
            selectedMulti = multiValues[field.name].orEmpty(),
            onToggleMulti = { value ->
                val cur = multiValues[field.name].orEmpty()
                multiValues[field.name] = if (value in cur) cur - value else cur + value
            },
        )
    }

    val hasInvalidField = item.fields.any { f ->
        !isValidElicitationField(f, textValues[f.name], multiValues[f.name])
    }

    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Button(
            enabled = !hasInvalidField,
            onClick = {
                val json = buildElicitationContentJson(item.fields, textValues, boolValues, multiValues)
                onRespond(item.requestIdJson, "accept", json)
            },
        ) { Text("Submit") }
        OutlinedButton(onClick = { onRespond(item.requestIdJson, "decline", null) }) { Text("Decline") }
        OutlinedButton(onClick = { onRespond(item.requestIdJson, "cancel", null) }) { Text("Cancel") }
    }
}

@Suppress("LongParameterList")
@Composable
private fun ElicitationFieldInput(
    field: ElicitationFieldInfo,
    textValue: String,
    isError: Boolean,
    onTextChange: (String) -> Unit,
    boolValue: Boolean,
    onBoolChange: (Boolean) -> Unit,
    selectedMulti: Set<String>,
    onToggleMulti: (String) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        val label = if (field.required) "${field.title} *" else field.title
        Text(text = label, style = MaterialTheme.typography.labelLarge)
        val fieldDesc = field.description
        if (!fieldDesc.isNullOrBlank()) {
            Text(
                text = fieldDesc,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        when (field.fieldType) {
            "boolean" -> Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Switch(checked = boolValue, onCheckedChange = onBoolChange)
                Text(if (boolValue) "Enabled" else "Disabled", style = MaterialTheme.typography.bodySmall)
            }
            "enum" -> Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                field.options.forEach { opt ->
                    val selected = textValue == opt.value
                    Surface(
                        shape = RoundedCornerShape(10.dp),
                        border = BorderStroke(
                            1.dp,
                            if (selected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant,
                        ),
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { onTextChange(opt.value) },
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            RadioButton(selected = selected, onClick = { onTextChange(opt.value) })
                            Column {
                                Text(opt.label, style = MaterialTheme.typography.bodyMedium)
                                val optDesc = opt.description
                                if (!optDesc.isNullOrBlank()) {
                                    Text(
                                        optDesc,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            }
                        }
                    }
                }
            }
            "multi_enum" -> Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                field.options.forEach { opt ->
                    val checked = opt.value in selectedMulti
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { onToggleMulti(opt.value) }
                            .padding(vertical = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Checkbox(checked = checked, onCheckedChange = { onToggleMulti(opt.value) })
                        Text(opt.label, style = MaterialTheme.typography.bodyMedium)
                    }
                }
            }
            else -> OutlinedTextField(
                value = textValue,
                onValueChange = onTextChange,
                isError = isError,
                singleLine = true,
                keyboardOptions = KeyboardOptions(
                    keyboardType = when (field.fieldType) {
                        "integer" -> KeyboardType.Number
                        "number" -> KeyboardType.Decimal
                        else -> KeyboardType.Text
                    },
                ),
                modifier = Modifier.fillMaxWidth(),
            )
        }
    }
}

@Composable
fun SystemDividerRow(label: String) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        HorizontalDivider(modifier = Modifier.weight(1f), color = MaterialTheme.colorScheme.outlineVariant)
        Icon(
            imageVector = Icons.Default.Compress,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(14.dp),
        )
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        HorizontalDivider(modifier = Modifier.weight(1f), color = MaterialTheme.colorScheme.outlineVariant)
    }
}
