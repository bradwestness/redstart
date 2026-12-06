package cc.westness.redstart

import android.app.Application
import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.SystemClock
import android.provider.MediaStore
import androidx.compose.runtime.compositionLocalOf
import androidx.core.content.FileProvider
import androidx.lifecycle.viewModelScope
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.io.OutputStream
import java.net.HttpURLConnection
import java.net.SocketTimeoutException
import java.net.URL
import java.net.URLDecoder
import java.net.URLEncoder
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.awaitCancellation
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
    val mimeType: String = "application/octet-stream",
)

private val DOWNLOADABLE_ARTIFACT_EXTENSIONS = setOf(
    "aab", "apk", "zip", "tar", "gz", "tgz", "xz", "bz2", "7z", "rar",
    "pdf", "dmg", "pkg", "deb", "rpm", "exe", "msi", "appimage",
    "wasm", "bin", "so", "dylib", "dll", "jar", "whl",
    "csv", "xlsx", "docx", "pptx", "mp3", "mp4", "mov", "wav", "ogg", "flac",
)

private const val STREAM_BUFFER_BYTES = 64 * 1024
private const val PROGRESS_EMIT_INTERVAL_MS = 250L
private const val CONNECT_TIMEOUT_MS = 8_000
private const val READ_TIMEOUT_MS = 120_000
private const val OPENJDK_READ_SLICE_MS = 1_500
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
    var trimmed = fileHref.trim()
    if (trimmed.startsWith("<") && trimmed.endsWith(">") && trimmed.length >= 2) {
        trimmed = trimmed.substring(1, trimmed.length - 1).trim()
    }
    if (trimmed.any { it.isISOControl() || it == '<' || it == '>' }) return null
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

internal fun inferDownloadMimeType(filename: String): String = when (
    filename.substringAfterLast('.', "").lowercase(Locale.US)
) {
    "apk" -> "application/vnd.android.package-archive"
    "pdf" -> "application/pdf"
    "png" -> "image/png"
    "jpg", "jpeg" -> "image/jpeg"
    "webp" -> "image/webp"
    "svg" -> "image/svg+xml"
    "zip" -> "application/zip"
    "json" -> "application/json"
    "txt", "md", "log", "csv" -> "text/plain"
    "mp3" -> "audio/mpeg"
    "mp4" -> "video/mp4"
    else -> "application/octet-stream"
}

internal object WorkspaceDownloadCoordinator {
    private val lock = Any()
    private val inFlightKeys = LinkedHashSet<String>()

    fun releaseKey(key: String) {
        synchronized(lock) { inFlightKeys.remove(key) }
    }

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
        val appContext = vm.getApplication<Application>().applicationContext
        val hasNotif = RedstartNotifications.hasNotificationPermission(appContext)
        if (!hasNotif) vm.showBannerNotice("Downloading $fileName…")
        val req = DownloadTaskRequest(
            id = WorkspaceDownloadService.allocateId(),
            dedupKey = key,
            fileName = fileName,
            wsUrl = snapshot.url,
            token = snapshot.token,
            cwd = effectiveCwd,
            path = targetPath,
            onFinished = { res ->
                vm.viewModelScope.launch(Dispatchers.Main) {
                    res.onSuccess { saved ->
                        if (!hasNotif) {
                            vm.showBannerNotice(
                                "Saved ${saved.displayName} (${formatDownloadSize(saved.sizeBytes)}) to Downloads",
                            )
                        }
                    }.onFailure { err ->
                        if (err !is CancellationException) {
                            vm.showBannerNotice("Download failed: ${err.message ?: "unknown error"}")
                        }
                    }
                }
            },
        )
        if (WorkspaceDownloadService.start(appContext, req)) return
        // Fallback in-process download if the OS rejects starting a foreground service.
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
                releaseKey(key)
            }
        }
    }
}

internal object WorkspaceDownloader {
    internal var openJdkReadSliceMs: Int = OPENJDK_READ_SLICE_MS

    internal fun isOpenJdkConnectionClass(className: String): Boolean =
        className.startsWith("sun.net.")

    internal fun resolveReadTimeoutMs(className: String): Int =
        if (isOpenJdkConnectionClass(className)) openJdkReadSliceMs else READ_TIMEOUT_MS

