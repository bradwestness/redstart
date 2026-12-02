package cc.westness.redstart

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.redstart_core.ConnectionState
import uniffi.redstart_core.RedstartClient
import uniffi.redstart_core.RedstartEvent
import uniffi.redstart_core.RedstartEventListener

data class ChatMessage(
    val sender: String,
    val body: String,
)

data class RedstartUiState(
    val url: String = "wss://bazzite.tailc8ba29.ts.net/acp",
    val cwd: String = "/home/brad/source/repos",
    val connectionState: String = "Disconnected",
    val sessionId: String? = null,
    val messages: List<ChatMessage> = emptyList(),
)

class RedstartViewModel : ViewModel() {
    private val _state = MutableStateFlow(RedstartUiState())
    val state: StateFlow<RedstartUiState> = _state.asStateFlow()

    private var client: RedstartClient? = null

    fun connect(url: String, cwd: String) {
        viewModelScope.launch(Dispatchers.IO) {
            client?.disconnect()
            val listener = object : RedstartEventListener {
                override fun onEvent(event: RedstartEvent) {
                    handleEvent(event)
                }
            }
            val nextClient = RedstartClient(url = url, token = null, listener = listener)
            client = nextClient
            runCatching {
                nextClient.connect()
                nextClient.initialize()
                val sessionId = nextClient.newSession(cwd)
                _state.update { it.copy(url = url, cwd = cwd, sessionId = sessionId) }
            }.onFailure { err ->
                _state.update { it.copy(connectionState = "Error: ${err.message}") }
            }
        }
    }

    fun sendPrompt(text: String) {
        val activeClient = client ?: return
        val sessionId = _state.value.sessionId ?: return
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return

        _state.update { it.copy(messages = it.messages + ChatMessage("You", trimmed)) }
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                activeClient.sendPrompt(sessionId, trimmed)
            }.onFailure { err ->
                _state.update {
                    it.copy(messages = it.messages + ChatMessage("Error", err.message ?: "Prompt failed"))
                }
            }
        }
    }

    private fun handleEvent(event: RedstartEvent) {
        when (event) {
            is RedstartEvent.ConnectionChanged -> {
                val label = when (val s = event.state) {
                    ConnectionState.Disconnected -> "Disconnected"
                    ConnectionState.Connecting -> "Connecting..."
                    ConnectionState.Connected -> "Connected"
                    is ConnectionState.Error -> "Error: ${s.message}"
                }
                _state.update { it.copy(connectionState = label) }
            }
            is RedstartEvent.AgentInitialized -> {
                _state.update {
                    it.copy(connectionState = "Connected (${event.name} ${event.version})")
                }
            }
            is RedstartEvent.TextDelta -> {
                _state.update { current ->
                    val msgs = current.messages.toMutableList()
                    if (msgs.lastOrNull()?.sender == "Agent") {
                        val last = msgs.removeAt(msgs.lastIndex)
                        msgs.add(last.copy(body = last.body + event.text))
                    } else {
                        msgs.add(ChatMessage("Agent", event.text))
                    }
                    current.copy(messages = msgs)
                }
            }
            is RedstartEvent.ProtocolError -> {
                _state.update {
                    it.copy(messages = it.messages + ChatMessage("Protocol", event.message))
                }
            }
            is RedstartEvent.RawNotification -> Unit
        }
    }
}

private val RedstartColors = darkColorScheme(
    primary = Color(0xFFE85D3F),
    secondary = Color(0xFFF28B50),
    background = Color(0xFF0F172A),
    surface = Color(0xFF1E293B),
)

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            MaterialTheme(colorScheme = RedstartColors) {
                RedstartApp()
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun RedstartApp(vm: RedstartViewModel = viewModel()) {
    val state by vm.state.collectAsState()
    var urlInput by remember { mutableStateOf(state.url) }
    var promptInput by remember { mutableStateOf("") }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Column {
                        Text("Redstart")
                        Text(
                            text = state.connectionState,
                            style = MaterialTheme.typography.labelSmall,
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
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                OutlinedTextField(
                    value = urlInput,
                    onValueChange = { urlInput = it },
                    label = { Text("Tailscale ACP URL") },
                    singleLine = true,
                    modifier = Modifier.weight(1f),
                )
                Button(onClick = { vm.connect(urlInput, state.cwd) }) {
                    Text("Connect")
                }
            }

            LazyColumn(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                items(state.messages) { msg ->
                    Card(
                        modifier = Modifier.fillMaxWidth(),
                        colors = CardDefaults.cardColors(
                            containerColor = if (msg.sender == "You") {
                                MaterialTheme.colorScheme.primaryContainer
                            } else {
                                MaterialTheme.colorScheme.surface
                            },
                        ),
                    ) {
                        Column(modifier = Modifier.padding(12.dp)) {
                            Text(msg.sender, style = MaterialTheme.typography.labelSmall)
                            Text(msg.body, style = MaterialTheme.typography.bodyMedium)
                        }
                    }
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                OutlinedTextField(
                    value = promptInput,
                    onValueChange = { promptInput = it },
                    placeholder = { Text("Send a prompt...") },
                    modifier = Modifier.weight(1f),
                )
                Button(
                    enabled = state.sessionId != null,
                    onClick = {
                        vm.sendPrompt(promptInput)
                        promptInput = ""
                    },
                ) {
                    Text("Send")
                }
            }
        }
    }
}
