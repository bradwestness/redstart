package cc.westness.redstart

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.NotificationsActive
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@Composable
internal fun PushSheetHeader(hostName: String, onRefresh: () -> Unit) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text("Wake-Up Push & Speakers", style = MaterialTheme.typography.titleMedium)
            Text(
                text = hostName.ifBlank { "Active host" },
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        IconButton(onClick = onRefresh) {
            Icon(Icons.Default.Refresh, contentDescription = "Refresh push targets")
        }
    }
}

@Composable
internal fun PushStatusBanner(message: String?, isError: Boolean) {
    if (message.isNullOrBlank()) return
    Text(
        text = message,
        style = MaterialTheme.typography.bodySmall,
        color = if (isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
    )
}

@Composable
internal fun PushTargetsHeader(
    showAddForm: Boolean,
    scanningSpeakers: Boolean,
    onScanSpeakers: () -> Unit,
    onToggle: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("Host Targets", style = MaterialTheme.typography.titleSmall)
        Row(verticalAlignment = Alignment.CenterVertically) {
            TextButton(onClick = onScanSpeakers, enabled = !scanningSpeakers) {
                Text(if (scanningSpeakers) "Scanning…" else "Scan LAN")
            }
            TextButton(onClick = onToggle) {
                Icon(Icons.Default.Add, contentDescription = null, modifier = Modifier.size(16.dp))
                Text(if (showAddForm) "Hide" else "Add")
            }
        }
    }
}

@Composable
internal fun PushFgsStatusCard(
    hasActivePush: Boolean,
    keepLiveTurnStatus: Boolean,
    onKeepLiveTurnStatusChange: (Boolean) -> Unit,
) {
    Card(
        colors = CardDefaults.cardColors(
            containerColor = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
        ),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = if (hasActivePush) Icons.Default.CheckCircle else Icons.Default.NotificationsActive,
                    contentDescription = null,
                    tint = if (hasActivePush) {
                        MaterialTheme.colorScheme.primary
                    } else {
                        MaterialTheme.colorScheme.onSurfaceVariant
                    },
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = if (hasActivePush) {
                        "Wake-up push active on this host"
                    } else {
                        "Background foreground service fallback active"
                    },
                    style = MaterialTheme.typography.labelLarge,
                )
            }
            Text(
                text = if (hasActivePush) {
                    "Redstart skips the silent background foreground service outside Hands-Free Mode and wakes your phone over your self-hosted push target."
                } else {
                    "Configure a self-hosted ntfy, UnifiedPush, webhook, or LAN Google Cast speaker target to wake your phone or speak alerts aloud with zero cloud relays."
                },
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f).padding(end = 12.dp)) {
                    Text(
                        "Keep live turn status in status bar",
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    Text(
                        "Keep the ongoing foreground notification even when wake-up push is enabled.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(
                    checked = keepLiveTurnStatus,
                    onCheckedChange = onKeepLiveTurnStatusChange,
                )
            }
        }
    }
}

@Composable
internal fun UnifiedPushDistributorSection(
    distributors: List<UnifiedPushDistributorUi>,
    selectedDistributor: String?,
    registeredEndpoint: String?,
    onRegister: (String) -> Unit,
    onUnregister: () -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text("Android UnifiedPush (Zero-Relay)", style = MaterialTheme.typography.titleSmall)
        if (distributors.isEmpty()) {
            Text(
                "No UnifiedPush distributor installed on this phone. Install self-hosted ntfy (F-Droid / GitHub) or Sunup to register this device with one tap.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        } else {
            distributors.forEach { dist ->
                val isSelected = selectedDistributor == dist.packageName && registeredEndpoint != null
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f).padding(end = 8.dp)) {
                        Text(dist.label, style = MaterialTheme.typography.bodyMedium)
                        Text(
                            dist.packageName,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    if (isSelected) {
                        OutlinedButton(onClick = onUnregister) { Text("Unregister") }
                    } else {
                        Button(onClick = { onRegister(dist.packageName) }) { Text("Register") }
                    }
                }
            }
        }
    }
}

