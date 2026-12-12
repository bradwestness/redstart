package cc.westness.redstart

/**
 * Resolved media file target from a tool call (e.g., `read_file` on an image/audio/video/PDF).
 */
internal data class ToolMediaTarget(
    val fetchCwd: String,
    val fetchPath: String,
    val fileName: String,
    val mimeType: String,
    val isRenderableImage: Boolean,
    val badgeLabel: String,
    val fallbackCandidates: List<Pair<String, String>> = emptyList(),
) {
    val allCandidates: List<Pair<String, String>>
        get() = buildList {
            add(fetchCwd to fetchPath)
            fallbackCandidates.forEach { if (it !in this) add(it) }
        }
}

private val BINARY_MIME_REGEX =
    Regex("""showing binary file of type\s+([a-z0-9.+-]+/[a-z0-9.+-]+)""", RegexOption.IGNORE_CASE)
private val TITLE_PREFIX_REGEX =
    Regex("""^(?:file|read|view|write|edit|open)\s+""", RegexOption.IGNORE_CASE)
private val DETAIL_PATH_LINE_REGEX =
    Regex("""^\s*(?:path|file|filepath)\s*:\s*(.+?)\s*$""", RegexOption.IGNORE_CASE)
private val SEND_FILE_CMD_REGEX =
    Regex("""(?:^|[\s;&|])(?:mcp__redstart_server_)?send_file_to_phone\b""", RegexOption.IGNORE_CASE)
private val SHELL_TOKEN_REGEX = Regex(""""([^"]*)"|'([^']*)'|([^\s;|&]+)""")
private val NON_SEND_FILE_KINDS = setOf("edit", "write", "delete", "search", "move")
private val SEND_FILE_VALUE_FLAGS = setOf("--label", "--taildrop-target", "--taildrop_target")
private val TRAILING_RANGE_REGEX =
    Regex("""\s*\((?:lines?\s+\d+[^)]*)\)$|:\d+(?:-\d+)?$""", RegexOption.IGNORE_CASE)

private val RENDERABLE_IMAGE_MIMES = setOf(
    "image/png",
    "image/jpeg",
    "image/jpg",
    "image/webp",
    "image/gif",
    "image/bmp",
    "image/x-icon",
    "image/vnd.microsoft.icon",
    "image/heic",
    "image/heif",
    "image/avif",
)

private val EXT_TO_MIME = mapOf(
    "png" to "image/png",
    "jpg" to "image/jpeg",
    "jpeg" to "image/jpeg",
    "webp" to "image/webp",
    "gif" to "image/gif",
    "bmp" to "image/bmp",
    "ico" to "image/x-icon",
    "heic" to "image/heic",
    "heif" to "image/heif",
    "avif" to "image/avif",
    "svg" to "image/svg+xml",
    "mp3" to "audio/mpeg",
    "wav" to "audio/wav",
    "ogg" to "audio/ogg",
    "m4a" to "audio/mp4",
    "flac" to "audio/flac",
    "mp4" to "video/mp4",
    "webm" to "video/webm",
    "mov" to "video/quicktime",
    "pdf" to "application/pdf",
)

private fun mimeFromExtension(path: String): String? {
    val ext = path.substringAfterLast('/', path).substringAfterLast('.', "").lowercase()
    return EXT_TO_MIME[ext]
}

private fun badgeForMedia(mimeType: String, fileName: String): String {
    val ext = fileName.substringAfterLast('.', "").uppercase()
    if (ext.length in 2..5 && ext.all { it.isLetterOrDigit() }) {
        return if (ext == "JPEG") "JPG" else ext
    }
    return when {
        mimeType == "image/jpeg" || mimeType == "image/jpg" -> "JPG"
        mimeType == "image/png" -> "PNG"
        mimeType == "image/webp" -> "WEBP"
        mimeType == "image/gif" -> "GIF"
        mimeType == "application/pdf" -> "PDF"
        mimeType.startsWith("image/") -> "IMG"
        mimeType.startsWith("audio/") -> "AUDIO"
        mimeType.startsWith("video/") -> "VIDEO"
        else -> "MEDIA"
    }
}

