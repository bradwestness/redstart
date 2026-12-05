package cc.westness.redstart

import android.app.Application
import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import androidx.compose.runtime.compositionLocalOf
import androidx.core.content.FileProvider
import androidx.lifecycle.viewModelScope
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.io.OutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLDecoder
import java.net.URLEncoder
import java.util.Locale
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlin.coroutines.coroutineContext

internal val LocalWorkspaceFileHandler = compositionLocalOf<((String) -> Unit)?> { null }

internal data class ResolvedWorkspaceFileLink(
    val path: String,
    val isArtifact: Boolean,
    val isRelative: Boolean,
)

internal data class DownloadedFileResult(
    val displayName: String,
    val uri: Uri,
    val sizeBytes: Long,
)

private val DOWNLOADABLE_ARTIFACT_EXTENSIONS = setOf(
    "aab", "apk", "zip", "tar", "gz", "tgz", "xz", "bz2", "7z", "rar",
    "pdf", "dmg", "pkg", "deb", "rpm", "exe", "msi", "appimage",
    "wasm", "bin", "so", "dylib", "dll", "jar", "whl",
    "csv", "xlsx", "docx", "pptx", "mp3", "mp4", "mov", "wav", "ogg", "flac",
)

private const val STREAM_BUFFER_BYTES = 64 * 1024
private const val CONNECT_TIMEOUT_MS = 8_000
private const val READ_TIMEOUT_MS = 120_000
private const val MAX_DOWNLOAD_BYTES = 512L * 1024L * 1024L
private const val MAX_ERROR_BODY_BYTES = 4096
private const val MAX_CONCURRENT_DOWNLOADS = 3
private const val LEGACY_CACHE_MAX_FILES = 10
private const val LEGACY_CACHE_TTL_MS = 24L * 60L * 60L * 1000L
private const val MAX_FILENAME_CHARS = 160

private class NonRetryableDownloadException(message: String) : IllegalStateException(message)

internal fun isDownloadableArtifactPath(rawPath: String): Boolean {
    val clean = rawPath.substringBefore('#').substringBefore('?').trim()
    val ext = clean.substringAfterLast('.', "").lowercase(Locale.US)
    return ext in DOWNLOADABLE_ARTIFACT_EXTENSIONS
}

private fun normalizeHomeAlias(path: String): String =
    path.replace(Regex("^/var/home/"), "/home/").trimEnd('/')

internal fun resolveWorkspaceFileHref(fileHref: String, cwd: String): ResolvedWorkspaceFileLink? {
    val trimmed = fileHref.trim()
    if (!trimmed.startsWith("file://", ignoreCase = true)) return null
    val rawPath = trimmed
        .substring(7)
        .substringBefore('#')
        .substringBefore('?')
    // Preserve literal '+' characters (e.g. c++/main.cpp or app-1.0+2.aab) since file:// URIs use RFC 3986 encoding.
    val decoded = runCatching {
        URLDecoder.decode(rawPath.replace("+", "%2B"), "UTF-8")
    }.getOrDefault(rawPath)
    if (decoded.isBlank()) return null
    val isArtifact = isDownloadableArtifactPath(decoded)
    val normCwd = normalizeHomeAlias(cwd)
    val normTarget = normalizeHomeAlias(decoded)
    if (normCwd.isNotBlank() && normTarget.startsWith("$normCwd/")) {
        return ResolvedWorkspaceFileLink(
            path = normTarget.removePrefix("$normCwd/"),
            isArtifact = isArtifact,
            isRelative = true,
        )
    }
    return ResolvedWorkspaceFileLink(path = decoded, isArtifact = isArtifact, isRelative = false)
}

internal fun extractDispositionFilename(headerValue: String?, fallbackPath: String): String {
    val fallback = fallbackPath.substringAfterLast('/').substringAfterLast('\\').ifBlank { "download.bin" }
    if (headerValue.isNullOrBlank()) return sanitizeAndroidFileName(fallback)
    val match = Regex("""filename="?([^";\r\n]+)"?""", RegexOption.IGNORE_CASE).find(headerValue)
    val raw = match?.groupValues?.getOrNull(1)?.trim().orEmpty()
    return sanitizeAndroidFileName(raw.ifBlank { fallback })
}

