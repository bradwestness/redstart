package cc.westness.redstart

import java.util.Base64
import org.json.JSONArray
import uniffi.redstart_core.CoreEnqueuePromptRequest
import uniffi.redstart_core.CoreTakeQueuedPromptOutcome
import uniffi.redstart_core.CoreTakenQueuedPrompt
import uniffi.redstart_core.PromptImageAttachment
import uniffi.redstart_core.PromptResourceAttachment
import uniffi.redstart_core.coreBuildQueuePromptBlocksJson
import uniffi.redstart_core.coreDeleteQueuedPrompt
import uniffi.redstart_core.coreEnqueuePrompt
import uniffi.redstart_core.coreFetchPromptQueue
import uniffi.redstart_core.coreParseTakenQueuedPrompt
import uniffi.redstart_core.coreSendQueuedPromptNow
import uniffi.redstart_core.coreTakeQueuedPrompt

internal data class EnqueuePromptPayload(
    val sessionId: String,
    val agentId: String?,
    val cwd: String,
    val text: String,
    val images: List<PendingImageAttachment>,
    val resources: List<PromptResourceAttachment>,
    val audioClip: RecordedAudioClip?,
)

internal data class TakenQueuedPrompt(
    val text: String,
    val images: List<PendingImageAttachment>,
    val resources: List<PromptResourceAttachment>,
)

internal sealed interface TakeQueuedPromptResult {
    data class Taken(val prompt: TakenQueuedPrompt) : TakeQueuedPromptResult
    data object NotFound : TakeQueuedPromptResult
    data object Failed : TakeQueuedPromptResult
}

private fun EnqueuePromptPayload.toCore(): CoreEnqueuePromptRequest = CoreEnqueuePromptRequest(
    sessionId = sessionId,
    agentId = agentId,
    cwd = cwd,
    text = text,
    images = images.map { PromptImageAttachment(mimeType = it.mimeType, dataBase64 = it.dataBase64) },
    resources = resources,
    audioClip = audioClip?.attachment,
)

private fun CoreTakenQueuedPrompt.toUi(): TakenQueuedPrompt = TakenQueuedPrompt(
    text = text,
    images = images.map { img ->
        val bytes = runCatching { Base64.getDecoder().decode(img.dataBase64) }.getOrDefault(ByteArray(0))
        PendingImageAttachment(
            mimeType = img.mimeType,
            dataBase64 = img.dataBase64,
            previewBytes = bytes,
            label = img.label,
        )
    },
    resources = resources,
)

/**
 * Thin UniFFI facade over `redstart-core`'s `/api/queue` follow-up prompt queue REST client.
 */
internal object PromptQueueApi {
    fun fetchQueue(wsUrl: String, token: String?, sessionId: String): List<QueuedFollowUp>? =
        coreFetchPromptQueue(wsUrl, token, sessionId)?.map {
            QueuedFollowUp(
                id = it.id,
                text = it.text,
                displayLabel = it.displayLabel,
                remoteAttachmentCount = it.attachmentCount,
            )
        }

    internal fun buildPromptBlocksJson(req: EnqueuePromptPayload): JSONArray =
        JSONArray(coreBuildQueuePromptBlocksJson(req.toCore()))

    fun enqueuePrompt(wsUrl: String, token: String?, req: EnqueuePromptPayload): String? =
        coreEnqueuePrompt(wsUrl, token, req.toCore())

    internal fun parseTakenQueuedPromptJson(raw: String): TakenQueuedPrompt? =
        coreParseTakenQueuedPrompt(raw)?.toUi()

    fun takeQueuedPrompt(wsUrl: String, token: String?, id: String): TakeQueuedPromptResult =
        when (val outcome = coreTakeQueuedPrompt(wsUrl, token, id)) {
            is CoreTakeQueuedPromptOutcome.Taken -> TakeQueuedPromptResult.Taken(outcome.prompt.toUi())
            CoreTakeQueuedPromptOutcome.NotFound -> TakeQueuedPromptResult.NotFound
            CoreTakeQueuedPromptOutcome.Failed -> TakeQueuedPromptResult.Failed
        }

    fun deleteQueuedPrompt(wsUrl: String, token: String?, id: String): Boolean =
        coreDeleteQueuedPrompt(wsUrl, token, id)

    fun sendQueuedPromptNow(wsUrl: String, token: String?, id: String): Boolean =
        coreSendQueuedPromptNow(wsUrl, token, id)
}
