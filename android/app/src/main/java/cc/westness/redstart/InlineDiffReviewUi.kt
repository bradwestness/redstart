package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.ChatBubbleOutline
import androidx.compose.material.icons.filled.DeleteOutline
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

private fun hunkAnchor(path: String, row: StructuredDiffRow): InlineDiffAnchor? {
    val start = row.hunkNewStart ?: row.hunkOldStart ?: 0
    return if (start > 0) InlineDiffAnchor(path, InlineDiffSide.HUNK, start, hunkHeader = row.code, codeSnippet = row.code) else null
}

private fun contextAnchor(path: String, row: StructuredDiffRow): InlineDiffAnchor? {
    val line = row.newLine ?: row.oldLine ?: return null
    val side = if (row.newLine != null) InlineDiffSide.NEW else InlineDiffSide.OLD
    return InlineDiffAnchor(path, side, line, codeSnippet = row.code)
}

internal fun anchorForDiffRow(filePath: String, row: StructuredDiffRow): InlineDiffAnchor? {
    val normPath = InlineDiffReviewLogic.normalizeDiffPath(filePath)
    if (normPath.isEmpty()) return null
    return when (row.kind) {
        StructuredDiffRowKind.HUNK -> hunkAnchor(normPath, row)
        StructuredDiffRowKind.DEL -> row.oldLine?.let { InlineDiffAnchor(normPath, InlineDiffSide.OLD, it, codeSnippet = row.code) }
        StructuredDiffRowKind.ADD -> row.newLine?.let { InlineDiffAnchor(normPath, InlineDiffSide.NEW, it, codeSnippet = row.code) }
        StructuredDiffRowKind.CONTEXT -> contextAnchor(normPath, row)
        StructuredDiffRowKind.META -> null
    }
}

internal fun commentsMatchingDiffRow(
    comments: List<InlineDiffComment>,
    filePath: String,
    row: StructuredDiffRow,
): List<InlineDiffComment> {
    if (comments.isEmpty()) return emptyList()
    val anchor = anchorForDiffRow(filePath, row) ?: return emptyList()
    return comments.filter { it.path == anchor.path && it.side == anchor.side && it.lineStart == anchor.lineStart }
}

internal class DiffTableReviewBinding(
    val filePath: String,
    val comments: List<InlineDiffComment>,
    val onTapRow: (StructuredDiffRow) -> Unit,
    val onEditComment: (InlineDiffComment) -> Unit,
    val onDeleteComment: (String) -> Unit,
)

@Composable
internal fun rememberDiffTableReviewBinding(
    filePath: String?,
    actions: InlineDiffReviewActions?,
): DiffTableReviewBinding? {
    val normPath = remember(filePath) { filePath?.let { InlineDiffReviewLogic.normalizeDiffPath(it) }.orEmpty() }
    if (normPath.isEmpty() || actions == null) return null
    var activeAnchor by remember(normPath) { mutableStateOf<InlineDiffAnchor?>(null) }
    var editingComment by remember(normPath) { mutableStateOf<InlineDiffComment?>(null) }
    val dialogAnchor = activeAnchor
    if (dialogAnchor != null) {
        val currentEdit = editingComment
        InlineCommentEditorDialog(
            anchor = dialogAnchor,
            existing = currentEdit,
            onSave = { text ->
                if (actions.onUpsertComment(dialogAnchor, text, currentEdit?.id)) {
                    activeAnchor = null
                    editingComment = null
                }
            },
            onDelete = currentEdit?.let { c ->
                {
                    actions.onRemoveComment(c.id)
                    activeAnchor = null
                    editingComment = null
                }
            },
            onDismiss = {
                activeAnchor = null
                editingComment = null
            },
        )
    }
    return DiffTableReviewBinding(
        filePath = normPath,
        comments = remember(actions.comments, normPath) { actions.comments.filter { it.path == normPath } },
        onTapRow = { row ->
            anchorForDiffRow(normPath, row)?.let { anchor ->
                editingComment = null
                activeAnchor = anchor
            }
        },
        onEditComment = { c ->
            editingComment = c
            activeAnchor = InlineDiffAnchor(c.path, c.side, c.lineStart, c.lineEnd, c.hunkHeader, c.codeSnippet)
        },
        onDeleteComment = actions.onRemoveComment,
    )
}

@Composable
internal fun DiffRowReviewCommentsSlot(row: StructuredDiffRow, review: DiffTableReviewBinding?) {
    if (review == null) return
    val matched = commentsMatchingDiffRow(review.comments, review.filePath, row)
    if (matched.isNotEmpty()) {
        InlineDiffCommentRowList(comments = matched, onEdit = review.onEditComment, onDelete = review.onDeleteComment)
    }
}

@Composable
internal fun InlineDiffCommentRowList(
    comments: List<InlineDiffComment>,
    onEdit: (InlineDiffComment) -> Unit,
    onDelete: (String) -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 8.dp, vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        comments.forEach { c ->
            Surface(
                shape = RoundedCornerShape(8.dp),
                color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.28f),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.45f)),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 5.dp),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Row(
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(
                                imageVector = Icons.Default.ChatBubbleOutline,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.primary,
                                modifier = Modifier.size(12.dp),
                            )
                            Text(
                                text = InlineDiffReviewLogic.formatAnchorLabel(c.side, c.lineStart, c.hunkHeader),
                                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                                color = MaterialTheme.colorScheme.primary,
                                fontWeight = FontWeight.SemiBold,
                            )
                        }
                        Row(horizontalArrangement = Arrangement.spacedBy(2.dp)) {
                            IconButton(onClick = { onEdit(c) }, modifier = Modifier.size(24.dp)) {
                                Icon(Icons.Default.Edit, contentDescription = "Edit comment", modifier = Modifier.size(14.dp))
                            }
                            IconButton(onClick = { onDelete(c.id) }, modifier = Modifier.size(24.dp)) {
                                Icon(Icons.Default.DeleteOutline, contentDescription = "Remove comment", modifier = Modifier.size(14.dp))
                            }
                        }
                    }
                    Text(
                        text = c.comment,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurface,
                    )
                }
            }
        }
    }
}

