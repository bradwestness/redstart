package cc.westness.redstart

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp

@Composable
internal fun HostProfileEditorForm(
    existing: SavedHostProfile?,
    prefillTailnet: TailnetDiscoveredHost?,
    onCancel: () -> Unit,
    onSave: (HostEditInput, Boolean) -> Boolean,
) {
    val formKey = existing?.id ?: prefillTailnet?.wsUrl ?: "new"
    var name by remember(formKey) { mutableStateOf(existing?.name ?: prefillTailnet?.hostName.orEmpty()) }
    var url by remember(formKey) { mutableStateOf(existing?.baseUrl ?: prefillTailnet?.wsUrl.orEmpty()) }
    var token by remember(formKey) { mutableStateOf("") }
    var showToken by remember(formKey) { mutableStateOf(false) }
    var cwd by remember(formKey) { mutableStateOf(existing?.defaultCwd ?: ".") }
    var additionalDirs by remember(formKey) { mutableStateOf(existing?.additionalDirs.orEmpty()) }
    var mcpServers by remember(formKey) { mutableStateOf(existing?.mcpServersRaw.orEmpty()) }
    var urlError by remember(formKey) { mutableStateOf<String?>(null) }

    Text(
        text = if (existing != null) "Edit Host" else "Add Redstart Host",
        style = MaterialTheme.typography.titleLarge,
    )
    OutlinedTextField(
        value = name,
        onValueChange = { name = it },
        label = { Text("Host name") },
        placeholder = { Text("workstation, homelab, laptop…") },
        singleLine = true,
        modifier = Modifier.fillMaxWidth(),
    )
    OutlinedTextField(
        value = url,
        onValueChange = {
            url = it
            urlError = null
        },
        label = { Text("WebSocket URL") },
        placeholder = { Text("wss://host.tailnet.ts.net:8444/acp") },
        isError = urlError != null,
        supportingText = urlError?.let { msg -> { Text(msg) } },
        singleLine = true,
        modifier = Modifier.fillMaxWidth(),
    )
    HostTokenField(
        token = token,
        hasExistingToken = existing?.token?.isNotBlank() == true,
        showToken = showToken,
        onTokenChange = { token = it },
        onToggleShowToken = { showToken = !showToken },
    )
    OutlinedTextField(
        value = cwd,
        onValueChange = { cwd = it },
        label = { Text("Default directory") },
        singleLine = true,
        modifier = Modifier.fillMaxWidth(),
    )
    OutlinedTextField(
        value = additionalDirs,
        onValueChange = { additionalDirs = it },
        label = { Text("Additional directories (comma-separated)") },
        modifier = Modifier.fillMaxWidth().heightIn(max = 96.dp),
    )
    OutlinedTextField(
        value = mcpServers,
        onValueChange = { mcpServers = it },
        label = { Text("Custom MCP servers (name=url)") },
        modifier = Modifier.fillMaxWidth().heightIn(max = 96.dp),
    )

    val submit: (Boolean) -> Unit = { connectAfter ->
        val input = buildHostEditInput(
            existing = existing,
            prefillTailnet = prefillTailnet,
            name = name,
            url = url,
            token = token,
            cwd = cwd,
            additionalDirs = additionalDirs,
            mcpServers = mcpServers,
        )
        if (!onSave(input, connectAfter)) {
            urlError = hostEditErrorMessage(url.trim())
        }
    }

    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        OutlinedButton(onClick = onCancel, modifier = Modifier.weight(1f)) {
            Text("Cancel")
        }
        Button(onClick = { submit(true) }, modifier = Modifier.weight(1f)) {
            Text(if (existing != null) "Save" else "Save & Connect")
        }
    }
}

@Suppress("LongParameterList")
private fun buildHostEditInput(
    existing: SavedHostProfile?,
    prefillTailnet: TailnetDiscoveredHost?,
    name: String,
    url: String,
    token: String,
    cwd: String,
    additionalDirs: String,
    mcpServers: String,
): HostEditInput {
    val trimmedUrl = url.trim()
    val sameExistingTarget = existing != null && ServerUrlResolver.canReuseTokenFor(existing.baseUrl, trimmedUrl)
    val samePrefillTarget = existing == null && prefillTailnet != null &&
        ServerUrlResolver.isSameHostTarget(prefillTailnet.wsUrl, trimmedUrl)
    return HostEditInput(
        existingHostId = existing?.id,
        name = name,
        url = url,
        token = token,
        defaultCwd = cwd,
        additionalDirs = additionalDirs,
        mcpServersRaw = mcpServers,
        serverHostId = if (sameExistingTarget) existing.serverHostId else null,
        tailnetDnsName = when {
            sameExistingTarget -> existing.tailnetDnsName
            samePrefillTarget -> prefillTailnet.dnsName
            else -> null
        },
    )
}

private fun hostEditErrorMessage(trimmedUrl: String): String =
    if (ServerUrlResolver.parseValidatedWsUri(trimmedUrl) == null) {
        "Enter a valid wss:// or ws:// Redstart URL"
    } else {
        "A saved host with this URL already exists"
    }

@Suppress("DEPRECATION")
@Composable
private fun HostTokenField(
    token: String,
    hasExistingToken: Boolean,
    showToken: Boolean,
    onTokenChange: (String) -> Unit,
    onToggleShowToken: () -> Unit,
) {
    OutlinedTextField(
        value = token,
        onValueChange = onTokenChange,
        label = { Text("Bearer token") },
        placeholder = {
            Text(if (hasExistingToken) "Leave blank to keep saved token" else "Optional REDSTART_TOKEN")
        },
        visualTransformation = if (showToken) VisualTransformation.None else PasswordVisualTransformation(),
        trailingIcon = {
            IconButton(onClick = onToggleShowToken) {
                Icon(
                    imageVector = if (showToken) Icons.Default.VisibilityOff else Icons.Default.Visibility,
                    contentDescription = if (showToken) "Hide token" else "Show token",
                )
            }
        },
        singleLine = true,
        modifier = Modifier.fillMaxWidth(),
    )
}
