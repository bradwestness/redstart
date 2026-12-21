package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.List
import androidx.compose.material.icons.filled.AccountTree
import androidx.compose.material.icons.filled.Analytics
import androidx.compose.material.icons.filled.AutoAwesome
import androidx.compose.material.icons.filled.CheckBox
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.Dashboard
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.Memory
import androidx.compose.material.icons.filled.Speed
import androidx.compose.material.icons.filled.TableChart
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import uniffi.redstart_core.CorePanelBlock
import uniffi.redstart_core.CoreSessionPanel

internal data class PendingPanelActionConfirm(
    val sessionId: String,
    val panelId: String,
    val actionId: String,
    val prompt: String,
    val value: String?,
    val onDispatched: (() -> Unit)? = null,
)

internal fun isPendingConfirmValid(
    pending: PendingPanelActionConfirm,
    panels: List<CoreSessionPanel>,
): Boolean {
    val panel = panels.firstOrNull { it.panelId == pending.panelId && it.sessionId == pending.sessionId }
        ?: return false
    return (panel.liveBlocks + panel.blocks).any { block ->
        block is CorePanelBlock.Actions && block.items.any { it.id == pending.actionId }
    }
}

internal fun mapPanelIcon(name: String): ImageVector = when (name) {
    "activity" -> Icons.Default.Analytics
    "check_square" -> Icons.Default.CheckBox
    "table" -> Icons.Default.TableChart
    "code" -> Icons.Default.Code
    "terminal" -> Icons.Default.Terminal
    "git_branch" -> Icons.Default.AccountTree
    "cpu" -> Icons.Default.Memory
    "alert_triangle" -> Icons.Default.Warning
    "sparkles" -> Icons.Default.AutoAwesome
    "list" -> Icons.AutoMirrored.Filled.List
    "file_text" -> Icons.Default.Description
    "gauge" -> Icons.Default.Speed
    else -> Icons.Default.Dashboard
}

@Composable
internal fun DynamicPanelsTab(
    panels: List<CoreSessionPanel>,
    focusPanelId: String? = null,
    onConsumeFocusPanel: () -> Unit = {},
    onRefresh: () -> Unit,
    onToggleChecklist: (panelId: String, checklistId: String, itemId: String, checked: Boolean) -> Unit,
    onInvokeAction: (panelId: String, actionId: String, value: String?) -> Unit,
    onDismissPanel: (panelId: String) -> Unit,
    onOpenFile: (path: String) -> Unit,
) {
    @Suppress("DEPRECATION")
    val clipboard = LocalClipboardManager.current
    var pendingConfirm by remember { mutableStateOf<PendingPanelActionConfirm?>(null) }
    var highlightedPanelId by remember { mutableStateOf<String?>(null) }
    val listState = rememberLazyListState()
    val latestRefresh by rememberUpdatedState(onRefresh)
    val latestConsumeFocus by rememberUpdatedState(onConsumeFocusPanel)
    val lifecycleOwner = LocalLifecycleOwner.current

    LaunchedEffect(focusPanelId, panels) {
        val targetId = focusPanelId?.takeIf { it.isNotBlank() } ?: return@LaunchedEffect
        val idx = panels.indexOfFirst { it.panelId == targetId }
        if (idx >= 0) {
            listState.animateScrollToItem(idx)
            highlightedPanelId = targetId
            latestConsumeFocus()
            delay(1800L)
            if (highlightedPanelId == targetId) highlightedPanelId = null
        }
    }

    LaunchedEffect(panels) {
        val pending = pendingConfirm
        if (pending != null && !isPendingConfirmValid(pending, panels)) {
            pendingConfirm = null
        }
    }

    val minRefreshSecs = remember(panels) {
        panels.mapNotNull { it.liveRefreshSecs?.toInt() }.filter { it >= 5 }.minOrNull()
    }
    LaunchedEffect(lifecycleOwner, minRefreshSecs) {
        if (minRefreshSecs != null) {
            lifecycleOwner.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
                while (isActive) {
                    delay(minRefreshSecs * 1000L)
                    latestRefresh()
                }
            }
        }
    }

    pendingConfirm?.let { pending ->
        AlertDialog(
            onDismissRequest = { pendingConfirm = null },
            title = { Text("Confirm action") },
            text = { Text(pending.prompt) },
            confirmButton = {
                TextButton(
                    onClick = {
                        pendingConfirm = null
                        onInvokeAction(pending.panelId, pending.actionId, pending.value)
                        pending.onDispatched?.invoke()
                    },
                ) {
                    Text("Confirm")
                }
            },
            dismissButton = {
                TextButton(onClick = { pendingConfirm = null }) {
                    Text("Cancel")
                }
            },
        )
    }

    if (panels.isEmpty()) {
        DynamicPanelsEmptyState()
        return
    }

    LazyColumn(
        state = listState,
        modifier = Modifier.fillMaxWidth(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        items(panels, key = { "${it.sessionId}:${it.panelId}" }) { panel ->
            DynamicPanelCard(
                panel = panel,
                highlighted = highlightedPanelId == panel.panelId,
                onCopyText = { text -> clipboard.setText(AnnotatedString(text)) },
                onToggleChecklist = { cid, iid, checked -> onToggleChecklist(panel.panelId, cid, iid, checked) },
                onTriggerAction = { actionId, value, confirmPrompt, onDispatched ->
                    if (!confirmPrompt.isNullOrBlank()) {
                        pendingConfirm = PendingPanelActionConfirm(
                            sessionId = panel.sessionId,
                            panelId = panel.panelId,
                            actionId = actionId,
                            prompt = confirmPrompt,
                            value = value,
                            onDispatched = onDispatched,
                        )
                    } else {
                        onInvokeAction(panel.panelId, actionId, value)
                        onDispatched?.invoke()
                    }
                },
                onDismiss = { onDismissPanel(panel.panelId) },
                onOpenFile = onOpenFile,
            )
        }
    }
}

