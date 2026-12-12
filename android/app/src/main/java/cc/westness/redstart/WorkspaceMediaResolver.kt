package cc.westness.redstart

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.util.LruCache
import androidx.compose.runtime.compositionLocalOf
import com.caverock.androidsvg.SVG
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLDecoder
import java.net.URLEncoder
import java.util.Locale
import kotlin.math.max
import kotlinx.coroutines.CancellationException

internal enum class WorkspaceMediaKind { IMAGE, SVG, AUDIO, VIDEO }

internal data class WorkspaceMediaTarget(
    val fetchCwd: String,
    val fetchPath: String,
    val fileName: String,
    val mimeType: String,
    val kind: WorkspaceMediaKind,
    val badgeLabel: String,
) {
    val cacheKey: String
        get() = "${kind.name}\u0000$fetchCwd\u0000$fetchPath"

    fun hostCacheKey(wsUrl: String): String = "${wsUrl.trim()}\u0000$cacheKey"
}

internal data class WorkspaceMediaContext(
    val wsUrl: String,
    val token: String?,
    val cwd: String,
    val onDownload: (path: String, cwd: String?) -> Unit,
)

internal val LocalWorkspaceMediaContext = compositionLocalOf<WorkspaceMediaContext?> { null }

private val DISALLOWED_MEDIA_SCHEMES = listOf(
    "http:", "https:", "mailto:", "data:", "javascript:", "blob:", "vbscript:",
)

private val GENERIC_SCHEME_REGEX = Regex("""^[a-zA-Z][a-zA-Z0-9+.-]*:""")

private const val MAX_SVG_RESPONSE_BYTES = 256 * 1024
private const val BITMAP_CACHE_MAX_KB = 16 * 1024

internal object WorkspaceMediaBitmapCache {
    private val cache = object : LruCache<String, Bitmap>(BITMAP_CACHE_MAX_KB) {
        override fun sizeOf(key: String, value: Bitmap): Int = max(1, value.byteCount / 1024)
    }

    fun get(key: String): Bitmap? = cache.get(key)

    fun put(key: String, bitmap: Bitmap) {
        cache.put(key, bitmap)
    }

    internal fun clearForTests() {
        cache.evictAll()
    }
}

internal fun workspaceMediaMimeFromPath(rawPath: String, stripQueryFragment: Boolean = true): String? {
    val clean = if (stripQueryFragment) rawPath.substringBefore('#').substringBefore('?').trim() else rawPath.trim()
    val name = clean.substringAfterLast('/').substringAfterLast('\\')
    val ext = name.substringAfterLast('.', "").lowercase(Locale.US)
    return when (ext) {
        "png" -> "image/png"
        "jpg", "jpeg" -> "image/jpeg"
        "webp" -> "image/webp"
        "gif" -> "image/gif"
        "bmp" -> "image/bmp"
        "ico" -> "image/x-icon"
        "avif" -> "image/avif"
        "heic" -> "image/heic"
        "heif" -> "image/heif"
        "svg" -> "image/svg+xml"
        "mp3" -> "audio/mpeg"
        "wav" -> "audio/wav"
        "ogg", "opus" -> "audio/ogg"
        "m4a" -> "audio/mp4"
        "aac" -> "audio/aac"
        "flac" -> "audio/flac"
        "mp4", "m4v" -> "video/mp4"
        "webm" -> "video/webm"
        "mov" -> "video/quicktime"
        else -> null
    }
}

private fun normalizeHomeAliasForMedia(path: String): String =
    path.replace(Regex("^/var/home/"), "/home/").trimEnd('/')

private fun unwrapAndValidateMediaUrl(rawUrl: String): String? {
    val trimmed = rawUrl.trim()
    if (trimmed.isEmpty() || trimmed.any { it.code < 0x20 }) return null
    val isBracketed = trimmed.startsWith("<") && trimmed.endsWith(">") && trimmed.length >= 2
    val u = if (isBracketed) trimmed.substring(1, trimmed.length - 1).trim() else trimmed
    val invalid = if (isBracketed) {
        u.any { it.code < 0x20 || it == '<' || it == '>' || (it.isWhitespace() && it != ' ') }
    } else {
        u.any { it.isWhitespace() }
    }
    return u.takeIf { it.isNotEmpty() && !invalid }
}

private fun decodeWorkspaceMediaUrl(rawUrl: String): Pair<String, Boolean>? {
    val u = unwrapAndValidateMediaUrl(rawUrl) ?: return null
    val low = u.lowercase(Locale.US)
    if (DISALLOWED_MEDIA_SCHEMES.any { low.startsWith(it) }) return null

    val stripped = when {
        low.startsWith("file:///") -> u.substring(7)
        GENERIC_SCHEME_REGEX.containsMatchIn(u) -> return null
        else -> u
    }.substringBefore('#').substringBefore('?')

    val decoded = runCatching {
        URLDecoder.decode(stripped.replace("+", "%2B"), "UTF-8")
    }.getOrDefault(stripped)
    if (decoded.isEmpty() || decoded.any { it.code < 0x20 }) return null
    return decoded to decoded.startsWith("/")
}

