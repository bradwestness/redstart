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
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.SmartToy
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import uniffi.redstart_core.SessionInfo
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder

internal data class HandoffRequestTarget(
    val sessionId: String,
    val sourceAgentId: String?,
    val cwd: String?,
)

internal data class SessionHandoffResultUi(
    val sessionId: String,
    val agentId: String,
    val agentLabel: String,
    val cwd: String,
    val title: String,
    val handoffParentId: String,
    val remoteHostId: String?,
    val remoteHostName: String?,
    val seeded: Boolean,
    val seedPrompt: String = "",
)

internal fun formatAgentChipLabel(name: String, remoteHostName: String?): String {
    val cleanVia = remoteHostName?.trim().orEmpty()
    return if (cleanVia.isNotEmpty()) "$name · via $cleanVia" else name
}

internal fun parseServerAgentJson(obj: JSONObject): ServerAgentInfo? {
    val id = obj.optString("id").trim()
    if (id.isEmpty()) return null
    return ServerAgentInfo(
        id = id,
        label = obj.optString("label", id).ifBlank { id },
        command = obj.optString("command", ""),
        wsPath = obj.optString("ws_path", "/acp/$id"),
        running = obj.optBoolean("running", false),
        remoteHostId = obj.optString("remote_host_id", "").ifBlank { null },
        remoteHostName = obj.optString("remote_host_name", "").ifBlank { null },
        remoteAgentId = obj.optString("remote_agent_id", "").ifBlank { null },
    )
}

internal fun buildSessionHandoffAction(
    target: SessionInfo,
    state: RedstartUiState,
    item: UnifiedSessionUi?,
    onCloseDrawer: () -> Unit,
    onRequestHandoff: ((HandoffRequestTarget) -> Unit)?,
): (() -> Unit)? {
    val fn = onRequestHandoff ?: return null
    if (!state.isConnected) return null
    if (item != null && !item.isSelf) return null
    val sid = target.id.trim()
    if (sid.isEmpty()) return null
    val sourceAgent = item?.agentId?.takeIf { it.isNotBlank() } ?: state.activeAgentId
    val cwd = item?.cwd?.takeIf { it.isNotBlank() } ?: target.cwd?.takeIf { it.isNotBlank() } ?: state.cwd
    return {
        onCloseDrawer()
        fn(HandoffRequestTarget(sessionId = sid, sourceAgentId = sourceAgent, cwd = cwd))
    }
}

internal object SessionHandoffApi {
    private const val CONNECT_TIMEOUT_MS = 5000
    private const val READ_TIMEOUT_MS = 35_000
    private const val MAX_RESPONSE_BYTES = 256 * 1024

    fun parseHandoffResponse(body: String): SessionHandoffResultUi? = runCatching {
        val obj = JSONObject(body)
        val sessionId = obj.optString("session_id", "").trim()
        val agentId = obj.optString("agent_id", "").trim()
        if (sessionId.isEmpty() || agentId.isEmpty()) return@runCatching null
        SessionHandoffResultUi(
            sessionId = sessionId,
            agentId = agentId,
            agentLabel = obj.optString("agent_label", agentId).ifBlank { agentId },
            cwd = obj.optString("cwd", ""),
            title = obj.optString("title", ""),
            handoffParentId = obj.optString("handoff_parent_id", ""),
            remoteHostId = obj.optString("remote_host_id", "").ifBlank { null },
            remoteHostName = obj.optString("remote_host_name", "").ifBlank { null },
            seeded = obj.optBoolean("seeded", false),
            seedPrompt = if (obj.isNull("seed_prompt")) "" else obj.optString("seed_prompt", ""),
        )
    }.getOrNull()

    suspend fun executeHandoff(
        wsUrl: String,
        token: String?,
        target: HandoffRequestTarget,
        targetAgentId: String,
        note: String?,
    ): Result<SessionHandoffResultUi> = withContext(Dispatchers.IO) {
        val encodedSid = URLEncoder.encode(target.sessionId, "UTF-8").replace("+", "%20")
        val endpoints = ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/sessions/$encodedSid/handoff")
        if (endpoints.isEmpty()) return@withContext Result.failure(IllegalArgumentException("Invalid server URL"))
        val payload = JSONObject().apply {
            put("target_agent_id", targetAgentId)
            target.sourceAgentId?.takeIf { it.isNotBlank() }?.let { put("source_agent_id", it) }
            target.cwd?.takeIf { it.isNotBlank() }?.let { put("cwd", it) }
            note?.trim()?.takeIf { it.isNotEmpty() }?.let { put("note", it) }
            put("auto_send", true)
        }.toString().toByteArray(Charsets.UTF_8)

        var lastError = "Handoff request failed"
        for (urlStr in endpoints) {
            val (res, isNotFound) = postHandoffCandidate(urlStr, token, payload)
            if (res.isSuccess || !isNotFound) return@withContext res
            lastError = res.exceptionOrNull()?.message ?: lastError
        }
        Result.failure(IllegalStateException(lastError))
    }