@Composable
internal fun InlineCommentEditorDialog(
    anchor: InlineDiffAnchor,
    existing: InlineDiffComment?,
    onSave: (String) -> Unit,
    onDelete: (() -> Unit)?,
    onDismiss: () -> Unit,
) {
    var draft by remember(anchor, existing?.id) { mutableStateOf(existing?.comment.orEmpty()) }
    val locLabel = "${anchor.path} · ${InlineDiffReviewLogic.formatAnchorLabel(anchor.side, anchor.lineStart, anchor.hunkHeader)}"
    AlertDialog(
        onDismissRequest = onDismiss,
        title = {
            Text(
                text = if (existing != null) "Edit review comment" else "Add review comment",
                style = MaterialTheme.typography.titleMedium,
            )
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = locLabel,
                    style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                    color = MaterialTheme.colorScheme.primary,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                if (anchor.codeSnippet.isNotBlank() && anchor.side != InlineDiffSide.HUNK) {
                    Surface(
                        shape = RoundedCornerShape(6.dp),
                        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.65f),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            text = anchor.codeSnippet,
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 5.dp),
                        )
                    }
                }
                OutlinedTextField(
                    value = draft,
                    onValueChange = { draft = it },
                    placeholder = { Text("Write a review note for the agent…") },
                    minLines = 2,
                    maxLines = 5,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = {
            Button(
                onClick = { if (draft.isNotBlank()) onSave(draft) },
                enabled = draft.isNotBlank(),
            ) {
                Text(if (existing != null) "Update" else "Save")
            }
        },
        dismissButton = {
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                if (onDelete != null) {
                    TextButton(onClick = onDelete) { Text("Delete") }
                }
                TextButton(onClick = onDismiss) { Text("Cancel") }
            }
        },
    )
}

@Composable
internal fun InlineReviewSummaryBarHost(
    actions: InlineDiffReviewActions?,
    onOpenFile: ((String) -> Unit)?,
) {
    if (actions == null || actions.comments.isEmpty()) return
    InlineReviewSummaryBar(
        comments = actions.comments,
        onOpenFile = onOpenFile,
        onRemoveComment = actions.onRemoveComment,
        onClearAll = actions.onClearComments,
        onSendReview = { actions.onSendReview() },
    )
}

@Composable
internal fun InlineReviewSummaryBar(
    comments: List<InlineDiffComment>,
    onOpenFile: ((String) -> Unit)?,
    onRemoveComment: (String) -> Unit,
    onClearAll: () -> Unit,
    onSendReview: () -> Unit,
) {
    if (comments.isEmpty()) return
    var expanded by remember { mutableStateOf(false) }
    val fileCount = remember(comments) { comments.map { it.path }.distinct().size }
    Surface(
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.85f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.45f)),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { expanded = !expanded }
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier.weight(1f),
                ) {
                    Icon(
                        imageVector = if (expanded) Icons.Default.ExpandMore else Icons.Default.ExpandLess,
                        contentDescription = if (expanded) "Collapse review comments" else "Expand review comments",
                        modifier = Modifier.size(18.dp),
                    )
                    Text(
                        text = "${comments.size} comment${if (comments.size == 1) "" else "s"} · $fileCount file${if (fileCount == 1) "" else "s"}",
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    TextButton(onClick = onClearAll) { Text("Clear") }
                    Button(onClick = onSendReview) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Filled.Send,
                            contentDescription = null,
                            modifier = Modifier.size(14.dp),
                        )
                        Text("Send review", modifier = Modifier.padding(start = 5.dp))
                    }
                }
            }
            if (expanded) {
                HorizontalDivider()
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 180.dp)
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 12.dp, vertical = 6.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    comments.forEach { c ->
                        QueuedReviewCommentItem(
                            comment = c,
                            onJump = onOpenFile?.let { cb -> { cb(c.path) } },
                            onDelete = { onRemoveComment(c.id) },
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun SingleDiffPreviewCard(
    preview: FilePreviewUi,
    onLoadDiffContext: DiffContextLoader?,
    reviewActions: InlineDiffReviewActions? = null,
) {
    val singleSections = remember(preview.content, preview.highlight) {
        splitUnifiedDiffByFile(preview.content, preview.highlight)
    }
    if (singleSections.isNotEmpty()) {
        val first = singleSections.first()
        Surface(
            shape = MaterialTheme.shapes.medium,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.fillMaxWidth(),
        ) {
            StructuredDiffTable(
                patch = first.patch,
                highlight = first.highlight,
                expandTarget = resolveSingleDiffExpandTarget(preview.path, first, isTruncated = preview.truncated),
                onLoadContext = onLoadDiffContext,
                filePath = preview.path.ifBlank { first.path },
                reviewActions = reviewActions,
            )
        }
    } else {
        CodeBlockCard(
            language = "diff",
            code = preview.content.ifBlank { "(empty)" },
            syntaxHint = preview.path,
            precomputedHighlight = preview.highlight,
            isDiff = true,
        )
    }
}