@Composable
internal fun AddPushTargetCard(
    kind: String,
    label: String,
    url: String,
    authToken: String,
    saving: Boolean,
    onKindChange: (String) -> Unit,
    onLabelChange: (String) -> Unit,
    onUrlChange: (String) -> Unit,
    onAuthTokenChange: (String) -> Unit,
    onSave: () -> Unit,
) {
    Card {
        Column(
            modifier = Modifier.fillMaxWidth().padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                listOf(
                    "ntfy" to "ntfy",
                    "webhook" to "Webhook",
                    "unifiedpush" to "UnifiedPush",
                    "cast" to "Google Cast",
                ).forEach { (id, title) ->
                    FilterChip(
                        selected = kind == id,
                        onClick = { onKindChange(id) },
                        label = { Text(title) },
                    )
                }
            }
            val isCast = kind == "cast"
            OutlinedTextField(
                value = label,
                onValueChange = onLabelChange,
                label = { Text("Label") },
                placeholder = { Text(if (isCast) "Office Nest Mini" else "Tailnet ntfy") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = url,
                onValueChange = onUrlChange,
                label = { Text("Endpoint URL") },
                placeholder = {
                    Text(
                        if (isCast) "cast://192.168.1.42:8009" else "https://ntfy.my-tailnet.ts.net/redstart",
                    )
                },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            if (!isCast) {
                @Suppress("DEPRECATION")
                OutlinedTextField(
                    value = authToken,
                    onValueChange = onAuthTokenChange,
                    label = { Text("Optional Bearer token") },
                    singleLine = true,
                    visualTransformation = PasswordVisualTransformation(),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            Spacer(Modifier.height(2.dp))
            Button(
                onClick = onSave,
                enabled = !saving && label.isNotBlank() && url.isNotBlank(),
                modifier = Modifier.align(Alignment.End),
            ) {
                Text(if (saving) "Saving…" else "Save target")
            }
        }
    }
}

@Composable
internal fun DiscoveredSpeakersSection(
    speakers: List<DiscoveredCastSpeakerUi>,
    existingUrls: Set<String>,
    onAddSpeaker: (DiscoveredCastSpeakerUi) -> Unit,
) {
    if (speakers.isEmpty()) return
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text("Discovered LAN Speakers", style = MaterialTheme.typography.titleSmall)
        speakers.forEach { sp ->
            val alreadySaved = existingUrls.contains(sp.url)
            Card {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(12.dp),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f).padding(end = 8.dp)) {
                        Text(sp.name, style = MaterialTheme.typography.labelLarge)
                        Text(
                            "${sp.model} · ${sp.url}",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    Button(
                        onClick = { onAddSpeaker(sp) },
                        enabled = !alreadySaved,
                    ) {
                        Text(if (alreadySaved) "Added" else "Add")
                    }
                }
            }
        }
    }
}

@Composable
internal fun PushEndpointRowCard(
    endpoint: PushEndpointUi,
    onTest: () -> Unit,
    onToggleEnabled: (Boolean) -> Unit,
    onDelete: () -> Unit,
) {
    Card {
        Column(
            modifier = Modifier.fillMaxWidth().padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f).padding(end = 8.dp)) {
                    Text(
                        text = "${endpoint.label} · ${endpoint.kind}",
                        style = MaterialTheme.typography.labelLarge,
                    )
                    Text(
                        text = endpoint.url,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (endpoint.lastStatus == "error" && !endpoint.lastError.isNullOrBlank()) {
                        Text(
                            text = "Last error: ${endpoint.lastError}",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.error,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                Switch(
                    checked = endpoint.enabled,
                    onCheckedChange = onToggleEnabled,
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.End,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                TextButton(onClick = onTest) { Text("Test") }
                IconButton(onClick = onDelete) {
                    Icon(Icons.Default.Delete, contentDescription = "Delete push target")
                }
            }
        }
    }
}
