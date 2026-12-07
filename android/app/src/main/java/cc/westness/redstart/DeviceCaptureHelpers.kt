package cc.westness.redstart

import android.annotation.SuppressLint
import android.content.Context
import android.location.Address
import android.location.Geocoder
import android.location.Location
import android.location.LocationManager
import android.net.Uri
import android.os.Build
import androidx.core.content.FileProvider
import com.google.mlkit.vision.common.InputImage
import com.google.mlkit.vision.text.TextRecognition
import com.google.mlkit.vision.text.latin.TextRecognizerOptions
import java.io.File
import java.net.URI
import java.net.URLDecoder
import java.util.Locale
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlin.coroutines.resume

/**
 * Parsed `redstart://trigger?host=...&cwd=...&prompt=...&agent=...&autoSend=true` deep-link / NFC tag payload.
 */
data class RedstartTriggerPayload(
    val cwd: String? = null,
    val prompt: String? = null,
    val agent: String? = null,
    val autoSend: Boolean = false,
    val host: String? = null,
)

object DeviceCaptureHelpers {
    private const val MAX_TRIGGER_URI_CHARS = 2048
    private const val MAX_TRIGGER_PROMPT_CHARS = 2048
    private const val MAX_TRIGGER_FIELD_CHARS = 512

    /**
     * Parses a `redstart://trigger?...` URI (from an NFC NDEF tag or shortcut deep link).
     * Pure JVM implementation so it can be unit-tested without Android framework stubs.
     */
    fun parseTriggerUri(rawUri: String?): RedstartTriggerPayload? {
        val text = rawUri?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        if (text.length > MAX_TRIGGER_URI_CHARS) return null
        if (IntentSecurityHelper.containsForbiddenChars(text, allowNewlines = false)) return null
        val parsed = runCatching { URI(text) }.getOrNull() ?: return null
        if (!parsed.scheme.equals("redstart", ignoreCase = true)) return null
        if (!parsed.host.equals("trigger", ignoreCase = true)) return null

        val params = parseTriggerParams(parsed.rawQuery.orEmpty())
        val cwd = validateTriggerField(params["cwd"], MAX_TRIGGER_FIELD_CHARS, allowNewlines = false) ?: return null
        val prompt = validateTriggerField(params["prompt"], MAX_TRIGGER_PROMPT_CHARS, allowNewlines = true) ?: return null
        val agent = validateTriggerField(params["agent"], MAX_TRIGGER_FIELD_CHARS, allowNewlines = false) ?: return null
        val host = validateTriggerField(params["host"], MAX_TRIGGER_FIELD_CHARS, allowNewlines = false) ?: return null
        val autoSend = params["autosend"].equals("true", ignoreCase = true) || params["autosend"] == "1"

        val cleanCwd = cwd.takeIf { it.isNotEmpty() }
        val cleanPrompt = prompt.takeIf { it.isNotEmpty() }
        val cleanAgent = agent.takeIf { it.isNotEmpty() }
        val cleanHost = host.takeIf { it.isNotEmpty() }
        if (cleanCwd == null && cleanPrompt == null && cleanAgent == null && cleanHost == null) return null
        return RedstartTriggerPayload(
            cwd = cleanCwd,
            prompt = cleanPrompt,
            agent = cleanAgent,
            autoSend = autoSend,
            host = cleanHost,
        )
    }

    private fun parseTriggerParams(rawQuery: String): Map<String, String> {
        if (rawQuery.isEmpty()) return emptyMap()
        val params = mutableMapOf<String, String>()
        for (pair in rawQuery.split('&')) {
            if (pair.isEmpty()) continue
            val eq = pair.indexOf('=')
            val key = if (eq >= 0) pair.substring(0, eq) else pair
            val value = if (eq >= 0) pair.substring(eq + 1) else ""
            val decodedKey = runCatching { URLDecoder.decode(key, "UTF-8") }.getOrDefault(key)
            val decodedVal = runCatching { URLDecoder.decode(value, "UTF-8") }.getOrDefault(value)
            if (decodedKey.isNotBlank()) {
                params[decodedKey.lowercase(Locale.ROOT)] = decodedVal.trim()
            }
        }
        return params
    }

    private fun validateTriggerField(raw: String?, maxLen: Int, allowNewlines: Boolean): String? {
        if (raw.isNullOrEmpty()) return ""
        if (raw.length > maxLen) return null
        if (IntentSecurityHelper.containsForbiddenChars(raw, allowNewlines = allowNewlines)) return null
        return raw
    }

    /**
     * Formats an opt-in location context tag for insertion into a prompt.
     */
    fun formatLocationContext(
        latitude: Double,
        longitude: Double,
        locality: String? = null,
        adminArea: String? = null,
        countryCode: String? = null,
    ): String {
        val placeParts = listOfNotNull(
            locality?.trim()?.takeIf { it.isNotEmpty() },
            adminArea?.trim()?.takeIf { it.isNotEmpty() },
            countryCode?.trim()?.takeIf { it.isNotEmpty() },
        )
        val coords = String.format(Locale.US, "%.4f, %.4f", latitude, longitude)
        return if (placeParts.isNotEmpty()) {
            "[Location: ${placeParts.joinToString(", ")} ($coords)]"
        } else {
            "[Location: $coords]"
        }
    }

