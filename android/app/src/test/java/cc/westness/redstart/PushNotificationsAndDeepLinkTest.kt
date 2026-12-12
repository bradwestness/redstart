package cc.westness.redstart

import android.app.Application
import android.content.Context
import android.content.Intent
import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.io.BufferedInputStream
import java.io.Closeable
import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33])
class PushNotificationsAndDeepLinkTest {
    private lateinit var app: Application

    @Before
    fun setUp() {
        app = ApplicationProvider.getApplicationContext()
        app.getSharedPreferences("redstart_push_prefs", Context.MODE_PRIVATE).edit().clear().commit()
        app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE).edit().clear().commit()
    }

    @Test
    fun parseOpenDeepLink_validatesHostSessionAndAgent() {
        val full = IntentSecurityHelper.parseOpenDeepLink(
            "redstart://open?host_id=host-uuid-1&host_name=Workstation&session_id=sess-42&agent_id=agy",
        )
        assertNotNull(full)
        assertEquals("host-uuid-1", full?.hostId)
        assertEquals("sess-42", full?.sessionId)
        assertEquals("agy", full?.agentId)

        val hostOnly = IntentSecurityHelper.parseOpenDeepLink("redstart://open?host_id=host-uuid-2")
        assertNotNull(hostOnly)
        assertEquals("host-uuid-2", hostOnly?.hostId)
        assertNull(hostOnly?.sessionId)
        assertNull(hostOnly?.agentId)

        // Reject missing host_id, path traversal agent_id, control chars, or wrong host.
        assertNull(IntentSecurityHelper.parseOpenDeepLink("redstart://open?session_id=s1"))
        assertNull(IntentSecurityHelper.parseOpenDeepLink("redstart://open?host_id=h1&agent_id=../evil"))
        assertNull(IntentSecurityHelper.parseOpenDeepLink("redstart://open?host_id=h1\u202Eevil"))
        assertNull(IntentSecurityHelper.parseOpenDeepLink("redstart://connect?host_id=h1"))
        assertNull(IntentSecurityHelper.parseOpenDeepLink("https://evil.example/open?host_id=h1"))
    }

    @Test
    fun shouldStartTurnService_skipsFgsWhenPushActiveExceptHandsFreeModeOrOptIn() {
        val baseState = RedstartUiState(activeHostId = "host-local-1", isHandsFreeMode = false)

        // Default: no push configured -> start FGS as fallback.
        assertTrue(UnifiedPushManager.shouldStartTurnService(app, baseState))

        // Once host has enabled push -> skip FGS during normal background turns.
        UnifiedPushManager.setHasEnabledPushForHost(app, "host-local-1", true)
        assertFalse(UnifiedPushManager.shouldStartTurnService(app, baseState))

        // Hands-Free Mode ALWAYS keeps FGS active even when push is configured.
        assertTrue(UnifiedPushManager.shouldStartTurnService(app, baseState.copy(isHandsFreeMode = true)))

        // Notification action exemption ALWAYS keeps FGS active.
        assertTrue(UnifiedPushManager.shouldStartTurnService(app, baseState, allowFromNotificationAction = true))

        // User opt-in ("Keep live turn status in status bar") keeps FGS active.
        UnifiedPushManager.setKeepLiveTurnStatusEnabled(app, true)
        assertTrue(UnifiedPushManager.shouldStartTurnService(app, baseState))

        // Other hosts without push still use FGS fallback.
        UnifiedPushManager.setKeepLiveTurnStatusEnabled(app, false)
        assertTrue(UnifiedPushManager.shouldStartTurnService(app, baseState.copy(activeHostId = "host-other")))
    }

    @Test
    fun unifiedPushReceiver_rejectsForgedTokensAndCrossHostSpoofing() {
        val prefs = app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE)
        HostProfileStore.saveRegistry(
            prefs,
            HostRegistryState(
                activeHostId = "local-h1",
                hosts = listOf(
                    SavedHostProfile(
                        id = "local-h1",
                        serverHostId = "srv-uuid-1",
                        name = "Workstation",
                        baseUrl = "wss://box1.tail.ts.net/acp",
                    ),
                    SavedHostProfile(
                        id = "local-h2",
                        serverHostId = "srv-uuid-2",
                        name = "Server Two",
                        baseUrl = "wss://box2.tail.ts.net/acp",
                    ),
                ),
            ),
        )

        val token = UnifiedPushManager.registerWithDistributor(app, "local-h1", "io.heckel.ntfy")
        val receiver = UnifiedPushReceiver()
        val nm = app.getSystemService(Context.NOTIFICATION_SERVICE) as android.app.NotificationManager
        val shadowNm = shadowOf(nm)

        // 1. Forged unknown token must be dropped.
        val forged = Intent(UnifiedPushManager.ACTION_CONNECTOR_MESSAGE).apply {
            putExtra(UnifiedPushManager.EXTRA_TOKEN, "forged-token")
            putExtra(
                UnifiedPushManager.EXTRA_MESSAGE,
                """{"v":1,"event":"permission","title":"Approve","body":"rm -rf","host_id":"srv-uuid-1"}""",
            )
        }
        receiver.onReceive(app, forged)
        assertEquals(0, shadowNm.allNotifications.size)

        // 2. Valid token for host-1 carrying host-2's host_id must be dropped (cross-host spoof).
        val crossHost = Intent(UnifiedPushManager.ACTION_CONNECTOR_MESSAGE).apply {
            putExtra(UnifiedPushManager.EXTRA_TOKEN, token)
            putExtra(
                UnifiedPushManager.EXTRA_MESSAGE,
                """{"v":1,"event":"permission","title":"Approve","body":"run","host_id":"srv-uuid-2"}""",
            )
        }
        receiver.onReceive(app, crossHost)
        assertEquals(0, shadowNm.allNotifications.size)

        // 3. Valid payload parsing sanitizes BiDi/control chars and rejects invalid agent_id.
        val parsed = UnifiedPushReceiver.parsePushPayload(
            """{"v":1,"event":"permission","title":"Approve\nNow","body":"Run cargo test","host_id":"srv-uuid-1","host_name":"Workstation","agent_id":"../bad","session_id":"sess-9"}""",
        )
        assertNotNull(parsed)
        assertEquals("Approve Now", parsed?.title)
        assertNull(parsed?.agentId)
        assertEquals("sess-9", parsed?.sessionId)
    }

    @Test
    fun pushApiClient_parsesRedactedEndpointsList() {
        val raw = JSONObject(
            """
            {
              "host_id": "srv-uuid-1",
              "host_name": "Workstation",
              "has_enabled_endpoints": true,
              "endpoints": [
                {
                  "id": "push-abc",
                  "label": "Tailnet ntfy",
                  "kind": "ntfy",
                  "url": "https://ntfy.tail.ts.net/redstart",
                  "has_auth_token": true,
                  "events": ["permission", "turn_completed"],
                  "enabled": true,
                  "last_status": "ok"
                }
              ]
            }
            """.trimIndent(),
        )
        val parsed = PushApiClient.parseEndpointsResponse(raw)
        assertEquals("srv-uuid-1", parsed.hostId)
        assertTrue(parsed.hasEnabledEndpoints)
        assertEquals(1, parsed.endpoints.size)
        assertEquals("Tailnet ntfy", parsed.endpoints[0].label)
        assertTrue(parsed.endpoints[0].hasAuthToken)
        assertEquals(listOf("permission", "turn_completed"), parsed.endpoints[0].events)
    }

    @Test
    fun unifiedPush_unregisterDeletesServerEndpointAndRestoresFgsFallback() {
        val deviceId = UnifiedPushManager.deviceId(app)
        val endpoints = CopyOnWriteArrayList(
            listOf(
                JSONObject()
                    .put("id", "push-up-1")
                    .put("label", "Android")
                    .put("kind", "unifiedpush")
                    .put("url", "https://up.example/ep1")
                    .put("events", JSONArray(PushApiClient.DEFAULT_EVENTS))
                    .put("enabled", true)
                    .put("device_id", deviceId),
            ),
        )
        val deletedIds = CopyOnWriteArrayList<String>()
        val server = TestPushHttpServer(endpoints, deletedIds)
        try {
            val wsUrl = "ws://127.0.0.1:${server.port}/acp"
            saveSingleHost("local-h1", "srv-uuid-1", wsUrl)

            val token = UnifiedPushManager.registerWithDistributor(app, "local-h1", "io.heckel.ntfy")
            UnifiedPushManager.recordEndpointForToken(app, token, "https://up.example/ep1")
            UnifiedPushManager.setHasEnabledPushForHost(app, "local-h1", true)
            val baseState = RedstartUiState(activeHostId = "local-h1", isHandsFreeMode = false)
            assertFalse(UnifiedPushManager.shouldStartTurnService(app, baseState))

            UnifiedPushManager.unregisterForHost(app, "local-h1")
            // Local bypass must be cleared immediately even before network cleanup finishes.
            assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, "local-h1"))
            assertTrue(UnifiedPushManager.shouldStartTurnService(app, baseState))

            val cleaned = UnifiedPushReceiver.cleanupUnregisteredHost(app, "local-h1")
            assertTrue(cleaned)
            assertEquals(listOf("push-up-1"), deletedIds.toList())
            assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, "local-h1"))
            assertTrue(UnifiedPushManager.shouldStartTurnService(app, baseState))

            // When another enabled ntfy target remains on the host, cleanup removes only this
            // device's unifiedpush target and refreshes hasEnabledPushForHost back to true.
            endpoints.add(
                JSONObject()
                    .put("id", "push-up-2")
                    .put("label", "Android")
                    .put("kind", "unifiedpush")
                    .put("url", "https://up.example/ep2")
                    .put("events", JSONArray(PushApiClient.DEFAULT_EVENTS))
                    .put("enabled", true)
                    .put("device_id", deviceId),
            )
            endpoints.add(
                JSONObject()
                    .put("id", "push-ntfy-1")
                    .put("label", "Tailnet ntfy")
                    .put("kind", "ntfy")
                    .put("url", "https://ntfy.example/redstart")
                    .put("events", JSONArray(PushApiClient.DEFAULT_EVENTS))
                    .put("enabled", true),
            )
            assertTrue(UnifiedPushReceiver.cleanupUnregisteredHost(app, "local-h1"))
            assertEquals(listOf("push-up-1", "push-up-2"), deletedIds.toList())
            assertTrue(UnifiedPushManager.hasEnabledPushForHost(app, "local-h1"))
        } finally {
            server.close()
        }
    }

    @Test
    fun unifiedPush_receiverUnregisteredAndFailedClearFgsBypassAndDeleteServerEndpoint() {
        val deviceId = UnifiedPushManager.deviceId(app)
        val endpoints = CopyOnWriteArrayList(
            listOf(
                JSONObject()
                    .put("id", "push-up-revoked")
                    .put("label", "Android")
                    .put("kind", "unifiedpush")
                    .put("url", "https://up.example/revoked")
                    .put("events", JSONArray(PushApiClient.DEFAULT_EVENTS))
                    .put("enabled", true)
                    .put("device_id", deviceId),
            ),
        )
        val deleteLatch = CountDownLatch(1)
        val deletedIds = CopyOnWriteArrayList<String>()
        val server = TestPushHttpServer(endpoints, deletedIds, onDeleteAfterReply = { deleteLatch.countDown() })
        try {
            val wsUrl = "ws://127.0.0.1:${server.port}/acp"
            saveSingleHost("local-h1", "srv-uuid-1", wsUrl)

            val token = UnifiedPushManager.registerWithDistributor(app, "local-h1", "io.heckel.ntfy")
            UnifiedPushManager.recordEndpointForToken(app, token, "https://up.example/revoked")
            UnifiedPushManager.setHasEnabledPushForHost(app, "local-h1", true)

            val receiver = UnifiedPushReceiver()
            receiver.onReceive(
                app,
                Intent(UnifiedPushManager.ACTION_CONNECTOR_UNREGISTERED).apply {
                    putExtra(UnifiedPushManager.EXTRA_TOKEN, token)
                },
            )

            assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, "local-h1"))
            assertNull(UnifiedPushManager.registeredEndpointForHost(app, "local-h1"))
            assertTrue(
                "Expected background DELETE for revoked UnifiedPush endpoint",
                deleteLatch.await(3, TimeUnit.SECONDS),
            )
            assertEquals(listOf("push-up-revoked"), deletedIds.toList())
            assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, "local-h1"))

            // REGISTRATION_FAILED must also clear hasEnabledPushForHost and store the error message.
            val token2 = UnifiedPushManager.registerWithDistributor(app, "local-h1", "io.heckel.ntfy")
            UnifiedPushManager.setHasEnabledPushForHost(app, "local-h1", true)
            receiver.onReceive(
                app,
                Intent(UnifiedPushManager.ACTION_CONNECTOR_REGISTRATION_FAILED).apply {
                    putExtra(UnifiedPushManager.EXTRA_TOKEN, token2)
                    putExtra(UnifiedPushManager.EXTRA_MESSAGE, "Quota exceeded")
                },
            )
            assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, "local-h1"))
            assertEquals("Quota exceeded", UnifiedPushManager.lastErrorForHost(app, "local-h1"))
        } finally {
            server.close()
        }
    }

    @Test
    fun unifiedPush_newEndpointUnregisterRaceDeletesStaleEndpointAndKeepsFgsEnabled() {
        val endpoints = CopyOnWriteArrayList<JSONObject>()
        val deletedIds = CopyOnWriteArrayList<String>()
        val server = TestPushHttpServer(
            endpoints = endpoints,
            deletedIds = deletedIds,
            onUpsertBeforeReply = {
                // Simulate user tapping Unregister while POST /api/push/endpoints is in flight!
                UnifiedPushManager.unregisterForHost(app, "local-h1")
            },
        )
        try {
            val wsUrl = "ws://127.0.0.1:${server.port}/acp"
            saveSingleHost("local-h1", "srv-uuid-1", wsUrl)

            val token = UnifiedPushManager.registerWithDistributor(app, "local-h1", "io.heckel.ntfy")
            UnifiedPushManager.recordEndpointForToken(app, token, "https://up.example/raced")

            val synced = UnifiedPushReceiver.syncEndpointToHost(app, "local-h1", "https://up.example/raced")
            assertFalse("Raced sync must not report success after mid-flight unregister", synced)
            assertEquals(listOf("push-created-1"), deletedIds.toList())
            assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, "local-h1"))
            assertTrue(
                UnifiedPushManager.shouldStartTurnService(
                    app,
                    RedstartUiState(activeHostId = "local-h1", isHandsFreeMode = false),
                ),
            )
        } finally {
            server.close()
        }
    }

    @Test
    fun unifiedPush_handleNewEndpointFinishesGoAsyncWithinTimeoutWhenHostStalls() {
        val stallSocket = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val accepted = CountDownLatch(1)
        val stopStall = AtomicBoolean(false)
        val acceptExecutor = Executors.newSingleThreadExecutor()
        acceptExecutor.submit {
            while (!stopStall.get()) {
                runCatching {
                    val client = stallSocket.accept()
                    accepted.countDown()
                    // Hold connection open without sending HTTP response until test closes it.
                    while (!stopStall.get()) {
                        Thread.sleep(25)
                    }
                    client.close()
                }
            }
        }
        try {
            val wsUrl = "ws://127.0.0.1:${stallSocket.localPort}/acp"
            saveSingleHost("local-h1", "srv-uuid-1", wsUrl)
            val token = UnifiedPushManager.registerWithDistributor(app, "local-h1", "io.heckel.ntfy")

            val receiver = UnifiedPushReceiver()
            receiver.onReceive(
                app,
                Intent(UnifiedPushManager.ACTION_CONNECTOR_NEW_ENDPOINT).apply {
                    putExtra(UnifiedPushManager.EXTRA_TOKEN, token)
                    putExtra(UnifiedPushManager.EXTRA_ENDPOINT, "https://up.example/stalled")
                },
            )
            assertTrue("Receiver should attempt sync to stalled host", accepted.await(3, TimeUnit.SECONDS))
            // Advance main Looper past GO_ASYNC_TIMEOUT_MS: timeout guard must complete cleanly.
            shadowOf(Looper.getMainLooper()).idleFor(
                UnifiedPushReceiver.GO_ASYNC_TIMEOUT_MS + 500L,
                TimeUnit.MILLISECONDS,
            )
            assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, "local-h1"))
        } finally {
            stopStall.set(true)
            runCatching { stallSocket.close() }
            acceptExecutor.shutdownNow()
        }
    }

    private fun saveSingleHost(localId: String, serverHostId: String, wsUrl: String) {
        val prefs = app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE)
        HostProfileStore.saveRegistry(
            prefs,
            HostRegistryState(
                activeHostId = localId,
                hosts = listOf(
                    SavedHostProfile(
                        id = localId,
                        serverHostId = serverHostId,
                        name = "Workstation",
                        baseUrl = wsUrl,
                    ),
                ),
            ),
        )
    }
}

