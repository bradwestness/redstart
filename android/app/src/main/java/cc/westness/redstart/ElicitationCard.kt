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
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import org.json.JSONObject
import uniffi.redstart_core.ElicitationFieldInfo

internal fun isSafeElicitationUri(raw: String?): Boolean {
    if (raw.isNullOrBlank()) return false
    val uri = runCatching { Uri.parse(raw.trim()) }.getOrNull() ?: return false
    val scheme = uri.scheme?.lowercase()
    return (scheme == "https" || scheme == "http") && !uri.host.isNullOrBlank()
}

internal fun buildElicitationContentJson(
    fields: List<ElicitationFieldInfo>,
    textValues: Map<String, String>,
    boolValues: Map<String, Boolean>,
    multiValues: Map<String, Set<String>>,
): String {
    val obj = JSONObject()
    for (field in fields) {
        when (field.fieldType) {
            "boolean" -> obj.put(field.name, boolValues[field.name] ?: (field.defaultValue == "true"))
            "multi_enum" -> {
                val arr = JSONArray()
                multiValues[field.name].orEmpty().forEach { arr.put(it) }
                obj.put(field.name, arr)
            }
            "integer" -> {
                val parsed = textValues[field.name]?.trim()?.toLongOrNull()
                if (parsed != null) obj.put(field.name, parsed)
            }
            "number" -> {
                val parsed = textValues[field.name]?.trim()?.toDoubleOrNull()
                if (parsed != null) obj.put(field.name, parsed)
            }
            else -> {
                val raw = textValues[field.name]?.trim().orEmpty()
                if (raw.isNotEmpty()) obj.put(field.name, raw)
            }
        }
    }
    return obj.toString()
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

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ElicitationFormBody(
    item: TimelineItem.Elicitation,
    onRespond: (requestIdJson: String, action: String, contentJson: String?) -> Unit,
) {
    val textValues = remember(item.id) {
        mutableStateMapOf<String, String>().apply {
            item.fields.forEach { f ->
                val initial = f.defaultValue
                    ?: if (f.fieldType == "enum") f.options.firstOrNull()?.value.orEmpty() else ""
                put(f.name, initial)
            }
        }
    }
    val boolValues = remember(item.id) {
        mutableStateMapOf<String, Boolean>().apply {
            item.fields.filter { it.fieldType == "boolean" }.forEach { f ->
                put(f.name, f.defaultValue.equals("true", ignoreCase = true))
            }
        }
    }
    val multiValues = remember(item.id) { mutableStateMapOf<String, Set<String>>() }

    item.fields.forEach { field ->
        ElicitationFieldInput(
            field = field,
            textValue = textValues[field.name].orEmpty(),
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

    val missingRequired = item.fields.any { f ->
        f.required && when (f.fieldType) {
            "boolean" -> false
            "multi_enum" -> multiValues[f.name].isNullOrEmpty()
            else -> textValues[f.name].isNullOrBlank()
        }
    }

    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Button(
            enabled = !missingRequired,
            onClick = {
                val json = buildElicitationContentJson(item.fields, textValues, boolValues, multiValues)
                onRespond(item.requestIdJson, "accept", json)
            },
        ) { Text("Submit") }
        OutlinedButton(onClick = { onRespond(item.requestIdJson, "decline", null) }) { Text("Decline") }
        OutlinedButton(onClick = { onRespond(item.requestIdJson, "cancel", null) }) { Text("Cancel") }
    }
}

@Composable
private fun ElicitationFieldInput(
    field: ElicitationFieldInfo,
    textValue: String,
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
