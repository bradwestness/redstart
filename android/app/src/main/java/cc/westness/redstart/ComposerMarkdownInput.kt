package cc.westness.redstart

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AddCircleOutline
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.DataObject
import androidx.compose.material.icons.filled.FormatBold
import androidx.compose.material.icons.filled.FormatItalic
import androidx.compose.material.icons.filled.FormatQuote
import androidx.compose.material.icons.filled.StrikethroughS
import androidx.compose.material.icons.filled.TextFormat
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import cc.westness.redstart.ui.theme.LocalRedstartTokens

private data class MarkdownToolbarItem(
    val action: ComposerMarkdownAction,
    val label: String,
    val icon: ImageVector,
)

private val TOOLBAR_ITEMS = listOf(
    MarkdownToolbarItem(ComposerMarkdownAction.BOLD, "Bold", Icons.Default.FormatBold),
    MarkdownToolbarItem(ComposerMarkdownAction.ITALIC, "Italic", Icons.Default.FormatItalic),
    MarkdownToolbarItem(ComposerMarkdownAction.CODE, "Inline code", Icons.Default.Code),
    MarkdownToolbarItem(ComposerMarkdownAction.CODE_BLOCK, "Code block", Icons.Default.DataObject),
    MarkdownToolbarItem(ComposerMarkdownAction.STRIKE, "Strikethrough", Icons.Default.StrikethroughS),
    MarkdownToolbarItem(ComposerMarkdownAction.QUOTE, "Quote", Icons.Default.FormatQuote),
)

@Composable
internal fun ComposerMarkdownInputSection(
    state: RedstartUiState,
    promptInput: String,
    onOpenAttach: () -> Unit,
    onDraftChange: (String) -> Unit,
    onEditQueued: (String) -> Unit,
    onSend: () -> Unit,
    onComposerFocusChanged: (Boolean) -> Unit,
) {
    var fieldValue by remember { mutableStateOf(TextFieldValue(promptInput)) }
    if (fieldValue.text != promptInput) {
        fieldValue = TextFieldValue(
            text = promptInput,
            selection = TextRange(promptInput.length),
        )
    }
    var showToolbar by remember { mutableStateOf(false) }
    var showPreview by remember { mutableStateOf(false) }
    if (promptInput.isBlank() && showPreview) {
        showPreview = false
    }

    val historyNav = remember { ComposerHistoryNavigator() }
    val applyAction: (ComposerMarkdownAction) -> Unit = { action ->
        val updated = ComposerMarkdownFormatter.applyFormat(fieldValue, action)
        fieldValue = updated
        historyNav.reset()
        onDraftChange(updated.text)
    }

    val tokens = LocalRedstartTokens.current
    val primary = MaterialTheme.colorScheme.primary
    val secondary = MaterialTheme.colorScheme.onSurfaceVariant
    val visualTransformation = remember(tokens.tonalFill, primary, secondary) {
        ComposerMarkdownVisualTransformation(
            codeBg = tokens.tonalFill,
            codeFg = primary,
            delimColor = secondary.copy(alpha = 0.52f),
            quoteColor = secondary,
        )
    }

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        AnimatedVisibility(visible = showToolbar) {
            ComposerMarkdownToolbar(
                onAction = applyAction,
                previewOpen = showPreview,
                onTogglePreview = { showPreview = !showPreview },
            )
        }
        AnimatedVisibility(visible = showPreview && promptInput.isNotBlank()) {
            ComposerMarkdownPreviewCard(markdown = promptInput)
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(2.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onOpenAttach, modifier = Modifier.size(36.dp)) {
                Icon(
                    imageVector = Icons.Default.AddCircleOutline,
                    contentDescription = "Attach or capture",
                    tint = secondary,
                )
            }
            IconButton(
                onClick = {
                    showToolbar = !showToolbar
                    if (!showToolbar) showPreview = false
                },
                modifier = Modifier.size(32.dp),
            ) {
                Icon(
                    imageVector = Icons.Default.TextFormat,
                    contentDescription = "Markdown formatting",
                    tint = if (showToolbar) primary else secondary,
                    modifier = Modifier.size(19.dp),
                )
            }
            TextField(
                value = fieldValue,
                onValueChange = { next ->
                    fieldValue = next
                    if (next.text != promptInput) {
                        historyNav.reset()
                        onDraftChange(next.text)
                    }
                },
                maxLines = 4,
                visualTransformation = visualTransformation,
                keyboardOptions = KeyboardOptions(
                    capitalization = KeyboardCapitalization.Sentences,
                    imeAction = if (state.enterToSendEnabled) ImeAction.Send else ImeAction.Default,
                ),
                keyboardActions = KeyboardActions(onSend = { onSend() }),
                placeholder = {
                    Text(
                        ElicitationReplyHelper.composerPlaceholder(state),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        color = secondary.copy(alpha = 0.75f),
                    )
                },
                colors = TextFieldDefaults.colors(
                    focusedContainerColor = Color.Transparent,
                    unfocusedContainerColor = Color.Transparent,
                    disabledContainerColor = Color.Transparent,
                    focusedIndicatorColor = Color.Transparent,
                    unfocusedIndicatorColor = Color.Transparent,
                    disabledIndicatorColor = Color.Transparent,
                ),
                modifier = Modifier
                    .weight(1f)
                    .onFocusChanged { onComposerFocusChanged(it.hasFocus) }
                    .nudgeAnchor(NudgeId.FILE_MENTIONS)
                    .nudgeAnchor(NudgeId.SLASH_COMMANDS)
                    .onPreviewKeyEvent { ev ->
                        handleComposerKeyEvent(
                            ev = ev,
                            state = state,
                            promptInput = promptInput,
                            historyNav = historyNav,
                            onSend = onSend,
                            onEditQueued = onEditQueued,
                            onReplaceDraft = onDraftChange,
                            onMarkdownAction = applyAction,
                        )
                    },
            )
        }
    }
}

@Composable
private fun ComposerMarkdownToolbar(
    onAction: (ComposerMarkdownAction) -> Unit,
    previewOpen: Boolean,
    onTogglePreview: () -> Unit,
) {
    val primary = MaterialTheme.colorScheme.primary
    val secondary = MaterialTheme.colorScheme.onSurfaceVariant
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        TOOLBAR_ITEMS.forEach { item ->
            IconButton(
                onClick = { onAction(item.action) },
                modifier = Modifier.size(30.dp),
            ) {
                Icon(
                    imageVector = item.icon,
                    contentDescription = item.label,
                    tint = secondary,
                    modifier = Modifier.size(17.dp),
                )
            }
        }
        IconButton(
            onClick = onTogglePreview,
            modifier = Modifier.size(30.dp),
        ) {
            Icon(
                imageVector = Icons.Default.Visibility,
                contentDescription = if (previewOpen) "Hide Markdown preview" else "Preview Markdown",
                tint = if (previewOpen) primary else secondary,
                modifier = Modifier.size(17.dp),
            )
        }
    }
}

@Composable
private fun ComposerMarkdownPreviewCard(markdown: String) {
    val tokens = LocalRedstartTokens.current
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = tokens.tonalFill.copy(alpha = 0.7f),
        border = BorderStroke(
            tokens.hairlineWidth,
            MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.65f),
        ),
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 4.dp),
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(max = 150.dp)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 10.dp, vertical = 8.dp),
        ) {
            MarkdownText(
                markdown = markdown,
                isStreaming = false,
                snapInitial = true,
            )
        }
    }
}
