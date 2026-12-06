package cc.westness.redstart

import android.content.ContentValues
import android.content.Context
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.widget.Toast
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.CheckBox
import androidx.compose.material.icons.filled.CheckBoxOutlineBlank
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Image
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

private const val MAX_EXPORT_SOURCE_CHARS = 32 * 1024
private const val MAX_SVG_EXPORT_BYTES = 256 * 1024
private const val MAX_RASTER_EXPORT_BYTES = 8 * 1024 * 1024

internal enum class DiagramExportFormat(
    val wireFormat: String,
    val extension: String,
    val mimeType: String,
    val label: String,
    val transparentSubtitle: String,
    val solidSubtitle: String,
    val supportsTransparency: Boolean,
) {
    WEBP(
        wireFormat = "webp",
        extension = "webp",
        mimeType = "image/webp",
        label = "WebP",
        transparentSubtitle = "Lossless · Transparent",
        solidSubtitle = "Lossless · Solid backdrop",
        supportsTransparency = true,
    ),
    PNG(
        wireFormat = "png",
        extension = "png",
        mimeType = "image/png",
        label = "PNG",
        transparentSubtitle = "Universal · Transparent",
        solidSubtitle = "Universal · Solid backdrop",
        supportsTransparency = true,
    ),
    JPG(
        wireFormat = "jpg",
        extension = "jpg",
        mimeType = "image/jpeg",
        label = "JPG",
        transparentSubtitle = "Compact · Theme backdrop",
        solidSubtitle = "Compact · Theme backdrop",
        supportsTransparency = false,
    ),
    SVG(
        wireFormat = "svg",
        extension = "svg",
        mimeType = "image/svg+xml",
        label = "SVG",
        transparentSubtitle = "Vector · Transparent",
        solidSubtitle = "Vector · Solid backdrop",
        supportsTransparency = true,
    ),
}

internal enum class DiagramExportBackdrop(val wireValue: String) {
    TRANSPARENT("transparent"),
    THEME("theme"),
}

internal data class DiagramExportRequest(
    val kind: String,
    val source: String,
    val isDark: Boolean,
    val maxWidthDp: Int?,
    val format: DiagramExportFormat,
    val backdrop: DiagramExportBackdrop,
)

internal object HostSvgExportClient {
    fun buildExportPayload(request: DiagramExportRequest): ByteArray {
        val effectiveBg = if (request.format.supportsTransparency) {
            request.backdrop
        } else {
            DiagramExportBackdrop.THEME
        }
        return JSONObject().apply {
            put("kind", request.kind)
            put("source", request.source)
            put("theme", if (request.isDark) "dark" else "light")
            put("format", request.format.wireFormat)
            put("background", effectiveBg.wireValue)
            put("scale", 2)
            put("padding", 16)
            val mw = request.maxWidthDp
            if (mw != null && mw > 0) put("max_width", mw)
        }.toString().toByteArray(Charsets.UTF_8)
    }

    fun exportDiagram(wsUrl: String, token: String?, request: DiagramExportRequest): ByteArray? {
        if (wsUrl.isBlank() || request.source.isBlank() || request.source.length > MAX_EXPORT_SOURCE_CHARS) {
            return null
        }
        val body = buildExportPayload(request)
        for (url in ServerUrlResolver.candidateHttpEndpoints(wsUrl, "/api/render/svg")) {
            val result = fetchExportOnce(url, token, body, request.format)
            if (result != null) return result
        }
        return null
    }

    private fun openExportConnection(url: String, token: String?, format: DiagramExportFormat): HttpURLConnection? =
        runCatching {
            (URL(url).openConnection() as HttpURLConnection).apply {
                requestMethod = "POST"
                doOutput = true
                connectTimeout = 3500
                readTimeout = 10_000
                instanceFollowRedirects = false
                setRequestProperty("Content-Type", "application/json")
                setRequestProperty("Accept", format.mimeType)
                if (!token.isNullOrBlank()) setRequestProperty("Authorization", "Bearer $token")
            }
        }.getOrNull()

    private fun validateExportPayload(raw: ByteArray?, format: DiagramExportFormat): ByteArray? {
        if (raw == null || raw.isEmpty()) return null
        if (format == DiagramExportFormat.SVG && !isSafeHostSvg(String(raw, Charsets.UTF_8))) return null
        return raw
    }

