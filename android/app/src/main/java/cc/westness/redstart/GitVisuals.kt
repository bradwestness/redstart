package cc.westness.redstart

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlin.math.max
import kotlin.math.roundToInt

internal enum class GitChangeKind {
    ADDED,
    DELETED,
    RENAMED,
    MODIFIED,
    CLEAN,
}

internal fun classifyGitStatus(status: String?): GitChangeKind {
    val s = status?.trim()?.uppercase().orEmpty()
    return when {
        s.isEmpty() -> GitChangeKind.CLEAN
        s == "DELETED" || s.contains('D') -> GitChangeKind.DELETED
        s == "RENAMED" || s.contains('R') || s.contains('C') -> GitChangeKind.RENAMED
        s == "ADDED" || s.contains('A') || s.contains('?') -> GitChangeKind.ADDED
        else -> GitChangeKind.MODIFIED
    }
}

internal fun gitStatusLabel(status: String?): String {
    if (status?.trim() == "??") return "Untracked"
    return when (classifyGitStatus(status)) {
        GitChangeKind.ADDED -> "Added"
        GitChangeKind.DELETED -> "Deleted"
        GitChangeKind.RENAMED -> "Renamed"
        GitChangeKind.MODIFIED -> "Modified"
        GitChangeKind.CLEAN -> "File"
    }
}

internal fun gitChangeIcon(kind: GitChangeKind): ImageVector = when (kind) {
    GitChangeKind.ADDED -> FilePlusIcon
    GitChangeKind.DELETED -> FileMinusIcon
    GitChangeKind.RENAMED -> FileInputIcon
    GitChangeKind.MODIFIED -> FileDiffIcon
    GitChangeKind.CLEAN -> FileCleanIcon
}

internal fun gitChangeColor(kind: GitChangeKind, isDark: Boolean, cleanColor: Color): Color = when (kind) {
    GitChangeKind.ADDED -> if (isDark) Color(0xFF4ADE80) else Color(0xFF1A7F37)
    GitChangeKind.DELETED -> if (isDark) Color(0xFFF87171) else Color(0xFFCF222E)
    GitChangeKind.MODIFIED -> if (isDark) Color(0xFFFBBF24) else Color(0xFF9A6700)
    GitChangeKind.RENAMED -> if (isDark) Color(0xFF60A5FA) else Color(0xFF0969DA)
    GitChangeKind.CLEAN -> cleanColor
}

/** Splits a workspace-relative path into `(dirWithoutTrailingSlash?, fileName)`. */
internal fun splitLeadingPath(raw: String): Pair<String?, String> {
    val norm = raw.replace('\\', '/').trimStart('/')
    val slash = norm.lastIndexOf('/')
    return if (slash > 0 && slash < norm.length - 1) {
        norm.substring(0, slash) to norm.substring(slash + 1)
    } else {
        null to norm
    }
}

/** Computes `(greenBlocks, redBlocks, neutralBlocks)` summing to 5 for a diffstat bar. */
internal fun diffstatFiveBlocks(added: Int, removed: Int): Triple<Int, Int, Int> {
    val a = added.coerceAtLeast(0)
    val r = removed.coerceAtLeast(0)
    val total = a.toLong() + r.toLong()
    return when {
        total == 0L -> Triple(0, 0, 5)
        a > 0 && r == 0 -> Triple(5, 0, 0)
        r > 0 && a == 0 -> Triple(0, 5, 0)
        else -> {
            val green = ((a.toDouble() / total.toDouble()) * 5.0).roundToInt().coerceIn(1, 4)
            Triple(green, 5 - green, 0)
        }
    }
}

internal fun inferToolDiffStatus(added: Int, removed: Int, detail: String?): String {
    val head = detail.orEmpty().lineSequence().take(16).toList()
    if (head.any { it.startsWith("deleted file mode ") || (it.startsWith("+++ ") && it.contains("/dev/null")) }) {
        return "D"
    }
    if (head.any { it.startsWith("new file mode ") || (it.startsWith("--- ") && it.contains("/dev/null")) }) {
        return "A"
    }
    return when {
        removed > 0 && added == 0 -> "D"
        added > 0 && removed == 0 -> "A"
        else -> "M"
    }
}

