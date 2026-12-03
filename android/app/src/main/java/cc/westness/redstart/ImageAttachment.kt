package cc.westness.redstart

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.util.Base64
import java.io.ByteArrayOutputStream
import java.util.UUID

data class PendingImageAttachment(
    val id: String = UUID.randomUUID().toString(),
    val mimeType: String,
    val dataBase64: String,
    val previewBytes: ByteArray,
    val label: String,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is PendingImageAttachment) return false
        return id == other.id
    }

    override fun hashCode(): Int = id.hashCode()
}

object ImageAttachmentEncoder {
    private const val MAX_DIMENSION_PX = 1280
    private const val JPEG_QUALITY = 82

    fun encodeFromUri(context: Context, uri: Uri): PendingImageAttachment? {
        return runCatching {
            val rawBytes = context.contentResolver.openInputStream(uri)?.use { it.readBytes() }
                ?: return null
            val decoded = BitmapFactory.decodeByteArray(rawBytes, 0, rawBytes.size) ?: return null
            val scaled = downscaleIfNeeded(decoded, MAX_DIMENSION_PX)
            val out = ByteArrayOutputStream()
            scaled.compress(Bitmap.CompressFormat.JPEG, JPEG_QUALITY, out)
            if (scaled !== decoded) {
                scaled.recycle()
            }
            decoded.recycle()
            val jpegBytes = out.toByteArray()
            val b64 = Base64.encodeToString(jpegBytes, Base64.NO_WRAP)
            val label = uri.lastPathSegment?.substringAfterLast('/')?.take(24) ?: "Image"
            PendingImageAttachment(
                mimeType = "image/jpeg",
                dataBase64 = b64,
                previewBytes = jpegBytes,
                label = label,
            )
        }.getOrNull()
    }

    private fun downscaleIfNeeded(src: Bitmap, maxDim: Int): Bitmap {
        val w = src.width
        val h = src.height
        val longest = maxOf(w, h)
        if (longest <= maxDim || longest <= 0) return src
        val ratio = maxDim.toFloat() / longest.toFloat()
        val newW = (w * ratio).toInt().coerceAtLeast(1)
        val newH = (h * ratio).toInt().coerceAtLeast(1)
        return Bitmap.createScaledBitmap(src, newW, newH, true)
    }
}
