package cc.westness.redstart

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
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
            val decoded = decodeDownsampled(context, uri) ?: return null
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

    private fun decodeDownsampled(context: Context, uri: Uri): Bitmap? {
        // Prefer ImageDecoder (API 28+): single-pass target sizing + automatic EXIF orientation.
        val viaDecoder = runCatching {
            val source = ImageDecoder.createSource(context.contentResolver, uri)
            ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
                decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                val w = info.size.width
                val h = info.size.height
                val longest = maxOf(w, h)
                if (longest > MAX_DIMENSION_PX && longest > 0) {
                    val ratio = MAX_DIMENSION_PX.toFloat() / longest.toFloat()
                    decoder.setTargetSize(
                        (w * ratio).toInt().coerceAtLeast(1),
                        (h * ratio).toInt().coerceAtLeast(1),
                    )
                }
            }
        }.getOrNull()
        if (viaDecoder != null) return viaDecoder

        // Fallback: two-pass BitmapFactory with bounded inSampleSize.
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        val opened = context.contentResolver.openInputStream(uri)?.use {
            BitmapFactory.decodeStream(it, null, bounds)
            true
        } ?: false
        if (!opened || bounds.outWidth <= 0 || bounds.outHeight <= 0) return null

        val sampleSize = computeInSampleSize(bounds.outWidth, bounds.outHeight, MAX_DIMENSION_PX)
        val decodeOpts = BitmapFactory.Options().apply { inSampleSize = sampleSize }
        return context.contentResolver.openInputStream(uri)?.use {
            BitmapFactory.decodeStream(it, null, decodeOpts)
        }
    }

    internal fun computeInSampleSize(width: Int, height: Int, maxDim: Int): Int {
        var sample = 1
        val longest = maxOf(width, height)
        while (longest / (sample * 2) >= maxDim) {
            sample *= 2
        }
        return sample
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