private val GIT_DIFF_BOUNDARY_AB_REGEX = Regex("^a/(.+?) b/(.+)$")

/**
 * Extracts the destination path from the remainder after `"diff --git "`.
 * Checks symmetric `a/<X> b/<X>` and noprefix `<X> <X>` forms before falling back to regex so
 * paths containing `" b/"` (e.g. `docs/part b/spec.md`) parse accurately.
 */
internal fun parseGitDiffBoundaryPath(rest: String): String {
    if (rest.startsWith("a/") && rest.length >= 7 && (rest.length - 5) % 2 == 0) {
        val pathLen = (rest.length - 5) / 2
        if (rest.regionMatches(2 + pathLen, " b/", 0, 3)) {
            val left = rest.substring(2, 2 + pathLen)
            val right = rest.substring(5 + pathLen)
            if (left == right) return left
        }
    }
    GIT_DIFF_BOUNDARY_AB_REGEX.find(rest)?.groupValues?.getOrNull(2)?.let { return it }
    if (rest.length >= 3 && (rest.length - 1) % 2 == 0) {
        val mid = (rest.length - 1) / 2
        if (rest[mid] == ' ') {
            val left = rest.substring(0, mid)
            val right = rest.substring(mid + 1)
            if (left == right) return left
        }
    }
    return rest.trim()
}

/**
 * Returns true only when [path] appears in [gitStatus] and EVERY matching record is deleted
 * (so `git rm --cached`, which emits both `D` and `??`, is treated as present on disk).
 */
internal fun isPathDeletedInGitStatus(gitStatus: GitStatusUi?, path: String): Boolean {
    val norm = path.replace('\\', '/')
    val matches = gitStatus?.files?.filter { it.path.replace('\\', '/') == norm }.orEmpty()
    return matches.isNotEmpty() && matches.all { classifyGitStatus(it.status) == GitChangeKind.DELETED }
}

internal fun hasGitChangesForPath(gitStatus: GitStatusUi?, path: String): Boolean {
    val norm = path.replace('\\', '/')
    return gitStatus?.files?.any { it.path.replace('\\', '/') == norm } == true
}

/**
 * Maps normalized workspace paths to their representative git status, preferring non-deleted
 * statuses when multiple records share the same path (e.g. `D` + `??` from `git rm --cached`).
 */
internal fun resolveGitStatusByPath(gitStatus: GitStatusUi?): Map<String, String> {
    val out = LinkedHashMap<String, String>()
    for (file in gitStatus?.files.orEmpty()) {
        val norm = file.path.replace('\\', '/')
        val status = file.status.trim()
        val prev = out[norm]
        if (
            prev == null ||
            classifyGitStatus(prev) == GitChangeKind.DELETED ||
            classifyGitStatus(status) != GitChangeKind.DELETED
        ) {
            out[norm] = status
        }
    }
    return out
}