    private fun fetchExportOnce(
        url: String,
        token: String?,
        body: ByteArray,
        format: DiagramExportFormat,
    ): ByteArray? {
        val conn = openExportConnection(url, token, format) ?: return null
        return try {
            conn.outputStream.use { it.write(body) }
            if (conn.responseCode !in 200..299) {
                runCatching { conn.errorStream?.close() }
                return null
            }
            if (!conn.contentType.orEmpty().lowercase().startsWith(format.mimeType)) return null
            val maxBytes = if (format == DiagramExportFormat.SVG) MAX_SVG_EXPORT_BYTES else MAX_RASTER_EXPORT_BYTES
            val raw = conn.inputStream.use { readBounded(it, maxBytes) }
            validateExportPayload(raw, format)
        } catch (ce: CancellationException) {
            throw ce
        } catch (_: Throwable) {
            null
        } finally {
            conn.disconnect()
        }
    }

    private fun readBounded(stream: InputStream, maxBytes: Int): ByteArray? {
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
}

internal object DiagramExportStorage {
    fun buildFileName(
        kind: String,
        format: DiagramExportFormat,
        timestampMs: Long = System.currentTimeMillis(),
    ): String {
        val cleanKind = kind.lowercase().filter { it in 'a'..'z' }.ifEmpty { "diagram" }
        return "redstart-$cleanKind-$timestampMs.${format.extension}"
    }

    fun destinationLabel(
        format: DiagramExportFormat,
        sdkInt: Int = Build.VERSION.SDK_INT,
    ): String {
        val base = if (format == DiagramExportFormat.SVG) "Downloads/Redstart" else "Pictures/Redstart"
        return if (sdkInt >= Build.VERSION_CODES.Q) base else "App storage/$base"
    }

    fun saveExportedDiagram(
        context: Context,
        bytes: ByteArray,
        kind: String,
        format: DiagramExportFormat,
        sdkInt: Int = Build.VERSION.SDK_INT,
    ): String? {
        if (bytes.isEmpty()) return null
        val fileName = buildFileName(kind, format)
        val ok = runCatching {
            if (format == DiagramExportFormat.SVG) {
                writeToDownloads(context, bytes, fileName, format.mimeType, sdkInt)
            } else {
                writeToPictures(context, bytes, fileName, format.mimeType, sdkInt)
            }
        }.getOrDefault(false)
        return if (ok) "Saved to ${destinationLabel(format, sdkInt)}" else null
    }

    private fun writeToPictures(
        context: Context,
        bytes: ByteArray,
        fileName: String,
        mimeType: String,
        sdkInt: Int,
    ): Boolean {
        if (sdkInt >= Build.VERSION_CODES.Q) {
            val values = ContentValues().apply {
                put(MediaStore.Images.Media.DISPLAY_NAME, fileName)
                put(MediaStore.Images.Media.MIME_TYPE, mimeType)
                put(MediaStore.Images.Media.RELATIVE_PATH, "${Environment.DIRECTORY_PICTURES}/Redstart")
                put(MediaStore.Images.Media.IS_PENDING, 1)
            }
            return writeMediaStorePending(context, MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values, bytes)
        }
        return writeAppScopedDirectory(context, Environment.DIRECTORY_PICTURES, fileName, bytes)
    }

    private fun writeToDownloads(
        context: Context,
        bytes: ByteArray,
        fileName: String,
        mimeType: String,
        sdkInt: Int,
    ): Boolean {
        if (sdkInt >= Build.VERSION_CODES.Q) {
            val values = ContentValues().apply {
                put(MediaStore.Downloads.DISPLAY_NAME, fileName)
                put(MediaStore.Downloads.MIME_TYPE, mimeType)
                put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/Redstart")
                put(MediaStore.Downloads.IS_PENDING, 1)
            }
            return writeMediaStorePending(context, MediaStore.Downloads.EXTERNAL_CONTENT_URI, values, bytes)
        }
        return writeAppScopedDirectory(context, Environment.DIRECTORY_DOWNLOADS, fileName, bytes)
    }

