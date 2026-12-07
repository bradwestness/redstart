package cc.westness.redstart

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.border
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
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import uniffi.redstart_core.SlashCommandInfo

internal data class ActiveFileMention(
    val start: Int,
    val end: Int,
    val query: String,
)

internal data class FileMentionSuggestion(
    val path: String,
    val fileName: String,
    val parentDir: String,
    val gitStatus: String?,
)

private fun isMentionBoundary(ch: Char?): Boolean =
    ch == null || ch.isWhitespace() || ch == '(' || ch == '[' || ch == '"' || ch == '\''

internal fun findActiveFileMention(
    promptInput: String,
    caret: Int = promptInput.length,
): ActiveFileMention? {
    val pos = caret.coerceIn(0, promptInput.length)
    var i = pos - 1
    while (i >= 0 && !promptInput[i].isWhitespace()) {
        if (promptInput[i] == '@') {
            val prev = if (i > 0) promptInput[i - 1] else null
            if (!isMentionBoundary(prev)) return null
            val query = promptInput.substring(i + 1, pos)
            if ('@' in query) return null
            return ActiveFileMention(start = i, end = pos, query = query)
        }
        i -= 1
    }
    return null
}

private fun isFuzzySubsequence(needle: String, haystack: String): Boolean {
    var ni = 0
    for (ch in haystack) {
        if (ni < needle.length && ch == needle[ni]) {
            ni += 1
        }
    }
    return ni == needle.length
}

private fun fileMatchTier(query: String, pathLow: String, baseLow: String, isDirty: Boolean): Int {
    if (query.isEmpty()) return if (isDirty) 0 else 1
    return when {
        baseLow.startsWith(query) -> 0
        baseLow.contains(query) -> 1
        pathLow.startsWith(query) -> 2
        pathLow.contains(query) -> 3
        query.length >= 2 && isFuzzySubsequence(query, pathLow) -> 4
        else -> -1
    }
}

internal fun filterWorkspaceFileMentions(
    query: String,
    files: List<String>,
    dirtyFiles: Map<String, String> = emptyMap(),
    extraFiles: List<String> = emptyList(),
    limit: Int = 10,
): List<FileMentionSuggestion> {
    val q = query.trim().lowercase()
    val pool = LinkedHashSet<String>()
    for (raw in files) {
        val norm = raw.replace('\\', '/').trimStart('/')
        if (norm.isNotEmpty()) pool.add(norm)
    }
    for (raw in extraFiles) {
        val norm = raw.replace('\\', '/').trimStart('/')
        if (norm.isNotEmpty()) pool.add(norm)
    }
    for (dirty in dirtyFiles.keys) {
        val norm = dirty.replace('\\', '/').trimStart('/')
        if (norm.isNotEmpty()) pool.add(norm)
    }

    data class Ranked(
        val suggestion: FileMentionSuggestion,
        val tier: Int,
        val dirtyRank: Int,
    )

    val ranked = buildList {
        for (path in pool) {
            val low = path.lowercase()
            val slash = path.lastIndexOf('/')
            val baseLow = if (slash >= 0) low.substring(slash + 1) else low
            val status = dirtyFiles[path]
            val tier = fileMatchTier(q, low, baseLow, status != null)
            if (tier >= 0) {
                add(
                    Ranked(
                        suggestion = FileMentionSuggestion(
                            path = path,
                            fileName = if (slash >= 0) path.substring(slash + 1) else path,
                            parentDir = if (slash >= 0) path.substring(0, slash + 1) else "",
                            gitStatus = status,
                        ),
                        tier = tier,
                        dirtyRank = if (status != null) 0 else 1,
                    ),
                )
            }
        }
    }
    return ranked
        .sortedWith(
            compareBy<Ranked> { it.tier }
                .thenBy { it.dirtyRank }
                .thenBy { it.suggestion.path.length }
                .thenBy { it.suggestion.path },
        )
        .take(limit)
        .map { it.suggestion }
}

internal fun applyFileMention(
    promptInput: String,
    mention: ActiveFileMention,
    selectedPath: String,
): String {
    val before = promptInput.substring(0, mention.start)
    val after = promptInput.substring(mention.end)
    val spacer = if (after.startsWith(' ')) "" else " "
    return "$before@$selectedPath$spacer$after"
}

internal fun filterSlashCommands(
    promptInput: String,
    commands: List<SlashCommandInfo>,
): List<SlashCommandInfo> {
    if (!promptInput.startsWith("/") || promptInput.contains(' ') || promptInput.contains('\n')) {
        return emptyList()
    }
    val query = promptInput.trim().lowercase()
    val normalized = commands.mapNotNull { cmd ->
        val trimmed = cmd.name.trim()
        if (trimmed.isEmpty()) {
            null
        } else {
            val withSlash = if (trimmed.startsWith("/")) trimmed else "/$trimmed"
            cmd.copy(name = withSlash)
        }
    }
    val prefixMatches = normalized.filter { it.name.lowercase().startsWith(query) }
    val substringMatches = normalized.filter {
        val low = it.name.lowercase()
        !low.startsWith(query) && low.contains(query.removePrefix("/"))
    }
    return prefixMatches + substringMatches
}