@Composable
internal fun GitFileStatusIcon(
    status: String?,
    modifier: Modifier = Modifier,
    size: Dp = 16.dp,
) {
    val kind = classifyGitStatus(status)
    val isDark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val tint = gitChangeColor(kind, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    Icon(
        imageVector = gitChangeIcon(kind),
        contentDescription = gitStatusLabel(status),
        tint = tint,
        modifier = modifier.size(size),
    )
}

@Composable
internal fun ToolDiffStatsBadge(
    added: Int,
    removed: Int,
    detail: String?,
    modifier: Modifier = Modifier,
) {
    val status = inferToolDiffStatus(added, removed, detail)
    val isDark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val addColor = gitChangeColor(GitChangeKind.ADDED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    val delColor = gitChangeColor(GitChangeKind.DELETED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    Row(
        modifier = modifier,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        GitFileStatusIcon(status = status, size = 14.dp)
        if (added > 0) {
            Text(
                text = "+$added",
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                color = addColor,
            )
        }
        if (removed > 0) {
            Text(
                text = "-$removed",
                style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                color = delColor,
            )
        }
    }
}

@Composable
internal fun DiffStatBlocks(
    added: Int,
    removed: Int,
    modifier: Modifier = Modifier,
) {
    val (green, red, neutral) = diffstatFiveBlocks(added, removed)
    val isDark = MaterialTheme.colorScheme.surface.luminance() < 0.5f
    val addColor = gitChangeColor(GitChangeKind.ADDED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    val delColor = gitChangeColor(GitChangeKind.DELETED, isDark, MaterialTheme.colorScheme.onSurfaceVariant)
    val mutColor = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.32f)
    val shape = RoundedCornerShape(1.5.dp)
    Row(
        modifier = modifier,
        horizontalArrangement = Arrangement.spacedBy(2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        repeat(green) { Box(Modifier.size(7.dp).clip(shape).background(addColor)) }
        repeat(red) { Box(Modifier.size(7.dp).clip(shape).background(delColor)) }
        repeat(neutral) { Box(Modifier.size(7.dp).clip(shape).background(mutColor)) }
    }
}

/**
 * Displays a file path with filename-first viewport pinning: the filename is measured first at
 * full priority, and any leading directory prefix occupies the remaining width using start-ellipsis
 * (`…/cc/westness/redstart/`) so the filename is never pushed off-screen.
 */
@Composable
internal fun LeadingTruncatedPathText(
    path: String,
    modifier: Modifier = Modifier,
    isDeleted: Boolean = false,
) {
    val (dir, name) = splitLeadingPath(path)
    val deco = if (isDeleted) TextDecoration.LineThrough else TextDecoration.None
    val alpha = if (isDeleted) 0.72f else 1f
    val nameStyle = MaterialTheme.typography.bodySmall.copy(
        fontFamily = FontFamily.Monospace,
        fontWeight = FontWeight.Medium,
        textDecoration = deco,
    )
    val dirStyle = MaterialTheme.typography.bodySmall.copy(
        fontFamily = FontFamily.Monospace,
        textDecoration = deco,
    )
    if (dir == null) {
        Text(
            text = name,
            style = nameStyle,
            color = MaterialTheme.colorScheme.onSurface.copy(alpha = alpha),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = modifier,
        )
        return
    }
    Layout(
        modifier = modifier,
        content = {
            Text(
                text = name,
                style = nameStyle,
                color = MaterialTheme.colorScheme.onSurface.copy(alpha = alpha),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = "$dir/",
                style = dirStyle,
                color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = alpha),
                maxLines = 1,
                overflow = TextOverflow.StartEllipsis,
            )
        },
    ) { measurables, constraints ->
        val maxW = constraints.maxWidth
        val namePlaceable = measurables[0].measure(
            Constraints(minWidth = 0, maxWidth = maxW, minHeight = 0, maxHeight = constraints.maxHeight),
        )
        val remaining = (maxW - namePlaceable.width).coerceAtLeast(0)
        val minDirPx = 22.dp.roundToPx()
        val dirPlaceable = if (remaining >= minDirPx) {
            measurables[1].measure(
                Constraints(minWidth = 0, maxWidth = remaining, minHeight = 0, maxHeight = constraints.maxHeight),
            )
        } else {
            null
        }
        val totalW = ((dirPlaceable?.width ?: 0) + namePlaceable.width).coerceIn(constraints.minWidth, maxW)
        val totalH = max(dirPlaceable?.height ?: 0, namePlaceable.height)
            .coerceIn(constraints.minHeight, constraints.maxHeight)
        layout(totalW, totalH) {
            var x = 0
            if (dirPlaceable != null) {
                dirPlaceable.placeRelative(x, (totalH - dirPlaceable.height) / 2)
                x += dirPlaceable.width
            }
            namePlaceable.placeRelative(x, (totalH - namePlaceable.height) / 2)
        }
    }
}