internal class TestPushHttpServer(
    private val endpoints: CopyOnWriteArrayList<JSONObject>,
    private val deletedIds: CopyOnWriteArrayList<String> = CopyOnWriteArrayList(),
    private val onGetBeforeReply: (() -> Unit)? = null,
    private val onGetAfterReply: (() -> Unit)? = null,
    private val onUpsertBeforeReply: ((String) -> Unit)? = null,
    private val onDeleteBeforeReply: ((String) -> Unit)? = null,
    private val onDeleteAfterReply: (() -> Unit)? = null,
) : Closeable {
    private val serverSocket = ServerSocket(0, 32, InetAddress.getByName("127.0.0.1"))
    private val stopped = AtomicBoolean(false)
    private val nextId = AtomicInteger(1)
    private val workers = Executors.newCachedThreadPool()
    private val acceptThread = Thread(::acceptLoop, "test-push-http-accept").apply {
        isDaemon = true
        start()
    }

    val port: Int
        get() = serverSocket.localPort

    private fun acceptLoop() {
        while (!stopped.get()) {
            val client = runCatching { serverSocket.accept() }.getOrNull() ?: break
            workers.submit { handleClient(client) }
        }
    }

    private fun handleClient(client: java.net.Socket) {
        client.use { sock ->
            val input = BufferedInputStream(sock.getInputStream())
            val reqLine = readAsciiLine(input) ?: return
            val parts = reqLine.split(' ')
            if (parts.size < 2) return
            val method = parts[0].uppercase()
            val path = parts[1].substringBefore('?')
            var contentLength = 0
            while (true) {
                val line = readAsciiLine(input) ?: break
                if (line.isEmpty()) break
                if (line.startsWith("Content-Length:", ignoreCase = true)) {
                    contentLength = line.substringAfter(':').trim().toIntOrNull() ?: 0
                }
            }
            val bodyBytes = ByteArray(contentLength)
            var offset = 0
            while (offset < contentLength) {
                val n = input.read(bodyBytes, offset, contentLength - offset)
                if (n <= 0) break
                offset += n
            }
            val body = String(bodyBytes, 0, offset, Charsets.UTF_8)

            var notifyGetAfter = false
            var notifyDeleteAfter = false
            val responseJson = when (method) {
                "GET" -> {
                    onGetBeforeReply?.invoke()
                    notifyGetAfter = true
                    val arr = JSONArray()
                    var hasEnabled = false
                    for (ep in endpoints) {
                        arr.put(ep)
                        if (ep.optBoolean("enabled", true)) hasEnabled = true
                    }
                    JSONObject()
                        .put("host_id", "srv-uuid-1")
                        .put("host_name", "Workstation")
                        .put("has_enabled_endpoints", hasEnabled)
                        .put("endpoints", arr)
                        .toString()
                }
                "POST" -> {
                    val req = JSONObject(body)
                    val url = req.optString("url", "")
                    val kind = req.optString("kind", "unifiedpush")
                    val deviceId = req.optString("device_id", "")
                    onUpsertBeforeReply?.invoke(url)
                    val existing = if (deviceId.isNotEmpty()) {
                        endpoints.firstOrNull {
                            it.optString("device_id") == deviceId && it.optString("kind") == kind
                        }
                    } else {
                        null
                    }
                    val rowId = existing?.optString("id") ?: "push-created-${nextId.getAndIncrement()}"
                    val saved = JSONObject()
                        .put("id", rowId)
                        .put("label", req.optString("label", "Android"))
                        .put("kind", kind)
                        .put("url", url)
                        .put("has_auth_token", false)
                        .put("events", req.optJSONArray("events") ?: JSONArray())
                        .put("enabled", req.optBoolean("enabled", true))
                        .put("device_id", deviceId)
                    endpoints.removeIf { it.optString("id") == rowId }
                    endpoints.add(saved)
                    JSONObject().put("endpoint", saved).put("has_enabled_endpoints", true).toString()
                }
                "DELETE" -> {
                    val id = path.substringAfterLast('/')
                    onDeleteBeforeReply?.invoke(id)
                    deletedIds.add(id)
                    endpoints.removeIf { it.optString("id") == id }
                    notifyDeleteAfter = true
                    JSONObject().put("ok", true).toString()
                }
                else -> JSONObject().put("ok", true).toString()
            }
            val respBytes = responseJson.toByteArray(Charsets.UTF_8)
            val header =
                "HTTP/1.1 200 OK\r\n" +
                    "Content-Type: application/json\r\n" +
                    "Content-Length: ${respBytes.size}\r\n" +
                    "Connection: close\r\n\r\n"
            val out = sock.getOutputStream()
            out.write(header.toByteArray(Charsets.US_ASCII))
            out.write(respBytes)
            out.flush()
            if (notifyGetAfter) onGetAfterReply?.invoke()
            if (notifyDeleteAfter) onDeleteAfterReply?.invoke()
        }
    }

    private fun readAsciiLine(input: BufferedInputStream): String? {
        val sb = StringBuilder()
        var sawAny = false
        while (true) {
            val b = input.read()
            if (b < 0) return if (sawAny) sb.toString() else null
            sawAny = true
            if (b == '\n'.code) {
                if (sb.isNotEmpty() && sb[sb.length - 1] == '\r') sb.deleteCharAt(sb.length - 1)
                return sb.toString()
            }
            sb.append(b.toChar())
        }
    }

    override fun close() {
        stopped.set(true)
        runCatching { serverSocket.close() }
        workers.shutdownNow()
        acceptThread.interrupt()
    }
}