internal fun sanitizeAndroidFileName(raw: String): String {
    val forbidden = setOf('/', '\\', '"', ':', '*', '?', '<', '>', '|')
    val cleaned = raw.filter { ch ->
        !ch.isISOControl() && ch !in forbidden
    }.trim().trim('.')
    if (cleaned.isBlank()) return "download.bin"
    if (cleaned.length <= MAX_FILENAME_CHARS) return cleaned
    val dotIdx = cleaned.lastIndexOf('.')
    val ext = if (dotIdx in 1 until cleaned.lastIndex) {
        cleaned.substring(dotIdx).takeIf { it.length <= 24 }
    } else {
        null
    }
    return if (ext != null) {
        val stemBudget = (MAX_FILENAME_CHARS - ext.length).coerceAtLeast(1)
        cleaned.take(stemBudget).trimEnd('.') + ext
    } else {
        cleaned.take(MAX_FILENAME_CHARS)
    }
}

internal fun formatDownloadSize(bytes: Long): String = when {
    bytes >= 1024L * 1024L -> String.format(Locale.US, "%.1f MB", bytes.toDouble() / (1024.0 * 1024.0))
    bytes >= 1024L -> String.format(Locale.US, "%.1f KB", bytes.toDouble() / 1024.0)
    else -> "$bytes B"
}

internal object WorkspaceDownloadCoordinator {
    private val lock = Any()
    private val inFlightKeys = LinkedHashSet<String>()

    fun enqueue(vm: RedstartViewModel, targetPath: String, overrideCwd: String? = null) {
        val snapshot = vm.state.value
        val effectiveCwd = overrideCwd?.takeIf { it.isNotBlank() } ?: snapshot.cwd
        val key = "$effectiveCwd\u0000$targetPath"
        val fileName = targetPath.substringAfterLast('/').substringAfterLast('\\').ifBlank { "file" }
        synchronized(lock) {
            if (key in inFlightKeys) {
                vm.showBannerNotice("Already downloading $fileName…")
                return
            }
            if (inFlightKeys.size >= MAX_CONCURRENT_DOWNLOADS) {
                vm.showBannerNotice("Too many downloads in progress; wait for one to finish")
                return
            }
            inFlightKeys.add(key)
        }
        vm.showBannerNotice("Downloading $fileName…")
        val appContext = vm.getApplication<Application>().applicationContext
        vm.viewModelScope.launch(Dispatchers.IO) {
            try {
                val res = WorkspaceDownloader.downloadToDevice(
                    context = appContext,
                    wsUrl = snapshot.url,
                    token = snapshot.token,
                    cwd = effectiveCwd,
                    path = targetPath,
                )
                withContext(Dispatchers.Main) {
                    res.onSuccess { saved ->
                        vm.showBannerNotice(
                            "Saved ${saved.displayName} (${formatDownloadSize(saved.sizeBytes)}) to Downloads",
                        )
                    }.onFailure { err ->
                        vm.showBannerNotice("Download failed: ${err.message ?: "unknown error"}")
                    }
                }
            } finally {
                synchronized(lock) { inFlightKeys.remove(key) }
            }
        }
    }
}

internal object WorkspaceDownloader {
    suspend fun downloadToDevice(
        context: Context,
        wsUrl: String,
        token: String?,
        cwd: String,
        path: String,
    ): Result<DownloadedFileResult> {
        val qs = "cwd=${URLEncoder.encode(cwd, "UTF-8")}&path=${URLEncoder.encode(path, "UTF-8")}"
        val endpoints = ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/workspace/download")
        var lastError: String? = null
        for (base in endpoints) {
            coroutineContext.ensureActive()
            val connResult = attemptEndpointDownload(context, "$base?$qs", token, path)
            if (connResult.isSuccess) return connResult
            val err = connResult.exceptionOrNull()
            if (err is CancellationException) throw err
            if (err is NonRetryableDownloadException) return connResult
            lastError = err?.message
        }
        return Result.failure(IllegalStateException(lastError ?: "Download failed"))
    }