    private fun postHandoffCandidate(
        urlStr: String,
        token: String?,
        payload: ByteArray,
    ): Pair<Result<SessionHandoffResultUi>, Boolean> {
        var isNotFound = false
        val res = runCatching {
            val conn = (URL(urlStr).openConnection() as HttpURLConnection).apply {
                requestMethod = "POST"
                doOutput = true
                connectTimeout = CONNECT_TIMEOUT_MS
                readTimeout = READ_TIMEOUT_MS
                instanceFollowRedirects = false
                setRequestProperty("Content-Type", "application/json")
                if (!token.isNullOrBlank()) setRequestProperty("Authorization", "Bearer $token")
            }
            try {
                conn.outputStream.use { it.write(payload) }
                val code = conn.responseCode
                if (code == 404) isNotFound = true
                val stream = if (code in 200..299) conn.inputStream else conn.errorStream
                val body = stream?.use { readBounded(it) }.orEmpty()
                if (code !in 200..299) {
                    val msg = runCatching { JSONObject(body).optString("error") }.getOrNull()
                        ?.takeIf { it.isNotBlank() } ?: "HTTP $code"
                    error(msg)
                }
                parseHandoffResponse(body) ?: error("Invalid handoff response")
            } finally {
                conn.disconnect()
            }
        }
        return res to isNotFound
    }

    private fun readBounded(stream: java.io.InputStream): String {
        val out = ByteArrayOutputStream()
        val buf = ByteArray(4096)
        var total = 0
        while (true) {
            val n = stream.read(buf)
            if (n <= 0) break
            total += n
            if (total > MAX_RESPONSE_BYTES) break
            out.write(buf, 0, n)
        }
        return String(out.toByteArray(), Charsets.UTF_8)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
@Suppress("LongMethod")
internal fun SessionHandoffBottomSheet(
    wsUrl: String,
    token: String?,
    target: HandoffRequestTarget,
    initialAgents: List<ServerAgentInfo>,
    onHandoffSuccess: (SessionHandoffResultUi) -> Unit,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var agents by remember(target.sessionId) { mutableStateOf(initialAgents) }
    val choices = remember(agents, target.sourceAgentId) {
        val other = agents.filter { it.id != target.sourceAgentId }
        if (other.isNotEmpty()) other else agents
    }
    var selectedAgentId by remember(target.sessionId) { mutableStateOf(choices.firstOrNull()?.id) }
    var note by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var errorText by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(choices) {
        if (selectedAgentId == null || choices.none { it.id == selectedAgentId }) {
            selectedAgentId = choices.firstOrNull()?.id
        }
    }

    LaunchedEffect(wsUrl, token, target.sessionId) {
        val refreshed = withContext(Dispatchers.IO) {
            runCatching { UnifiedMenuApi.fetchLaunchTargets(wsUrl, token) }
            ServerAgentsApi.fetchServerAgents(wsUrl, token)?.second
        }
        if (!refreshed.isNullOrEmpty()) agents = refreshed
    }

    ModalBottomSheet(onDismissRequest = { if (!busy) onDismiss() }) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp)
                .padding(bottom = 28.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(Icons.Default.SmartToy, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
                Text(
                    text = "Continue with another agent",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
            }
            Text(
                text = "Workspace stays on this host (${target.cwd ?: "."})",
                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = "Target agent (local or remote peer)",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            HandoffAgentSection(
                choices = choices,
                selectedAgentId = selectedAgentId,
                enabled = !busy,
                onSelect = { selectedAgentId = it },
            )
            OutlinedTextField(
                value = note,
                onValueChange = { note = it },
                enabled = !busy,
                label = { Text("Handoff note (optional)") },
                placeholder = { Text("Focus on fixing the failing test…") },
                minLines = 2,
                maxLines = 4,
                modifier = Modifier.fillMaxWidth(),
            )
            errorText?.let { err ->
                Text(
                    text = err,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.error,
                )
            }
            Spacer(modifier = Modifier.height(2.dp))
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.End),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                OutlinedButton(onClick = onDismiss, enabled = !busy) { Text("Cancel") }
                Button(
                    enabled = !busy && !selectedAgentId.isNullOrBlank(),
                    onClick = {
                        val chosen = selectedAgentId ?: return@Button
                        busy = true
                        errorText = null
                        scope.launch {
                            val res = SessionHandoffApi.executeHandoff(wsUrl, token, target, chosen, note)
                            busy = false
                            res.onSuccess(onHandoffSuccess)
                                .onFailure { errorText = it.message ?: "Handoff failed" }
                        }
                    },
                ) {
                    if (busy) {
                        CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                    } else {
                        Text("Hand off & continue")
                    }
                }
            }
        }
    }
}

@Composable
private fun HandoffAgentSection(
    choices: List<ServerAgentInfo>,
    selectedAgentId: String?,
    enabled: Boolean,
    onSelect: (String) -> Unit,
) {
    val (localChoices, remoteChoices) = choices.partition {
        it.remoteHostId.isNullOrBlank() && it.remoteHostName.isNullOrBlank()
    }
    if (localChoices.isNotEmpty() && remoteChoices.isNotEmpty()) {
        HandoffAgentGroupRow("This host", localChoices, selectedAgentId, enabled, onSelect)
        HandoffAgentGroupRow("Remote peers", remoteChoices, selectedAgentId, enabled, onSelect)
    } else {
        HandoffAgentGroupRow(null, choices, selectedAgentId, enabled, onSelect)
    }
}

@Composable
private fun HandoffAgentGroupRow(
    label: String?,
    agents: List<ServerAgentInfo>,
    selectedAgentId: String?,
    enabled: Boolean,
    onSelect: (String) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        if (!label.isNullOrBlank()) {
            Text(
                text = label,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            agents.forEach { agent ->
                FilterChip(
                    selected = selectedAgentId == agent.id,
                    enabled = enabled,
                    onClick = { onSelect(agent.id) },
                    label = { Text(formatAgentChipLabel(agent.label, agent.remoteHostName)) },
                )
            }
        }
    }
}