internal fun normalizePosixPath(path: String): String {
    val normalized = path.replace('\\', '/')
    val isAbs = normalized.startsWith("/")
    val stack = ArrayDeque<String>()
    for (seg in normalized.split('/')) {
        when (seg) {
            "", "." -> continue
            ".." -> {
                if (stack.isNotEmpty() && stack.last() != "..") {
                    stack.removeLast()
                } else if (!isAbs) {
                    stack.addLast("..")
                }
            }
            else -> stack.addLast(seg)
        }
    }
    val joined = stack.joinToString("/")
    return if (isAbs) "/$joined" else joined
}

private fun splitDirAndName(norm: String): Pair<String, String>? {
    val slash = norm.lastIndexOf('/')
    if (slash < 0 || slash == norm.lastIndex) return null
    val dir = if (slash == 0) "/" else norm.substring(0, slash)
    return dir to norm.substring(slash + 1)
}

private fun tokenizeShellArgs(rest: String): List<String> {
    val cut = rest.indexOfFirst { it == ';' || it == '|' || it == '&' }
    val segment = if (cut >= 0) rest.substring(0, cut) else rest
    return SHELL_TOKEN_REGEX.findAll(segment).map { m ->
        m.groupValues[1].ifEmpty { m.groupValues[2].ifEmpty { m.groupValues[3] } }
    }.toList()
}

private fun parseSendFileCommandArgs(text: String): Pair<String, String?>? {
    val match = SEND_FILE_CMD_REGEX.find(text) ?: return null
    val tokens = tokenizeShellArgs(text.substring(match.range.last + 1))
    var pathVal = ""
    var cwdVal: String? = null
    var idx = 0
    while (idx < tokens.size) {
        val tok = tokens[idx]
        when {
            tok == "--path" && idx + 1 < tokens.size -> pathVal = tokens[++idx]
            tok.startsWith("--path=") -> pathVal = tok.removePrefix("--path=")
            tok == "--cwd" && idx + 1 < tokens.size -> cwdVal = tokens[++idx]
            tok.startsWith("--cwd=") -> cwdVal = tok.removePrefix("--cwd=")
            tok in SEND_FILE_VALUE_FLAGS && idx + 1 < tokens.size -> idx++
            tok.startsWith("-") -> Unit
            pathVal.isEmpty() -> pathVal = tok
        }
        idx++
    }
    val clean = pathVal.trim('"', '\'', '`', ' ')
    return clean.takeIf { it.isNotEmpty() }?.let { it to cwdVal?.trim()?.ifEmpty { null } }
}

private fun extractDetailPathCandidate(detail: String?): String? =
    detail?.lineSequence()
        ?.take(12)
        ?.firstNotNullOfOrNull { line ->
            DETAIL_PATH_LINE_REGEX.matchEntire(line)?.groupValues?.getOrNull(1)
                ?.trim('"', '\'', '`', ' ')
                ?.takeIf { it.isNotEmpty() }
        }

private fun selectRawMediaPath(
    title: String,
    detail: String?,
    hasBinaryBanner: Boolean,
    sendFilePath: String?,
    isSendFile: Boolean,
): String? {
    val titleCandidate = if (isSendFile) {
        ""
    } else {
        TITLE_PREFIX_REGEX.replaceFirst(title.trim(), "")
            .let { TRAILING_RANGE_REGEX.replaceFirst(it.trim(), "") }
            .trim('"', '\'', '`', ' ')
    }
    val detailCandidate = sendFilePath ?: extractDetailPathCandidate(detail)
    return when {
        titleCandidate.isNotEmpty() && mimeFromExtension(titleCandidate) != null -> titleCandidate
        detailCandidate != null && mimeFromExtension(detailCandidate) != null -> detailCandidate
        hasBinaryBanner && titleCandidate.isNotBlank() && !titleCandidate.contains(' ') -> titleCandidate
        hasBinaryBanner && !detailCandidate.isNullOrBlank() -> detailCandidate
        else -> null
    }
}

private fun isSupportedBannerMime(mime: String): Boolean =
    mime.startsWith("image/") ||
        mime.startsWith("audio/") ||
        mime.startsWith("video/") ||
        mime == "application/pdf"

