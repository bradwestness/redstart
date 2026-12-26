package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.automirrored.filled.CallSplit
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.Layers
import androidx.compose.material.icons.filled.Replay
import androidx.compose.material.icons.filled.SmartToy
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.redstart_core.CoreAgentHubNode

internal fun formatAgentHubDisplayName(agentId: String): String {
    val parts = agentId.split('_')
    val canonical = if (parts.size == 4 && parts[0] == "remote") parts[2] else agentId
    return when (canonical) {
        "agy", "antigravity" -> "Antigravity"
        "qwen", "qwen-code" -> "Qwen Code"
        "claude", "claude-code" -> "Claude Code"
        "codex" -> "Codex"
        "gemini" -> "Gemini"
        "opencode" -> "OpenCode"
        "goose" -> "Goose"
        "omp", "oh-my-pi" -> "Oh My Pi"
        else -> agentId
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun AgentHubNodeRow(
    node: CoreAgentHubNode,
    palette: List<String>,
    isCurrent: Boolean,
    busy: Boolean,
    showSteerInput: Boolean,
    steerText: String,
    onSteerTextChange: (String) -> Unit,
    onToggleSteer: () -> Unit,
    onJump: () -> Unit,
    onSubmitSteer: () -> Unit,
    onFork: () -> Unit,
    onWakeDag: () -> Unit,
    onRewindRetry: () -> Unit,
    onCancel: () -> Unit,
) {
    val bg = if (isCurrent) {
        MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.22f)
    } else {
        Color.Transparent
    }
    Surface(color = bg, modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(IntrinsicSize.Min)
                .padding(end = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            SemanticRailRowCanvas(
                row = remember(node.rail) { node.rail.toSemanticRailRowUi() },
                railPaletteHex = palette,
            )
            Column(
                modifier = Modifier
                    .weight(1f)
                    .padding(vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                AgentHubNodeTitleRow(node = node)
                val hostLabel = node.hostName?.takeIf { it.isNotBlank() } ?: node.hostId?.takeIf { it.isNotBlank() }
                val metaParts = listOfNotNull(
                    agentHubKindLabel(node.kind),
                    node.agentId?.let(::formatAgentHubDisplayName),
                    node.role,
                    hostLabel?.let { "@$it" },
                    node.subtitle,
                )
                if (metaParts.isNotEmpty()) {
                    Text(
                        text = metaParts.joinToString(" · "),
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                node.telemetry?.compactLabel?.takeIf { it.isNotBlank() }?.let { tel ->
                    Text(
                        text = tel,
                        fontSize = 10.sp,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    if (node.actions.canJump) {
                        HubActionButton("Jump", Icons.AutoMirrored.Filled.ArrowForward, !busy, onJump)
                    }
                    if (node.actions.canSteer) {
                        HubActionButton("Steer", Icons.AutoMirrored.Filled.Send, !busy, onToggleSteer)
                    }
                    if (node.actions.canFork) {
                        HubActionButton("Fork", Icons.AutoMirrored.Filled.CallSplit, !busy, onFork)
                    }
                    if (node.actions.canWakeDag) {
                        HubActionButton("Resume", Icons.Default.Bolt, !busy, onWakeDag)
                    }
                    if (node.actions.canRewindRetry) {
                        HubActionButton("Rewind", Icons.Default.Replay, !busy, onRewindRetry)
                    }
                    if (node.actions.canCancel) {
                        HubActionButton("Cancel", Icons.Default.Stop, !busy, onCancel)
                    }
                }
                if (showSteerInput) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        OutlinedTextField(
                            value = steerText,
                            onValueChange = onSteerTextChange,
                            placeholder = { Text("Mid-flight steer prompt…") },
                            singleLine = true,
                            modifier = Modifier.weight(1f),
                        )
                        IconButton(onClick = onSubmitSteer, enabled = !busy && steerText.isNotBlank()) {
                            Icon(imageVector = Icons.AutoMirrored.Filled.Send, contentDescription = "Send steer")
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun AgentHubNodeTitleRow(node: CoreAgentHubNode) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        val icon = when (node.kind) {
            "fork", "revision" -> Icons.AutoMirrored.Filled.CallSplit
            "dag_run", "dag_child" -> Icons.Default.Layers
            else -> Icons.Default.SmartToy
        }
        Icon(
            imageVector = icon,
            contentDescription = agentHubKindLabel(node.kind),
            tint = MaterialTheme.colorScheme.primary,
            modifier = Modifier.size(14.dp),
        )
        Text(
            text = node.title,
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        Surface(
            shape = RoundedCornerShape(999.dp),
            color = MaterialTheme.colorScheme.surfaceVariant,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        ) {
            Text(
                text = agentHubStatusLabel(node.status),
                fontSize = 10.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
            )
        }
    }
}

@Composable
private fun HubActionButton(
    label: String,
    icon: ImageVector,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    OutlinedButton(
        onClick = onClick,
        enabled = enabled,
        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
        modifier = Modifier.height(28.dp),
    ) {
        Icon(imageVector = icon, contentDescription = null, modifier = Modifier.size(13.dp))
        Text(
            text = label,
            fontSize = 11.sp,
            modifier = Modifier.padding(start = 4.dp),
        )
    }
}