@Composable
private fun DynamicPanelsEmptyState() {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 24.dp, vertical = 32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(
            imageVector = Icons.Default.Dashboard,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.primary,
            modifier = Modifier.size(32.dp),
        )
        Text(
            text = "No dynamic panels yet",
            style = MaterialTheme.typography.titleSmall,
        )
        Text(
            text = "Agents can pin live dashboards, checklists, tables, Mermaid diagrams, and interactive controls here via upsert_panel.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
    }
}

@Composable
private fun DynamicPanelCard(
    panel: CoreSessionPanel,
    highlighted: Boolean = false,
    onCopyText: (String) -> Unit,
    onToggleChecklist: (checklistId: String, itemId: String, checked: Boolean) -> Unit,
    onTriggerAction: PanelActionTrigger,
    onDismiss: () -> Unit,
    onOpenFile: (String) -> Unit,
) {
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        border = BorderStroke(
            width = if (highlighted) 2.dp else 1.dp,
            color = if (highlighted) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant,
        ),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = mapPanelIcon(panel.icon),
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.padding(top = 2.dp).size(18.dp),
                )
                Column(modifier = Modifier.weight(1f)) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(text = panel.title, style = MaterialTheme.typography.titleSmall)
                        panel.liveSource?.let { src ->
                            val suffix = panel.liveRefreshSecs?.let { " · ${it}s" }.orEmpty()
                            Surface(
                                shape = RoundedCornerShape(999.dp),
                                color = MaterialTheme.colorScheme.primaryContainer,
                            ) {
                                Text(
                                    text = "LIVE$suffix · $src",
                                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                    color = MaterialTheme.colorScheme.onPrimaryContainer,
                                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                                )
                            }
                        }
                    }
                    panel.subtitle?.takeIf { it.isNotBlank() }?.let { sub ->
                        Spacer(Modifier.height(2.dp))
                        Text(
                            text = sub,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                IconButton(onClick = onDismiss, modifier = Modifier.size(28.dp)) {
                    Icon(
                        imageVector = Icons.Default.Close,
                        contentDescription = "Dismiss panel ${panel.title}",
                        modifier = Modifier.size(16.dp),
                    )
                }
            }

            panel.liveError?.takeIf { it.isNotBlank() }?.let { err ->
                PanelTextCallout(title = null, body = "Live source note: $err", tone = "warn")
            }

            panel.liveBlocks.forEach { block ->
                DynamicPanelBlockView(
                    block = block,
                    onCopyText = onCopyText,
                    onToggleChecklist = onToggleChecklist,
                    onTriggerAction = onTriggerAction,
                    onOpenFile = onOpenFile,
                )
            }
            panel.blocks.forEach { block ->
                DynamicPanelBlockView(
                    block = block,
                    onCopyText = onCopyText,
                    onToggleChecklist = onToggleChecklist,
                    onTriggerAction = onTriggerAction,
                    onOpenFile = onOpenFile,
                )
            }
        }
    }
}