    private suspend fun attemptEndpointDownload(
        context: Context,
        fullUrl: String,
        token: String?,
        fallbackPath: String,
    ): Result<DownloadedFileResult> = runCatching {
        val conn = (URL(fullUrl).openConnection() as HttpURLConnection).apply {
            requestMethod = "GET"
            connectTimeout = CONNECT_TIMEOUT_MS
            readTimeout = READ_TIMEOUT_MS
            instanceFollowRedirects = false
            if (!token.isNullOrBlank()) {
                setRequestProperty("Authorization", "Bearer $token")
            }
        }
        try {
            val code = conn.responseCode
            if (code == HttpURLConnection.HTTP_UNAUTHORIZED || code == HttpURLConnection.HTTP_FORBIDDEN) {
                throw NonRetryableDownloadException("Authentication rejected")
            }
            if (code !in 200..299) {
                val errBody = readBoundedErrorBody(conn)
                val msg = errBody.ifBlank { "Server returned HTTP $code" }
                if (code == HttpURLConnection.HTTP_BAD_REQUEST || code == 413 || code == 503) {
                    throw NonRetryableDownloadException(msg)
                }
                error(msg)
            }
            val declaredLen = conn.contentLengthLong
            if (declaredLen > MAX_DOWNLOAD_BYTES) {
                throw NonRetryableDownloadException("File exceeds maximum download size (512 MB)")
            }
            val filename = extractDispositionFilename(
                conn.getHeaderField("Content-Disposition"),
                fallbackPath,
            )
            conn.inputStream.use { input ->
                saveStreamToDownloads(context, filename, input)
            }
        } finally {
            conn.disconnect()
        }
    }

    private fun readBoundedErrorBody(conn: HttpURLConnection): String = runCatching {
        conn.errorStream?.use { errStream ->
            val out = ByteArrayOutputStream()
            val buf = ByteArray(1024)
            var total = 0
            while (total < MAX_ERROR_BODY_BYTES) {
                val toRead = minOf(buf.size, MAX_ERROR_BODY_BYTES - total)
                val n = errStream.read(buf, 0, toRead)
                if (n <= 0) break
                out.write(buf, 0, n)
                total += n
            }
            out.toString(Charsets.UTF_8.name()).trim()
        }.orEmpty()
    }.getOrDefault("")

    private suspend fun saveStreamToDownloads(
        context: Context,
        filename: String,
        input: InputStream,
    ): DownloadedFileResult {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val resolver = context.contentResolver
            val values = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, filename)
                put(MediaStore.Downloads.MIME_TYPE, "application/octet-stream")
                put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS)
                put(MediaStore.Downloads.IS_PENDING, 1)
            }
            val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
                ?: error("Could not create download entry")
            return try {
                val written = resolver.openOutputStream(uri)?.use { out ->
                    copyStreamBounded(input, out)
                } ?: error("Could not open download output stream")
                val done = ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }
                resolver.update(uri, done, null, null)
                DownloadedFileResult(displayName = filename, uri = uri, sizeBytes = written)
            } catch (e: Throwable) {
                resolver.delete(uri, null, null)
                throw e
            }
        }

        val dir = File(context.cacheDir, "downloads").apply { mkdirs() }
        pruneLegacyDownloadCache(dir)
        val outFile = allocateUniqueFile(dir, filename)
        return try {
            val written = outFile.outputStream().use { out -> copyStreamBounded(input, out) }
            val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", outFile)
            DownloadedFileResult(displayName = outFile.name, uri = uri, sizeBytes = written)
        } catch (e: Throwable) {
            outFile.delete()
            throw e
        }
    }

    private fun pruneLegacyDownloadCache(dir: File) {
        val now = System.currentTimeMillis()
        val files = dir.listFiles()?.filter { it.isFile }?.sortedByDescending { it.lastModified() }.orEmpty()
        files.forEachIndexed { idx, file ->
            if (idx >= LEGACY_CACHE_MAX_FILES || now - file.lastModified() > LEGACY_CACHE_TTL_MS) {
                file.delete()
            }
        }
    }

    private fun allocateUniqueFile(dir: File, filename: String): File {
        val initial = File(dir, filename)
        if (!initial.exists()) return initial
        val dot = filename.lastIndexOf('.')
        val stem = if (dot > 0) filename.substring(0, dot) else filename
        val ext = if (dot > 0) filename.substring(dot) else ""
        for (i in 1..999) {
            val candidate = File(dir, "$stem ($i)$ext")
            if (!candidate.exists()) return candidate
        }
        return File(dir, "${System.currentTimeMillis()}-$filename")
    }

    private suspend fun copyStreamBounded(input: InputStream, output: OutputStream): Long {
        val buf = ByteArray(STREAM_BUFFER_BYTES)
        var total = 0L
        while (true) {
            coroutineContext.ensureActive()
            val n = input.read(buf)
            if (n < 0) break
            total += n
            if (total > MAX_DOWNLOAD_BYTES) {
                throw NonRetryableDownloadException("File exceeds maximum download size (512 MB)")
            }
            output.write(buf, 0, n)
        }
        output.flush()
        return total
    }
}
