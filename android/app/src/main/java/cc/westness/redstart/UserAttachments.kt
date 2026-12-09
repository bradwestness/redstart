package cc.westness.redstart

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import org.json.JSONObject
import uniffi.redstart_core.PromptResourceAttachment
import java.net.URLDecoder

data class UserAttachmentUi(
    val kind: String,
    val label: String? = null,
    val mimeType: String? = null,
)

data class AttachmentChipUi(
    val kind: String,
    val text: String,
)

object UserAttachments {
    const val MAX_ATTACHMENTS = 32
    private const val MAX_LABEL_LEN = 160
    private const val MAX_MIME_LEN = 96
    private const val MAX_VISIBLE_FILE_CHIPS = 4
    private val MULTI_IMAGE_RE = Regex("""^\[(\d+)\s+images attached]$""", RegexOption.IGNORE_CASE)
    private val GENERIC_ATTACH_RE = Regex("""^\[(?:1 attachment|(\d+)\s+attachments)]$""", RegexOption.IGNORE_CASE)
    private val VOICE_CLIP_RE = Regex("""^\[Voice clip(?:\s+·\s+[^\]]+)?]$""")

    private fun sanitize(raw: String?, maxLen: Int): String? {
        if (raw == null) return null
        val cleaned = buildString(raw.length) {
            for (ch in raw) {
                if (ch.code >= 0x20 && ch.code != 0x7F) append(ch)
            }
        }.trim()
        if (cleaned.isEmpty()) return null
        return if (cleaned.length > maxLen) cleaned.substring(0, maxLen) else cleaned
    }

    private fun normalizeKind(raw: String?): String? = when (raw?.trim()?.lowercase()) {
        "image" -> "image"
        "audio" -> "audio"
        "file", "resource", "resource_link" -> "file"
        else -> null
    }

    fun labelFromUri(raw: String?): String? {
        val trimmed = raw?.trim().orEmpty()
        if (trimmed.isEmpty()) return null
        val noQuery = trimmed.substringBefore('?').substringBefore('#')
        val stripped = when {
            noQuery.startsWith("attachment://", ignoreCase = true) -> noQuery.substring(13)
            noQuery.startsWith("file://", ignoreCase = true) -> noQuery.substring(7)
            else -> noQuery
        }
        if (stripped.trim('/', '\\').isEmpty()) return null
        val base = stripped.split('/', '\\').lastOrNull { it.isNotEmpty() } ?: stripped
        val decoded = runCatching { URLDecoder.decode(base.replace("+", "%2B"), "UTF-8") }.getOrDefault(base)
        return sanitize(decoded, MAX_LABEL_LEN)
    }

    fun parseJsonArray(arr: JSONArray?): List<UserAttachmentUi> {
        if (arr == null || arr.length() == 0) return emptyList()
        val limit = arr.length().coerceAtMost(MAX_ATTACHMENTS)
        return buildList(limit) {
            for (i in 0 until limit) {
                val obj = arr.optJSONObject(i) ?: continue
                val kind = normalizeKind(obj.optString("kind")) ?: continue
                val rawLabel = if (obj.isNull("label")) null else obj.optString("label")
                val rawMime = when {
                    !obj.isNull("mime_type") -> obj.optString("mime_type")
                    !obj.isNull("mimeType") -> obj.optString("mimeType")
                    else -> null
                }
                add(
                    UserAttachmentUi(
                        kind = kind,
                        label = sanitize(rawLabel, MAX_LABEL_LEN),
                        mimeType = sanitize(rawMime, MAX_MIME_LEN),
                    ),
                )
            }
        }
    }

    fun parseRawJson(rawJson: String?): List<UserAttachmentUi> {
        if (rawJson.isNullOrBlank()) return emptyList()
        val obj = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        return parseJsonArray(obj.optJSONArray("attachments"))
    }