internal fun normalizeMediaCwdKey(cwd: String): String =
    normalizeHomeAliasForMedia(cwd.trim().replace('\\', '/'))

private fun buildWorkspaceMediaTarget(baseCwd: String, fetchPath: String, mimeType: String): WorkspaceMediaTarget {
    val fileName = fetchPath.substringAfterLast('/')
    val ext = fileName.substringAfterLast('.', "").uppercase(Locale.US)
    val badge = when {
        ext == "JPEG" -> "JPG"
        ext.length in 2..5 && ext.all { it.isLetterOrDigit() } -> ext
        else -> mimeType.substringBefore('/').uppercase(Locale.US)
    }
    val kind = when {
        mimeType == "image/svg+xml" -> WorkspaceMediaKind.SVG
        mimeType.startsWith("audio/") -> WorkspaceMediaKind.AUDIO
        mimeType.startsWith("video/") -> WorkspaceMediaKind.VIDEO
        else -> WorkspaceMediaKind.IMAGE
    }
    return WorkspaceMediaTarget(baseCwd, fetchPath, fileName, mimeType, kind, badge)
}

internal fun resolveMarkdownWorkspaceMedia(rawUrl: String, sessionCwd: String): WorkspaceMediaTarget? {
    val (decoded, isAbsolute) = decodeWorkspaceMediaUrl(rawUrl) ?: return null
    val mimeType = workspaceMediaMimeFromPath(decoded, stripQueryFragment = false) ?: return null
    val baseCwd = sessionCwd.trim()
    if (baseCwd.isEmpty()) return null
    val fetchPath = resolveContainedMediaFetchPath(decoded, isAbsolute, baseCwd) ?: return null
    return buildWorkspaceMediaTarget(baseCwd, fetchPath, mimeType)
}

internal fun resolveWorkspaceMediaFile(rawPath: String, sessionCwd: String): WorkspaceMediaTarget? {
    val trimmed = rawPath.trim()
    val baseCwd = sessionCwd.trim()
    if (trimmed.isEmpty() || baseCwd.isEmpty() || trimmed.any { it.code < 0x20 }) return null
    val mimeType = workspaceMediaMimeFromPath(trimmed, stripQueryFragment = false) ?: return null
    val slashPath = trimmed.replace('\\', '/')
    val isWinAbs = slashPath.length >= 3 && slashPath[0].isLetter() && slashPath[1] == ':' && slashPath[2] == '/'
    val isAbs = slashPath.startsWith("/") || isWinAbs
    val fetchPath = if (isWinAbs) {
        val normAbs = "${slashPath.substring(0, 2)}${normalizePosixPath(slashPath.substring(2))}"
        if (normAbs.split('/').any { it == ".." }) return null
        val normCwd = normalizeMediaCwdKey(baseCwd)
        val normTarget = normalizeMediaCwdKey(normAbs)
        if (normCwd.isNotEmpty() && normTarget.startsWith("$normCwd/")) normTarget.removePrefix("$normCwd/") else normAbs
    } else {
        resolveContainedMediaFetchPath(slashPath, isAbs, baseCwd) ?: return null
    }
    return buildWorkspaceMediaTarget(baseCwd, fetchPath, mimeType)
}

internal fun markdownBodyEmbedsWorkspaceMedia(
    body: String,
    targetCwd: String,
    targetPath: String,
    sessionCwd: String,
): Boolean {
    if (!body.contains("![")) return false
    val wantCwd = normalizeMediaCwdKey(targetCwd)
    val wantPath = normalizePosixPath(targetPath).trimStart('/')
    return parseMarkdownBlocks(body).any { block ->
        block is MdBlock.ImageBlock && resolveMarkdownWorkspaceMedia(block.url, sessionCwd)?.let { res ->
            normalizeMediaCwdKey(res.fetchCwd) == wantCwd &&
                normalizePosixPath(res.fetchPath).trimStart('/') == wantPath
        } == true
    }
}

private fun resolveContainedMediaFetchPath(
    decoded: String,
    isAbsolute: Boolean,
    baseCwd: String,
): String? {
    if (isAbsolute) {
        val normAbs = normalizePosixPath(decoded)
        if (!normAbs.startsWith("/") || normAbs.split('/').any { it == ".." }) return null
        val normCwd = normalizeHomeAliasForMedia(baseCwd)
        val normTarget = normalizeHomeAliasForMedia(normAbs)
        return if (normCwd.isNotEmpty() && normTarget.startsWith("$normCwd/")) {
            normTarget.removePrefix("$normCwd/")
        } else {
            // Server containment strictly rejects paths outside sessionCwd.
            normAbs
        }
    }
    val normRel = normalizePosixPath(decoded)
    if (normRel.isEmpty() || normRel == "." || normRel.startsWith("..") || normRel.contains("/../")) {
        return null
    }
    return normRel
}