    suspend fun downloadToDevice(
        context: Context,
        wsUrl: String,
        token: String?,
        cwd: String,
        path: String,
        onProgress: (bytesRead: Long, totalBytes: Long) -> Unit = { _, _ -> },
    ): Result<DownloadedFileResult> {
        val qs = "cwd=${URLEncoder.encode(cwd, "UTF-8")}&path=${URLEncoder.encode(path, "UTF-8")}"
        val endpoints = ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/workspace/download")
        var lastError: String? = null
        for (base in endpoints) {
            coroutineContext.ensureActive()
            val connResult = attemptEndpointDownload(context, "$base?$qs", token, path, onProgress)
            coroutineContext.ensureActive()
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
        onProgress: (bytesRead: Long, totalBytes: Long) -> Unit,
    ): Result<DownloadedFileResult> = runCatching {
        val rawConn = URL(fullUrl).openConnection() as HttpURLConnection
        val isOpenJdkConn = isOpenJdkConnectionClass(rawConn.javaClass.name)
        val conn = rawConn.apply {
            requestMethod = "GET"
            connectTimeout = CONNECT_TIMEOUT_MS
            readTimeout = resolveReadTimeoutMs(javaClass.name)
            instanceFollowRedirects = false
            if (!token.isNullOrBlank()) {
                setRequestProperty("Authorization", "Bearer $token")
            }
        }
        val activeInput = AtomicReference<InputStream?>(null)
        val completed = AtomicBoolean(false)
        val cancelWatcher = CoroutineScope(coroutineContext).launch(
            context = Dispatchers.IO,
            start = CoroutineStart.UNDISPATCHED,
        ) {
            try {
                awaitCancellation()
            } finally {
                if (!completed.get()) {
                    // Close off the cancelling thread (e.g. Main thread on notification Cancel) to avoid
                    // NetworkOnMainThreadException and unblock any stalled socket read immediately.
                    Thread {
                        runCatching { conn.disconnect() }
                        runCatching { activeInput.getAndSet(null)?.close() }
                    }.apply { isDaemon = true }.start()
                }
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
            onProgress(0L, declaredLen)
            conn.inputStream.use { input ->
                activeInput.set(input)
                try {
                    saveStreamToDownloads(context, filename, declaredLen, input, isOpenJdkConn, onProgress)
                } finally {
                    activeInput.set(null)
                }
            }
        } finally {
            completed.set(true)
            cancelWatcher.cancel()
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
        declaredLen: Long,
        input: InputStream,
        allowReadTimeoutRetry: Boolean,
        onProgress: (bytesRead: Long, totalBytes: Long) -> Unit,
    ): DownloadedFileResult {
        val mimeType = inferDownloadMimeType(filename)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val resolver = context.contentResolver
            val values = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, filename)
                put(MediaStore.Downloads.MIME_TYPE, mimeType)
                put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS)
                put(MediaStore.Downloads.IS_PENDING, 1)
            }
            val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
                ?: error("Could not create download entry")
            return try {
                val written = resolver.openOutputStream(uri)?.use { out ->
                    copyStreamBounded(input, out, declaredLen, allowReadTimeoutRetry, onProgress)
                } ?: error("Could not open download output stream")
                val done = ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }
                resolver.update(uri, done, null, null)
                DownloadedFileResult(displayName = filename, uri = uri, sizeBytes = written, mimeType = mimeType)
            } catch (e: Throwable) {
                resolver.delete(uri, null, null)
                throw e
            }
        }

        val dir = File(context.cacheDir, "downloads").apply { mkdirs() }
        pruneLegacyDownloadCache(dir)
        val outFile = allocateUniqueFile(dir, filename)
        return try {
            val written = outFile.outputStream().use { out ->
                copyStreamBounded(input, out, declaredLen, allowReadTimeoutRetry, onProgress)
            }
            val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", outFile)
            DownloadedFileResult(displayName = outFile.name, uri = uri, sizeBytes = written, mimeType = mimeType)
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

    private suspend fun copyStreamBounded(
        input: InputStream,
        output: OutputStream,
        declaredLen: Long,
        allowReadTimeoutRetry: Boolean,
        onProgress: (bytesRead: Long, totalBytes: Long) -> Unit,
    ): Long {
        val buf = ByteArray(STREAM_BUFFER_BYTES)
        var total = 0L
        var lastEmitAt = 0L
        var lastReadAtNs = System.nanoTime()
        val stallLimitNs = READ_TIMEOUT_MS.toLong() * 1_000_000L
        while (true) {
            coroutineContext.ensureActive()
            val n = try {
                input.read(buf)
            } catch (ste: SocketTimeoutException) {
                coroutineContext.ensureActive()
                if (!allowReadTimeoutRetry || System.nanoTime() - lastReadAtNs >= stallLimitNs) throw ste
                continue
            }
            if (n < 0) break
            lastReadAtNs = System.nanoTime()
            total += n
            if (total > MAX_DOWNLOAD_BYTES) {
                throw NonRetryableDownloadException("File exceeds maximum download size (512 MB)")
            }
            output.write(buf, 0, n)
            val now = SystemClock.elapsedRealtime()
            if (now - lastEmitAt >= PROGRESS_EMIT_INTERVAL_MS) {
                lastEmitAt = now
                onProgress(total, declaredLen)
            }
        }
        output.flush()
        onProgress(total, declaredLen)
        return total
    }
}