    fun fromComposer(
        images: List<PendingImageAttachment>,
        audioClip: RecordedAudioClip?,
        resources: List<PromptResourceAttachment>,
    ): List<UserAttachmentUi> = buildList {
        for (img in images) {
            if (size >= MAX_ATTACHMENTS) break
            add(UserAttachmentUi(kind = "image", mimeType = sanitize(img.mimeType, MAX_MIME_LEN)))
        }
        if (audioClip != null && size < MAX_ATTACHMENTS) {
            add(UserAttachmentUi(kind = "audio", mimeType = sanitize(audioClip.attachment.mimeType, MAX_MIME_LEN)))
        }
        for (res in resources) {
            if (size >= MAX_ATTACHMENTS) break
            add(
                UserAttachmentUi(
                    kind = "file",
                    label = sanitize(res.name, MAX_LABEL_LEN) ?: labelFromUri(res.uri),
                    mimeType = sanitize(res.mimeType, MAX_MIME_LEN),
                ),
            )
        }
    }

    private fun parseImageCountMarker(trimmed: String): Int {
        if (trimmed.equals("[Image attached]", ignoreCase = true)) return 1
        val match = MULTI_IMAGE_RE.matchEntire(trimmed) ?: return 0
        val count = match.groupValues[1].toIntOrNull() ?: 0
        return if (count > 0) count.coerceAtMost(MAX_ATTACHMENTS) else 0
    }

    private fun parseUploadedFileNote(trimmed: String): UserAttachmentUi? {
        if (!trimmed.startsWith("[Attached file:") || !trimmed.endsWith("]")) return null
        val inner = trimmed.substring("[Attached file:".length, trimmed.length - 1).trim()
        if (inner.isEmpty()) return null
        val parenIdx = inner.lastIndexOf(" (")
        val pathPart: String
        val mimePart: String?
        if (parenIdx >= 0 && inner.endsWith(")")) {
            pathPart = inner.substring(0, parenIdx).trim()
            mimePart = sanitize(inner.substring(parenIdx + 2, inner.length - 1), MAX_MIME_LEN)
        } else {
            pathPart = inner
            mimePart = null
        }
        return UserAttachmentUi(kind = "file", label = labelFromUri(pathPart), mimeType = mimePart)
    }

    private fun inferLineAttachments(trimmed: String): List<UserAttachmentUi> {
        val imgCount = parseImageCountMarker(trimmed)
        if (imgCount > 0) return List(imgCount) { UserAttachmentUi(kind = "image") }
        if (VOICE_CLIP_RE.matches(trimmed)) return listOf(UserAttachmentUi(kind = "audio"))
        parseUploadedFileNote(trimmed)?.let { return listOf(it) }
        if (trimmed.startsWith("[Attached:") && trimmed.endsWith("]")) {
            val inner = trimmed.substring("[Attached:".length, trimmed.length - 1)
            return inner.split(',').mapNotNull { part ->
                labelFromUri(part)?.let { UserAttachmentUi(kind = "file", label = it) }
            }.take(MAX_ATTACHMENTS)
        }
        if (trimmed.startsWith("[Attached ") && trimmed.endsWith("]")) {
            val inner = trimmed.substring("[Attached ".length, trimmed.length - 1)
            return labelFromUri(inner)?.let { listOf(UserAttachmentUi(kind = "file", label = it)) }.orEmpty()
        }
        return emptyList()
    }

    private fun isGenericAttachmentCountMarker(trimmed: String): Boolean {
        val m = GENERIC_ATTACH_RE.matchEntire(trimmed) ?: return false
        val num = m.groupValues[1]
        return num.isEmpty() || (num.toIntOrNull() ?: 0) > 0
    }

    private fun isAttachmentTrailerLine(trimmed: String): Boolean =
        (trimmed.startsWith("[Attached ") && trimmed.endsWith("]")) ||
            (trimmed.startsWith("[Attached:") && trimmed.endsWith("]")) ||
            parseImageCountMarker(trimmed) > 0 ||
            isGenericAttachmentCountMarker(trimmed) ||
            VOICE_CLIP_RE.matches(trimmed)

    fun inferLegacyFromBody(body: String): List<UserAttachmentUi> {
        if (body.isBlank()) return emptyList()
        val lines = body.replace("\r\n", "\n").trimEnd('\n').split('\n')
        val groups = ArrayList<List<UserAttachmentUi>>()
        for (i in lines.lastIndex downTo 0) {
            val trimmed = lines[i].trim()
            val found = inferLineAttachments(trimmed)
            if (found.isNotEmpty()) {
                groups.add(found)
            } else {
                if (trimmed.endsWith("[Image attached]") && trimmed.length > "[Image attached]".length) {
                    groups.add(listOf(UserAttachmentUi(kind = "image")))
                }
                break
            }
        }
        return buildList {
            for (g in groups.lastIndex downTo 0) {
                for (att in groups[g]) {
                    if (size >= MAX_ATTACHMENTS) return@buildList
                    add(att)
                }
            }
        }
    }