internal fun buildWorkspaceRawMediaUrls(
    wsUrl: String,
    cwd: String,
    path: String,
    sanitizeSvg: Boolean = false,
): List<String> {
    if (wsUrl.isBlank() || cwd.isBlank() || path.isBlank()) return emptyList()
    val encCwd = URLEncoder.encode(cwd, "UTF-8")
    val encPath = URLEncoder.encode(path, "UTF-8")
    val qs = "cwd=$encCwd&path=$encPath${if (sanitizeSvg) "&sanitize=1" else ""}"
    return ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/workspace/raw").map { "$it?$qs" }
}

internal fun decodeDownsampledBitmap(bytes: ByteArray, maxDimPx: Int = 1440): Bitmap? {
    if (bytes.isEmpty()) return null
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    var sample = 1
    while (bounds.outWidth / sample > maxDimPx || bounds.outHeight / sample > maxDimPx) {
        sample *= 2
    }
    val opts = BitmapFactory.Options().apply { inSampleSize = sample }
    return BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)
}

internal fun fetchWorkspaceRasterBitmap(
    wsUrl: String,
    token: String?,
    cwd: String,
    path: String,
): Bitmap? {
    val bytes = WorkspaceClient.fetchRawMedia(wsUrl, token, cwd, path) ?: return null
    return decodeDownsampledBitmap(bytes)
}

internal fun fetchWorkspaceSanitizedSvgBitmap(
    wsUrl: String,
    token: String?,
    cwd: String,
    path: String,
    maxDimPx: Int = 1200,
): Bitmap? {
    for (url in buildWorkspaceRawMediaUrls(wsUrl, cwd, path, sanitizeSvg = true)) {
        val xml = fetchSvgTextOnce(url, token) ?: continue
        if (!isSafeHostSvg(xml)) return null
        return renderSanitizedSvgToBitmap(xml, maxDimPx)
    }
    return null
}

private fun fetchSvgTextOnce(url: String, token: String?): String? {
    val conn = runCatching {
        (URL(url).openConnection() as HttpURLConnection).apply {
            requestMethod = "GET"
            connectTimeout = 4000
            readTimeout = 8000
            instanceFollowRedirects = false
            setRequestProperty("Accept", "image/svg+xml")
            if (!token.isNullOrBlank()) setRequestProperty("Authorization", "Bearer $token")
        }
    }.getOrNull() ?: return null
    return try {
        if (conn.responseCode !in 200..299) {
            runCatching { conn.errorStream?.close() }
            return null
        }
        val ct = conn.contentType?.lowercase(Locale.US).orEmpty()
        if (!ct.startsWith("image/svg+xml")) return null
        val raw = conn.inputStream.use { readBoundedMediaBytes(it, MAX_SVG_RESPONSE_BYTES) } ?: return null
        String(raw, Charsets.UTF_8)
    } catch (ce: CancellationException) {
        throw ce
    } catch (_: Throwable) {
        null
    } finally {
        conn.disconnect()
    }
}

private fun readBoundedMediaBytes(stream: java.io.InputStream, maxBytes: Int): ByteArray? {
    val out = ByteArrayOutputStream()
    val buf = ByteArray(8192)
    var total = 0
    while (true) {
        val n = stream.read(buf)
        if (n <= 0) break
        total += n
        if (total > maxBytes) return null
        out.write(buf, 0, n)
    }
    return out.toByteArray()
}

private fun renderSanitizedSvgToBitmap(xml: String, maxDimPx: Int): Bitmap? = runCatching {
    val svg = SVG.getFromString(xml)
    val vb = svg.documentViewBox
    val docW = if (vb != null && vb.width() > 0f) vb.width() else svg.documentWidth.takeIf { it > 0f } ?: 640f
    val docH = if (vb != null && vb.height() > 0f) vb.height() else svg.documentHeight.takeIf { it > 0f } ?: 360f
    val scale = minOf(maxDimPx / docW, maxDimPx / docH, 2.5f).coerceAtLeast(0.1f)
    val w = (docW * scale).toInt().coerceIn(1, maxDimPx)
    val h = (docH * scale).toInt().coerceIn(1, maxDimPx)
    svg.documentWidth = w.toFloat()
    svg.documentHeight = h.toFloat()
    Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888).also { bmp ->
        svg.renderToCanvas(Canvas(bmp))
    }
}.getOrNull()