    /**
     * Creates a temporary JPEG URI inside `cacheDir/captures/` backed by [FileProvider]
     * for camera capture (`ActivityResultContracts.TakePicture`).
     */
    fun createCameraCaptureUri(context: Context): Uri {
        val dir = File(context.cacheDir, "captures").apply { mkdirs() }
        // Clean up any stale captures older than 24 hours so cacheDir never grows unboundedly.
        val cutoff = System.currentTimeMillis() - 86_400_000L
        dir.listFiles()?.forEach { f ->
            if (f.lastModified() < cutoff) f.delete()
        }
        val file = File(dir, "capture_${System.currentTimeMillis()}.jpg")
        return FileProvider.getUriForFile(
            context,
            "${context.packageName}.fileprovider",
            file,
        )
    }

    /**
     * Deletes a temporary file previously created by [createCameraCaptureUri].
     */
    fun deleteCaptureUri(context: Context, uri: Uri?) {
        val name = uri?.lastPathSegment?.substringAfterLast('/') ?: return
        if (!name.startsWith("capture_")) return
        val file = File(File(context.cacheDir, "captures"), name)
        runCatching { file.delete() }
    }

    /**
     * Runs on-device ML Kit Latin text recognition (OCR) against a captured image URI.
     */
    suspend fun recognizeTextFromUri(context: Context, uri: Uri): Result<String> =
        withContext(Dispatchers.IO) {
            runCatching {
                val image = InputImage.fromFilePath(context, uri)
                val recognizer = TextRecognition.getClient(TextRecognizerOptions.DEFAULT_OPTIONS)
                try {
                    suspendCancellableCoroutine<String> { cont ->
                        recognizer.process(image)
                            .addOnSuccessListener { result ->
                                if (cont.isActive) cont.resume(result.text.trim())
                            }
                            .addOnFailureListener { err ->
                                if (cont.isActive) {
                                    cont.resumeWith(Result.failure(err))
                                }
                            }
                            .addOnCanceledListener {
                                if (cont.isActive) {
                                    cont.resumeWith(Result.failure(IllegalStateException("OCR canceled")))
                                }
                            }
                    }
                } finally {
                    recognizer.close()
                }
            }
        }

    /**
     * Fetches the device's coarse/last-known location on demand (never background-tracked)
     * and reverse-geocodes it into a compact `[Location: City, State (lat, lon)]` string.
     */
    @SuppressLint("MissingPermission")
    suspend fun resolveCurrentLocationTag(context: Context): Result<String> =
        withContext(Dispatchers.IO) {
            runCatching {
                val lm = context.getSystemService(Context.LOCATION_SERVICE) as? LocationManager
                    ?: error("Location service unavailable")
                val providers = listOf(
                    LocationManager.FUSED_PROVIDER,
                    LocationManager.NETWORK_PROVIDER,
                    LocationManager.GPS_PROVIDER,
                    LocationManager.PASSIVE_PROVIDER,
                )
                var best: Location? = null
                for (provider in providers) {
                    val loc = runCatching { lm.getLastKnownLocation(provider) }.getOrNull() ?: continue
                    if (best == null || loc.time > best.time) {
                        best = loc
                    }
                }
                val loc = best ?: error("No recent location available; ensure Location is enabled on your phone")
                val address = reverseGeocode(context, loc.latitude, loc.longitude)
                formatLocationContext(
                    latitude = loc.latitude,
                    longitude = loc.longitude,
                    locality = address?.locality ?: address?.subAdminArea,
                    adminArea = address?.adminArea,
                    countryCode = address?.countryCode,
                )
            }
        }

    private suspend fun reverseGeocode(context: Context, lat: Double, lon: Double): Address? {
        if (!Geocoder.isPresent()) return null
        val geocoder = Geocoder(context, Locale.getDefault())
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            suspendCancellableCoroutine { cont ->
                val listener = object : Geocoder.GeocodeListener {
                    override fun onGeocode(addresses: MutableList<Address>) {
                        if (cont.isActive) cont.resume(addresses.firstOrNull())
                    }

                    override fun onError(errorMessage: String?) {
                        if (cont.isActive) cont.resume(null)
                    }
                }
                runCatching {
                    geocoder.getFromLocation(lat, lon, 1, listener)
                }.onFailure {
                    if (cont.isActive) cont.resume(null)
                }
            }
        } else {
            @Suppress("DEPRECATION")
            runCatching { geocoder.getFromLocation(lat, lon, 1)?.firstOrNull() }.getOrNull()
        }
    }
}