    fun stripAttachmentTrailers(body: String): String {
        if (body.isEmpty()) return ""
        val lines = body.replace("\r\n", "\n").trimEnd('\n').split('\n')
        var end = lines.size
        while (end > 0 && isAttachmentTrailerLine(lines[end - 1].trim())) {
            end -= 1
        }
        if (end == 0) return ""
        val joined = lines.subList(0, end).joinToString("\n").trim()
        return if (joined.endsWith("[Image attached]")) {
            joined.removeSuffix("[Image attached]").trim()
        } else {
            joined
        }
    }

    fun mergeAttachments(
        existing: List<UserAttachmentUi>,
        incoming: List<UserAttachmentUi>,
    ): List<UserAttachmentUi> = when {
        existing.isEmpty() -> incoming.take(MAX_ATTACHMENTS)
        incoming.isEmpty() -> existing.take(MAX_ATTACHMENTS)
        incoming.size > existing.size -> incoming.take(MAX_ATTACHMENTS)
        else -> existing.take(MAX_ATTACHMENTS)
    }

    fun resolveForDisplay(
        body: String,
        attachments: List<UserAttachmentUi>,
        legacyImageCount: Int,
    ): Pair<String, List<UserAttachmentUi>> {
        val resolved = when {
            attachments.isNotEmpty() -> attachments.take(MAX_ATTACHMENTS)
            legacyImageCount > 0 -> List(legacyImageCount.coerceAtMost(MAX_ATTACHMENTS)) {
                UserAttachmentUi(kind = "image")
            }
            else -> inferLegacyFromBody(body)
        }
        if (resolved.isEmpty()) return body to emptyList()
        return stripAttachmentTrailers(body) to resolved
    }

    fun attachmentsSignature(attachments: List<UserAttachmentUi>): String =
        if (attachments.isEmpty()) "" else attachments.joinToString(",") { "${it.kind}:${it.label.orEmpty()}" }

    fun summarizeChips(attachments: List<UserAttachmentUi>): List<AttachmentChipUi> {
        var imageCount = 0
        var audioCount = 0
        val files = ArrayList<UserAttachmentUi>()
        for (att in attachments) {
            when (att.kind) {
                "image" -> imageCount += 1
                "audio" -> audioCount += 1
                else -> files.add(att)
            }
        }
        return buildList {
            if (imageCount > 0) {
                add(
                    AttachmentChipUi(
                        kind = "image",
                        text = if (imageCount == 1) "1 image attached" else "$imageCount images attached",
                    ),
                )
            }
            if (audioCount > 0) {
                add(
                    AttachmentChipUi(
                        kind = "audio",
                        text = if (audioCount == 1) "Voice clip" else "$audioCount voice clips",
                    ),
                )
            }
            for (file in files.take(MAX_VISIBLE_FILE_CHIPS)) {
                add(AttachmentChipUi(kind = "file", text = file.label ?: "Attached file"))
            }
            if (files.size > MAX_VISIBLE_FILE_CHIPS) {
                val rem = files.size - MAX_VISIBLE_FILE_CHIPS
                add(
                    AttachmentChipUi(
                        kind = "file",
                        text = "+$rem more ${if (rem == 1) "file" else "files"}",
                    ),
                )
            }
        }
    }

    fun userChatFromPersisted(id: String, body: String, rawJson: String?): TimelineItem.Chat {
        val atts = parseRawJson(rawJson).ifEmpty { inferLegacyFromBody(body) }
        return TimelineItem.Chat(
            id = id,
            sender = "You",
            body = body,
            imageCount = atts.count { it.kind == "image" },
            attachments = atts,
        )
    }

    fun userChatFromSnapshot(id: String, row: JSONObject): TimelineItem.Chat {
        val body = if (row.isNull("body")) "" else row.optString("body", "")
        val rawJson = if (row.isNull("raw_json")) null else row.optString("raw_json").takeIf { it.isNotBlank() }
        val atts = parseJsonArray(row.optJSONArray("attachments"))
            .ifEmpty { parseRawJson(rawJson) }
            .ifEmpty { inferLegacyFromBody(body) }
        return TimelineItem.Chat(
            id = id,
            sender = "You",
            body = body,
            imageCount = atts.count { it.kind == "image" },
            attachments = atts,
        )
    }