    internal fun writeMediaStorePending(
        context: Context,
        collectionUri: android.net.Uri,
        values: ContentValues,
        bytes: ByteArray,
    ): Boolean {
        val resolver = context.contentResolver
        val uri = resolver.insert(collectionUri, values) ?: return false
        val finalized = runCatching {
            val out = resolver.openOutputStream(uri) ?: return@runCatching false
            out.use {
                it.write(bytes)
                it.flush()
            }
            val done = ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }
            resolver.update(uri, done, null, null) > 0
        }.getOrDefault(false)
        if (!finalized) {
            runCatching { resolver.delete(uri, null, null) }
        }
        return finalized
    }

    private fun writeAppScopedDirectory(
        context: Context,
        dirType: String,
        fileName: String,
        bytes: ByteArray,
    ): Boolean {
        val base = context.getExternalFilesDir(dirType) ?: context.filesDir
        val dir = File(base, "Redstart")
        if (!dir.exists() && !dir.mkdirs() && !dir.isDirectory) return false
        val outFile = File(dir, fileName)
        return runCatching {
            outFile.writeBytes(bytes)
            true
        }.getOrElse {
            runCatching { outFile.delete() }
            false
        }
    }
}

@Composable
internal fun DiagramExportMenuButton(
    kind: String,
    mutedColor: Color,
    accent: Color,
    onExport: suspend (DiagramExportFormat, DiagramExportBackdrop) -> ByteArray?,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var menuExpanded by remember { mutableStateOf(false) }
    var solidBackdrop by remember { mutableStateOf(false) }
    var exporting by remember { mutableStateOf(false) }
    var saved by remember { mutableStateOf(false) }
    LaunchedEffect(saved) { if (saved) { delay(1500); saved = false } }

    Box {
        IconButton(
            onClick = { if (!exporting) menuExpanded = true },
            enabled = !exporting,
            modifier = Modifier.size(28.dp),
        ) {
            Icon(
                imageVector = if (saved) Icons.Default.Check else Icons.Default.Download,
                contentDescription = "Export diagram",
                tint = if (saved) accent else mutedColor,
                modifier = Modifier.size(15.dp),
            )
        }
        DropdownMenu(
            expanded = menuExpanded,
            onDismissRequest = { menuExpanded = false },
        ) {
            for (format in DiagramExportFormat.entries) {
                val subtitle = if (solidBackdrop) format.solidSubtitle else format.transparentSubtitle
                DropdownMenuItem(
                    text = {
                        Column {
                            Text(
                                text = format.label,
                                style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.SemiBold),
                            )
                            Text(
                                text = subtitle,
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    },
                    leadingIcon = {
                        Icon(
                            imageVector = if (format == DiagramExportFormat.SVG) Icons.Default.Code else Icons.Default.Image,
                            contentDescription = null,
                            tint = accent,
                            modifier = Modifier.size(18.dp),
                        )
                    },
                    onClick = {
                        menuExpanded = false
                        if (exporting) return@DropdownMenuItem
                        exporting = true
                        val backdrop = if (solidBackdrop) DiagramExportBackdrop.THEME else DiagramExportBackdrop.TRANSPARENT
                        scope.launch {
                            try {
                                val appCtx = context.applicationContext
                                val msg = withContext(Dispatchers.IO) {
                                    val bytes = onExport(format, backdrop) ?: return@withContext null
                                    DiagramExportStorage.saveExportedDiagram(appCtx, bytes, kind, format)
                                }
                                withContext(Dispatchers.Main.immediate) {
                                    if (msg != null) {
                                        saved = true
                                        Toast.makeText(appCtx, msg, Toast.LENGTH_SHORT).show()
                                    } else {
                                        Toast.makeText(appCtx, "Could not export ${format.label}", Toast.LENGTH_SHORT).show()
                                    }
                                }
                            } finally {
                                exporting = false
                            }
                        }
                    },
                )
            }
            HorizontalDivider()
            DropdownMenuItem(
                text = {
                    Text(
                        text = "Solid theme backdrop",
                        style = MaterialTheme.typography.bodySmall,
                    )
                },
                leadingIcon = {
                    Icon(
                        imageVector = if (solidBackdrop) Icons.Default.CheckBox else Icons.Default.CheckBoxOutlineBlank,
                        contentDescription = null,
                        tint = if (solidBackdrop) accent else MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(18.dp),
                    )
                },
                onClick = { solidBackdrop = !solidBackdrop },
            )
        }
    }
}
