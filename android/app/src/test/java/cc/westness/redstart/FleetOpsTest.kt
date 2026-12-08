package cc.westness.redstart

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class FleetOpsTest {
    @Test
    fun parsesHomelabOpApprovalAndPhoneInputFrames() {
        val homelabFrame = JSONObject().apply {
            put("action", "homelab_op_approval")
            put("id", "op-abc")
            put("kind", "homelab_op")
            put("title", "Approve restart_service: caddy.service")
            put("reason", "Reload TLS certificates")
            put("command_preview", "systemctl --user restart caddy.service")
            put("host_name", "homelab-1")
        }
        val ev = parsePhoneBridgeEvent(homelabFrame)
        assertTrue(ev is PhoneBridgeEvent.HumanOpRequested)
        val op = (ev as PhoneBridgeEvent.HumanOpRequested).op
        assertEquals("op-abc", op.id)
        assertTrue(op.isHomelabOp)
        assertFalse(op.isMediaInput)
        assertEquals("Reload TLS certificates", op.prompt)
        assertEquals("systemctl --user restart caddy.service", op.commandPreview)
        assertEquals("homelab-1", op.hostName)

        val scanFrame = JSONObject().apply {
            put("action", "request_phone_input")
            put("id", "op-scan")
            put("kind", "phone_input")
            put("input_kind", "document_scan")
            put("prompt", "Scan receipt for expense report")
            put("options", JSONArray(listOf("Skip", "Later")))
        }
        val scanEv = parsePhoneBridgeEvent(scanFrame) as PhoneBridgeEvent.HumanOpRequested
        assertEquals("op-scan", scanEv.op.id)
        assertFalse(scanEv.op.isHomelabOp)
        assertTrue(scanEv.op.isMediaInput)
        assertEquals(listOf("Skip", "Later"), scanEv.op.options)
    }

    @Test
    fun appliesRequestDeduplicationAndResolvedCleanupToState() {
        val op = PendingHumanOpUi(
            id = "op-1",
            kind = "phone_input",
            inputKind = "confirm",
            title = "Confirm deploy",
            prompt = "Push image?",
        )
        val s0 = RedstartUiState()
        val s1 = applyPhoneBridgeEventToState(s0, PhoneBridgeEvent.HumanOpRequested(op))
        assertEquals(1, s1.pendingHumanOps.size)
        assertEquals(1, s1.hapticEventSeq)

        // Duplicate ID should not add a duplicate dialog entry.
        val s2 = applyPhoneBridgeEventToState(s1, PhoneBridgeEvent.HumanOpRequested(op))
        assertEquals(1, s2.pendingHumanOps.size)

        val resolvedEv = parsePhoneBridgeEvent(
            JSONObject().apply {
                put("action", "human_op_resolved")
                put("id", "op-1")
            },
        )
        assertNotNull(resolvedEv)
        val s3 = applyPhoneBridgeEventToState(s2, resolvedEv!!)
        assertTrue(s3.pendingHumanOps.isEmpty())
    }

    @Test
    fun parsesPendingOpsListAndSerializesReplyPayload() {
        val listJson = JSONObject().apply {
            put(
                "pending",
                JSONArray().put(
                    JSONObject().apply {
                        put("id", "op-9")
                        put("kind", "phone_input")
                        put("input_kind", "text")
                        put("prompt", "Enter OTP")
                    },
                ),
            )
        }
        val parsed = parsePendingHumanOpsResponse(listJson)
        assertEquals(1, parsed.size)
        assertEquals("op-9", parsed[0].id)

        val payload = HumanOpReplyPayload(
            approved = true,
            text = "482910",
            attachmentPath = "/tmp/uploads/receipt.jpg",
            mimeType = "image/jpeg",
        ).toJson()
        assertTrue(payload.getBoolean("approved"))
        assertEquals("482910", payload.getString("text"))
        assertEquals("/tmp/uploads/receipt.jpg", payload.getString("attachment_path"))
        assertEquals("image/jpeg", payload.getString("mime_type"))
        assertNull(parsePendingHumanOp(JSONObject().apply { put("id", "") }))
    }

    @Test
    fun hostSwitchClearsPendingHumanOpsToPreventCrossHostLeak() {
        val hostAOp = PendingHumanOpUi(
            id = "op-host-a",
            kind = "homelab_op",
            title = "Approve restart",
            prompt = "Restart caddy on Host A",
            hostName = "host-a",
        )
        val stateOnHostA = RedstartUiState(
            url = "wss://host-a.ts.net/acp",
            pendingHumanOps = listOf(hostAOp),
        )
        val afterSwitch = SessionLifecycleReducers.applyConnectStart(
            current = stateOnHostA,
            trimmedUrl = "wss://host-b.ts.net/acp",
            cwd = ".",
            token = "tok-b",
            hostName = "Host B",
            isAutoReconnect = false,
            switchingTarget = true,
            switchingHost = true,
        )
        assertTrue(afterSwitch.pendingHumanOps.isEmpty())
    }

    @Test
    fun reconcilePrunesStaleOpsWhilePreservingInFlightWsOps() {
        val staleOp = PendingHumanOpUi(id = "op-stale", kind = "phone_input", title = "Old", prompt = "Old")
        val keptOp = PendingHumanOpUi(id = "op-live", kind = "phone_input", title = "Live", prompt = "Live")
        val newWsOp = PendingHumanOpUi(id = "op-ws-new", kind = "homelab_op", title = "New", prompt = "New")
        val serverOnlyOp = PendingHumanOpUi(id = "op-server", kind = "phone_input", title = "Srv", prompt = "Srv")

        val beforeIds = setOf("op-stale", "op-live")
        val current = listOf(staleOp, keptOp, newWsOp)
        val serverPending = listOf(keptOp, serverOnlyOp)

        val reconciled = reconcilePendingHumanOps(current, serverPending, beforeIds)
        assertEquals(listOf("op-live", "op-server", "op-ws-new"), reconciled.map { it.id })

        val afterRemove = removePendingHumanOp(reconciled, "op-live")
        assertEquals(listOf("op-server", "op-ws-new"), afterRemove.map { it.id })
    }

    @Test
    fun resolveRespondAttemptsDistinguishesDeliveredNotFoundAndFailure() {
        assertEquals(
            HumanOpRespondResult.DELIVERED,
            resolveRespondAttempts(listOf(404 to "Not Found", 200 to """{"ok":true}""")),
        )
        assertEquals(
            HumanOpRespondResult.NOT_FOUND,
            resolveRespondAttempts(listOf(404 to """{"error":"no active pending prompt with id `op-1`"}""")),
        )
        assertEquals(
            HumanOpRespondResult.NOT_FOUND,
            resolveRespondAttempts(listOf(404 to "", 410 to "")),
        )
        assertEquals(
            HumanOpRespondResult.FAILED,
            resolveRespondAttempts(listOf(502 to "Bad Gateway")),
        )
        assertEquals(
            HumanOpRespondResult.FAILED,
            resolveRespondAttempts(emptyList()),
        )
        assertTrue(isDefinitiveOpNotFoundBody("""{"error":"no active pending prompt with id `op-1`"}"""))
        assertFalse(isDefinitiveOpNotFoundBody("<html>404 Not Found</html>"))
    }

    @Test
    fun reconcileDoesNotResurrectOpsResolvedLocallyOrViaWsDuringInFlightFetch() {
        val localOp = PendingHumanOpUi(id = "op-local", kind = "phone_input", title = "Local", prompt = "Local")
        val wsOp = PendingHumanOpUi(id = "op-ws", kind = "homelab_op", title = "WS", prompt = "WS")
        val otherOp = PendingHumanOpUi(id = "op-live", kind = "phone_input", title = "Live", prompt = "Live")
        val url = "wss://host-a.ts.net/acp"

        val beforeFetch = RedstartUiState(
            url = url,
            pendingHumanOps = listOf(localOp, wsOp),
        )
        val beforeIds = beforeFetch.pendingHumanOps.mapTo(mutableSetOf()) { it.id }

        // While GET /api/fleet/ops/pending is in flight, user resolves op-local locally
        // and another device resolves op-ws via WebSocket.
        val afterLocalDismiss = dismissPendingHumanOpInState(beforeFetch, "op-local")
        val afterWsResolve = applyPhoneBridgeEventToState(afterLocalDismiss, PhoneBridgeEvent.HumanOpResolved("op-ws"))
        assertTrue(afterWsResolve.pendingHumanOps.isEmpty())

        // Stale HTTP response arrives containing both already-resolved ops plus one still-live op.
        val reconciled = reconcilePendingHumanOpsInState(
            state = afterWsResolve,
            url = url,
            serverPending = listOf(localOp, wsOp, otherOp),
            beforeIds = beforeIds,
        )
        assertEquals(listOf("op-live"), reconciled.pendingHumanOps.map { it.id })

        // Host switch clears resolvedHumanOpIds as well as pendingHumanOps.
        val afterHostSwitch = SessionLifecycleReducers.applyConnectStart(
            current = reconciled,
            trimmedUrl = "wss://host-b.ts.net/acp",
            cwd = ".",
            token = "tok-b",
            hostName = "Host B",
            isAutoReconnect = false,
            switchingTarget = true,
            switchingHost = true,
        )
        assertTrue(afterHostSwitch.pendingHumanOps.isEmpty())
        assertTrue(afterHostSwitch.resolvedHumanOpIds.isEmpty())

        // Resolved ID history stays bounded at 128 entries.
        var bounded = emptyList<String>()
        for (i in 1..200) {
            bounded = recordResolvedHumanOpId(bounded, "op-$i")
        }
        assertEquals(128, bounded.size)
        assertEquals("op-73", bounded.first())
        assertEquals("op-200", bounded.last())
    }
}