    fun mergeLiveUserChat(out: MutableList<TimelineItem>, delta: TimelineItem.Chat) {
        val last = out.lastOrNull() as? TimelineItem.Chat
        if (last == null || last.sender != "You") {
            out.add(delta)
            return
        }
        val lastNorm = stripAttachmentTrailers(last.body)
        val deltaNorm = stripAttachmentTrailers(delta.body)
        val sameUser = (lastNorm.isNotEmpty() && lastNorm == deltaNorm) ||
            (lastNorm.isEmpty() && deltaNorm.isEmpty() && last.attachments.isNotEmpty() && delta.attachments.isNotEmpty() &&
                last.attachments.first().kind == delta.attachments.first().kind)
        if (sameUser) {
            val merged = mergeAttachments(last.attachments, delta.attachments)
            out[out.lastIndex] = last.copy(
                attachments = merged,
                imageCount = merged.count { it.kind == "image" }.coerceAtLeast(maxOf(last.imageCount, delta.imageCount)),
            )
        } else {
            out.add(delta)
        }
    }

    private fun matchHostSeededTextEcho(last: TimelineItem.Chat, incoming: String): Int? {
        val raw = incoming.replace("\r\n", "\n")
        val target = stripAttachmentTrailers(last.body).replace("\r\n", "\n")
        val strippedIncoming = stripAttachmentTrailers(raw)
        if (strippedIncoming.isEmpty()) {
            if (raw.isBlank()) return last.echoTextCursor
            val inferred = inferLegacyFromBody(raw)
            val existingAtts = last.attachments.ifEmpty { inferLegacyFromBody(last.body) }
            val matchesAtts = inferred.isNotEmpty() &&
                existingAtts.isNotEmpty() &&
                inferred.all { att -> existingAtts.any { it.kind == att.kind } }
            return if (matchesAtts || (target.isEmpty() && last.body.trim() == raw.trim())) {
                last.echoTextCursor
            } else {
                null
            }
        }
        if (target.isEmpty()) return null
        val cursor = last.echoTextCursor.coerceIn(0, target.length)
        val remaining = target.substring(cursor)
        val tailMatches = remaining.isNotEmpty() && (
            strippedIncoming == remaining ||
                (raw.startsWith(remaining) && stripAttachmentTrailers(raw.substring(remaining.length)).isEmpty())
            )
        return when {
            remaining.startsWith(raw) -> cursor + raw.length
            cursor == 0 && strippedIncoming == target -> target.length
            tailMatches -> target.length
            else -> null
        }
    }

    fun appendUserTextDelta(
        list: MutableList<TimelineItem>,
        newId: String,
        text: String,
        dedupeLiveEcho: Boolean,
        onNewUserTurn: () -> Unit,
    ) {
        if (text.isEmpty()) return
        val last = list.lastOrNull()
        if (last is TimelineItem.Chat && last.sender == "You") {
            if (!dedupeLiveEcho || last.fromUserChunk) {
                list[list.lastIndex] = last.copy(body = last.body + text)
                return
            }
            val nextCursor = matchHostSeededTextEcho(last, text)
            if (nextCursor != null) {
                if (nextCursor != last.echoTextCursor) {
                    list[list.lastIndex] = last.copy(echoTextCursor = nextCursor)
                }
                return
            }
        }
        onNewUserTurn()
        list.add(TimelineItem.Chat(id = newId, sender = "You", body = text, fromUserChunk = true))
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun UserAttachmentChipsRow(
    chips: List<AttachmentChipUi>,
    modifier: Modifier = Modifier,
) {
    if (chips.isEmpty()) return
    FlowRow(
        modifier = modifier,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        chips.forEach { chip ->
            val icon = when (chip.kind) {
                "image" -> Icons.Default.Image
                "audio" -> Icons.Default.Mic
                else -> Icons.Default.AttachFile
            }
            Surface(
                shape = RoundedCornerShape(999.dp),
                color = MaterialTheme.colorScheme.primary.copy(alpha = 0.10f),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.28f)),
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        imageVector = icon,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.size(13.dp),
                    )
                    Text(
                        text = chip.text,
                        style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                        color = MaterialTheme.colorScheme.primary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}