@Composable
internal fun ComposerAutocompletePopup(
    promptInput: String,
    slashCommands: List<SlashCommandInfo>,
    workspaceFiles: List<String>,
    gitStatus: GitStatusUi?,
    serverUrl: String,
    token: String?,
    cwd: String,
    onUpdateDraft: (String) -> Unit,
) {
    val mergedCommands = remember(slashCommands) { mergeSlashCommands(slashCommands) }
    val filteredCommands = remember(promptInput, mergedCommands) {
        filterSlashCommands(promptInput, mergedCommands)
    }
    val activeMention = remember(promptInput, filteredCommands) {
        if (filteredCommands.isNotEmpty()) null else findActiveFileMention(promptInput)
    }
    val dirtyMap = remember(gitStatus) {
        gitStatus?.files?.associate { it.path.replace('\\', '/') to it.status.trim() }.orEmpty()
    }
    val hostKey = remember(serverUrl) { ServerUrlResolver.canonicalHostBaseUrl(serverUrl) }
    var remoteFiles by remember(hostKey, cwd) { mutableStateOf<List<String>>(emptyList()) }
    var remoteQuery by remember(hostKey, cwd) { mutableStateOf("") }

    val localMatches = remember(activeMention?.query, workspaceFiles, dirtyMap, remoteFiles, remoteQuery) {
        val mention = activeMention ?: return@remember emptyList()
        val extra = if (remoteQuery == mention.query.trim()) remoteFiles else emptyList()
        filterWorkspaceFileMentions(mention.query, workspaceFiles, dirtyMap, extra)
    }

    LaunchedEffect(activeMention?.query, cwd, serverUrl) {
        val q = activeMention?.query?.trim().orEmpty()
        if (q.length < 2 || serverUrl.isBlank() || localMatches.size >= 8) return@LaunchedEffect
        delay(140)
        val fetched = withContext(Dispatchers.IO) {
            WorkspaceClient.fetchFiles(serverUrl, token, cwd, q)
        }
        if (fetched != null) {
            remoteQuery = q
            remoteFiles = fetched
        }
    }

    AnimatedVisibility(
        visible = filteredCommands.isNotEmpty() || (activeMention != null && localMatches.isNotEmpty()),
        enter = RedstartMotion.panelEnter(),
        exit = RedstartMotion.panelExit(),
    ) {
        if (filteredCommands.isNotEmpty()) {
            SlashCommandsPopupList(
                commands = filteredCommands.take(10),
                onSelect = { cmd -> onUpdateDraft("${cmd.name} ") },
            )
        } else if (activeMention != null && localMatches.isNotEmpty()) {
            FileMentionsPopupList(
                suggestions = localMatches,
                onSelect = { item ->
                    onUpdateDraft(applyFileMention(promptInput, activeMention, item.path))
                },
            )
        }
    }
}

@Composable
private fun SlashCommandsPopupList(
    commands: List<SlashCommandInfo>,
    onSelect: (SlashCommandInfo) -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.surface,
        shape = MaterialTheme.shapes.medium,
        tonalElevation = 4.dp,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier
                .heightIn(max = 220.dp)
                .verticalScroll(rememberScrollState())
                .padding(vertical = 4.dp),
        ) {
            commands.forEach { cmd ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { onSelect(cmd) }
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = cmd.name,
                        style = MaterialTheme.typography.bodySmall.copy(
                            fontFamily = FontFamily.Monospace,
                            fontWeight = FontWeight.SemiBold,
                        ),
                        color = MaterialTheme.colorScheme.primary,
                    )
                    if (cmd.description.isNotBlank()) {
                        Text(
                            text = cmd.description,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun FileMentionsPopupList(
    suggestions: List<FileMentionSuggestion>,
    onSelect: (FileMentionSuggestion) -> Unit,
) {
    Surface(
        color = MaterialTheme.colorScheme.surface,
        shape = MaterialTheme.shapes.medium,
        tonalElevation = 4.dp,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier
                .heightIn(max = 220.dp)
                .verticalScroll(rememberScrollState())
                .padding(vertical = 4.dp),
        ) {
            suggestions.forEach { item ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { onSelect(item) }
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Description,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(15.dp),
                    )
                    Text(
                        text = item.fileName,
                        style = MaterialTheme.typography.bodySmall.copy(
                            fontFamily = FontFamily.Monospace,
                            fontWeight = FontWeight.SemiBold,
                        ),
                        color = MaterialTheme.colorScheme.primary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (item.parentDir.isNotEmpty()) {
                        Text(
                            text = item.parentDir,
                            style = MaterialTheme.typography.labelSmall.copy(
                                fontFamily = FontFamily.Monospace,
                            ),
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    }
                    if (!item.gitStatus.isNullOrBlank()) {
                        val badgeShape = RoundedCornerShape(4.dp)
                        Text(
                            text = item.gitStatus,
                            style = MaterialTheme.typography.labelSmall.copy(
                                fontFamily = FontFamily.Monospace,
                                fontSize = 10.sp,
                            ),
                            color = MaterialTheme.colorScheme.primary,
                            modifier = Modifier
                                .clip(badgeShape)
                                .background(MaterialTheme.colorScheme.primary.copy(alpha = 0.16f))
                                .border(
                                    0.5.dp,
                                    MaterialTheme.colorScheme.primary.copy(alpha = 0.45f),
                                    badgeShape,
                                )
                                .padding(horizontal = 5.dp, vertical = 1.dp),
                        )
                    }
                }
            }
        }
    }
}