private fun resolveParentTraversalTarget(
    cleanRaw: String,
    sessionCwd: String,
    fallbacks: MutableList<Pair<String, String>>,
): Triple<String, String, String>? {
    val baseCwd = sessionCwd.trim()
    if (baseCwd.isBlank()) return null
    val (dir, name) = splitDirAndName(normalizePosixPath("$baseCwd/$cleanRaw")) ?: return null
    val parentBase = normalizePosixPath("$baseCwd/..")
    if (parentBase != baseCwd) {
        val alt = splitDirAndName(normalizePosixPath("$parentBase/$cleanRaw"))
        if (alt != null && (alt.first != dir || alt.second != name)) {
            fallbacks.add(alt)
        }
    }
    return Triple(dir, name, name)
}

private fun resolveRelativeTarget(
    cleanRaw: String,
    sessionCwd: String,
    fallbacks: MutableList<Pair<String, String>>,
): Triple<String, String, String>? {
    val baseCwd = sessionCwd.trim().trimEnd('/')
    if (baseCwd.isBlank()) return null
    val rel = normalizePosixPath(cleanRaw).trimStart('/')
    if (rel.isBlank() || rel == "." || rel.startsWith("..")) return null
    val name = rel.substringAfterLast('/')
    val cwdBaseName = baseCwd.substringAfterLast('/')
    if (cwdBaseName.isNotEmpty() && rel.startsWith("$cwdBaseName/")) {
        val stripped = rel.removePrefix("$cwdBaseName/")
        if (stripped.isNotBlank()) fallbacks.add(baseCwd to stripped)
    }
    val parentBase = baseCwd.substringBeforeLast('/', "")
    if (parentBase.isNotEmpty() && parentBase != baseCwd) {
        fallbacks.add(parentBase to rel)
    }
    return Triple(baseCwd, rel, name)
}

private fun resolveSendFileInvocation(title: String, kindLow: String, detail: String?): Triple<Boolean, String?, String?> {
    if (kindLow in NON_SEND_FILE_KINDS) return Triple(false, null, null)
    val firstDetailLine = detail?.lineSequence()?.firstOrNull { it.isNotBlank() }.orEmpty()
    val parsed = parseSendFileCommandArgs(title) ?: parseSendFileCommandArgs(firstDetailLine)
    val isSendFile = parsed != null || SEND_FILE_CMD_REGEX.containsMatchIn(title)
    return Triple(isSendFile, parsed?.first, parsed?.second)
}

internal fun resolveToolMediaTarget(
    title: String,
    kind: String?,
    detail: String?,
    sessionCwd: String,
): ToolMediaTarget? {
    val detailMime = detail?.let { BINARY_MIME_REGEX.find(it)?.groupValues?.getOrNull(1)?.lowercase() }
    val kindLow = kind?.lowercase().orEmpty()
    val (isSendFile, sendFilePath, sendFileCwd) = resolveSendFileInvocation(title, kindLow, detail)
    val effectiveCwd = sendFileCwd ?: sessionCwd
    val rawPath = selectRawMediaPath(title, detail, detailMime != null, sendFilePath, isSendFile)
        ?: return null
    val inferredMime = mimeFromExtension(rawPath)
    val isReadLike = isSendFile || kindLow == "read" || TITLE_PREFIX_REGEX.containsMatchIn(title.trim())
    val mimeType = when {
        detailMime != null && isSupportedBannerMime(detailMime) -> detailMime
        isReadLike && inferredMime != null -> inferredMime
        else -> return null
    }
    val cleanRaw = rawPath.replace('\\', '/')
    val fallbacks = mutableListOf<Pair<String, String>>()
    val resolved = when {
        cleanRaw.startsWith("/") -> splitDirAndName(normalizePosixPath(cleanRaw))?.let { (d, n) -> Triple(d, n, n) }
        cleanRaw.split('/').any { it == ".." } -> resolveParentTraversalTarget(cleanRaw, effectiveCwd, fallbacks)
        else -> resolveRelativeTarget(cleanRaw, effectiveCwd, fallbacks)
    } ?: return null

    return ToolMediaTarget(
        fetchCwd = resolved.first,
        fetchPath = resolved.second,
        fileName = resolved.third,
        mimeType = mimeType,
        isRenderableImage = mimeType in RENDERABLE_IMAGE_MIMES,
        badgeLabel = badgeForMedia(mimeType, resolved.third),
        fallbackCandidates = fallbacks,
    )
}
