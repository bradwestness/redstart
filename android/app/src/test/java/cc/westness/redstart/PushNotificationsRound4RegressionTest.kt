package cc.westness.redstart

import android.app.Application
import android.content.Context
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.BufferedInputStream
import java.io.Closeable
import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33])
class PushNotificationsRound4RegressionTest {
    private lateinit var app: Application

    @Before
    fun setUp() {
        app = ApplicationProvider.getApplicationContext()
        app.getSharedPreferences("redstart_push_prefs", Context.MODE_PRIVATE).edit().clear().commit()
        app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE).edit().clear().commit()
    }

    @Test
    fun parseUpsertAndDeleteResponses_extractHasEnabledEndpoints() {
        val upsertFalse = PushApiClient.parseUpsertResponse(
            JSONObject()
                .put("ok", true)
                .put("has_enabled_endpoints", false)
                .put("endpoint", endpointJson("ep-1", enabled = false)),
        )
        assertEquals("ep-1", upsertFalse.endpoint.id)
        assertEquals(false, upsertFalse.hasEnabledEndpoints)

        val upsertOmittedEnabled = PushApiClient.parseUpsertResponse(
            JSONObject()
                .put("ok", true)
                .put("endpoint", endpointJson("ep-2", enabled = true)),
        )
        assertEquals(true, upsertOmittedEnabled.hasEnabledEndpoints)

        val upsertOmittedDisabled = PushApiClient.parseUpsertResponse(
            JSONObject()
                .put("ok", true)
                .put("endpoint", endpointJson("ep-3", enabled = false)),
        )
        assertNull(upsertOmittedDisabled.hasEnabledEndpoints)

        val deleteFalse = PushApiClient.parseDeleteResponse(
            JSONObject().put("ok", true).put("has_enabled_endpoints", false),
        )
        assertTrue(deleteFalse.ok)
        assertEquals(false, deleteFalse.hasEnabledEndpoints)

        val deleteOmitted = PushApiClient.parseDeleteResponse(JSONObject().put("ok", true))
        assertTrue(deleteOmitted.ok)
        assertNull(deleteOmitted.hasEnabledEndpoints)
    }

    @Test
    fun togglePushEndpoint_persistsHasEnabledEvenWhenSheetDismissedMidFlight() {
        val hostId = "local-r4-toggle-dismiss"
        val postEntered = CountDownLatch(1)
        val allowPostReply = CountDownLatch(1)
        val getRequests = AtomicInteger(0)

        val server = ScriptedPushMutationServer { req ->
            when (req.method) {
                "POST" -> {
                    postEntered.countDown()
                    allowPostReply.await(3, TimeUnit.SECONDS)
                    200 to JSONObject()
                        .put("ok", true)
                        .put("has_enabled_endpoints", false)
                        .put("endpoint", endpointJson("ep-1", enabled = false))
                        .toString()
                }
                else -> {
                    getRequests.incrementAndGet()
                    500 to """{"error":"unexpected reload"}"""
                }
            }
        }
        val uiScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val wsUrl = "ws://127.0.0.1:${server.port}/acp"
            val state = RedstartUiState(activeHostId = hostId, isHandsFreeMode = false)
            UnifiedPushManager.setHasEnabledPushForHost(app, hostId, true)
            assertFalse(UnifiedPushManager.shouldStartTurnService(app, state))

            val reloadCalled = AtomicBoolean(false)
            val actions = PushSheetActions(
                appContext = app,
                hostId = hostId,
                wsUrl = wsUrl,
                token = null,
                onReload = { reloadCalled.set(true) },
                onStatus = { _, _ -> },
            )
            val job = togglePushEndpoint(uiScope, sampleEndpoint("ep-1", enabled = true), false, actions)
            assertTrue("POST must start", postEntered.await(3, TimeUnit.SECONDS))

            // Simulate user dismissing PushNotificationsBottomSheet while POST is still in flight.
            uiScope.cancel()
            allowPostReply.countDown()

            val res = runBlocking { job.await() }
            assertNull(res.error)
            assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, hostId))
            assertTrue(UnifiedPushManager.shouldStartTurnService(app, state))
            assertFalse("UI reload should not run after sheet dismissal", reloadCalled.get())
            assertEquals(0, getRequests.get())
        } finally {
            allowPostReply.countDown()
            uiScope.cancel()
            server.close()
        }
    }

    @Test
    fun deletePushEndpoint_persistsHasEnabledEvenWhenSheetDismissedOrReloadFails() {
        val hostId = "local-r4-delete-dismiss"
        val delEntered = CountDownLatch(1)
        val allowDelReply = CountDownLatch(1)

        val server = ScriptedPushMutationServer { req ->
            when (req.method) {
                "DELETE" -> {
                    delEntered.countDown()
                    allowDelReply.await(3, TimeUnit.SECONDS)
                    200 to JSONObject()
                        .put("ok", true)
                        .put("has_enabled_endpoints", false)
                        .toString()
                }
                else -> 503 to """{"error":"transient reload failure"}"""
            }
        }
        val uiScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val wsUrl = "ws://127.0.0.1:${server.port}/acp"
            val state = RedstartUiState(activeHostId = hostId, isHandsFreeMode = false)
            UnifiedPushManager.setHasEnabledPushForHost(app, hostId, true)
            assertFalse(UnifiedPushManager.shouldStartTurnService(app, state))

            val actions = PushSheetActions(
                appContext = app,
                hostId = hostId,
                wsUrl = wsUrl,
                token = null,
                onReload = {
                    // Simulate follow-up listEndpoints failing transiently while sheet stays open.
                    PushApiClient.listEndpoints(wsUrl, null)
                },
                onStatus = { _, _ -> },
            )
            val job = deletePushEndpoint(uiScope, sampleEndpoint("ep-del", enabled = true), actions)
            assertTrue("DELETE must start", delEntered.await(3, TimeUnit.SECONDS))

            uiScope.cancel()
            allowDelReply.countDown()

            val res = runBlocking { job.await() }
            assertNull(res.error)
            assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, hostId))
            assertTrue(UnifiedPushManager.shouldStartTurnService(app, state))
        } finally {
            allowDelReply.countDown()
            uiScope.cancel()
            server.close()
        }
    }

    @Test
    fun savePushTarget_persistsHasEnabledTrueWhenSheetDismissedImmediately() {
        val hostId = "local-r4-save-dismiss"
        val postEntered = CountDownLatch(1)
        val allowPostReply = CountDownLatch(1)

        val server = ScriptedPushMutationServer { req ->
            when (req.method) {
                "POST" -> {
                    postEntered.countDown()
                    allowPostReply.await(3, TimeUnit.SECONDS)
                    200 to JSONObject()
                        .put("ok", true)
                        .put("has_enabled_endpoints", true)
                        .put("endpoint", endpointJson("ep-new", enabled = true))
                        .toString()
                }
                else -> 500 to """{"error":"reload failed"}"""
            }
        }
        val uiScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val wsUrl = "ws://127.0.0.1:${server.port}/acp"
            val state = RedstartUiState(activeHostId = hostId, isHandsFreeMode = false)
            UnifiedPushManager.setHasEnabledPushForHost(app, hostId, false)
            assertTrue(UnifiedPushManager.shouldStartTurnService(app, state))

            val actions = PushSheetActions(
                appContext = app,
                hostId = hostId,
                wsUrl = wsUrl,
                token = null,
                onReload = {},
                onStatus = { _, _ -> },
            )
            val job = savePushTarget(
                scope = uiScope,
                kind = "ntfy",
                label = "Self-hosted ntfy",
                url = "https://ntfy.example.ts.net/redstart",
                authToken = "",
                actions = actions,
                onDone = {},
            )
            assertTrue("POST must start", postEntered.await(3, TimeUnit.SECONDS))

            uiScope.cancel()
            allowPostReply.countDown()

            val res = runBlocking { job.await() }
            assertNull(res.error)
            assertTrue(UnifiedPushManager.hasEnabledPushForHost(app, hostId))
            assertFalse(UnifiedPushManager.shouldStartTurnService(app, state))
        } finally {
            allowPostReply.countDown()
            uiScope.cancel()
            server.close()
        }
    }

    @Test
    fun rapidSequentialToggles_serializePerHostAndPersistFinalDisabledStateAfterDismiss() {
        val hostId = "local-r4-rapid-toggles"
        val enabledById = ConcurrentHashMap<String, Boolean>().apply {
            put("ep-1", true)
            put("ep-2", true)
        }
        val post1Entered = CountDownLatch(1)
        val allowPost1 = CountDownLatch(1)
        val inFlightPosts = AtomicInteger(0)
        val maxConcurrentPosts = AtomicInteger(0)

        val server = ScriptedPushMutationServer { req ->
            val current = inFlightPosts.incrementAndGet()
            maxConcurrentPosts.accumulateAndGet(current, Math::max)
            try {
                val obj = JSONObject(req.body)
                val id = obj.getString("id")
                val enabled = obj.getBoolean("enabled")
                if (id == "ep-1") {
                    post1Entered.countDown()
                    allowPost1.await(3, TimeUnit.SECONDS)
                }
                enabledById[id] = enabled
                val hasEnabled = enabledById.values.any { it }
                200 to JSONObject()
                    .put("ok", true)
                    .put("has_enabled_endpoints", hasEnabled)
                    .put("endpoint", endpointJson(id, enabled = enabled))
                    .toString()
            } finally {
                inFlightPosts.decrementAndGet()
            }
        }
        val uiScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val wsUrl = "ws://127.0.0.1:${server.port}/acp"
            UnifiedPushManager.setHasEnabledPushForHost(app, hostId, true)
            val actions = PushSheetActions(
                appContext = app,
                hostId = hostId,
                wsUrl = wsUrl,
                token = null,
                onReload = {},
                onStatus = { _, _ -> },
            )

            val job1 = togglePushEndpoint(uiScope, sampleEndpoint("ep-1", enabled = true), false, actions)
            assertTrue("First POST must start", post1Entered.await(3, TimeUnit.SECONDS))
            val job2 = togglePushEndpoint(uiScope, sampleEndpoint("ep-2", enabled = true), false, actions)

            // Dismiss sheet while both mutations are queued/in-flight.
            uiScope.cancel()
            allowPost1.countDown()

            runBlocking {
                assertNull(job1.await().error)
                assertNull(job2.await().error)
            }
            assertEquals("Per-host mutations must serialize", 1, maxConcurrentPosts.get())
            assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, hostId))
        } finally {
            allowPost1.countDown()
            uiScope.cancel()
            server.close()
        }
    }

    @Test
    fun concurrentStaleRefreshDuringDelete_cannotLeaveHasEnabledTrueInEitherOrder() {
        val hostId = "local-r4-concurrent-get-delete"
        val delEntered = CountDownLatch(1)
        val allowDelReply = CountDownLatch(1)
        val staleGetCompleted = CountDownLatch(1)

        val server = ScriptedPushMutationServer { req ->
            when (req.method) {
                "DELETE" -> {
                    delEntered.countDown()
                    allowDelReply.await(3, TimeUnit.SECONDS)
                    200 to JSONObject()
                        .put("ok", true)
                        .put("has_enabled_endpoints", false)
                        .toString()
                }
                else -> {
                    // Stale GET observed pre-delete state (has_enabled_endpoints = true) and returns
                    // BEFORE DELETE finishes!
                    200 to JSONObject()
                        .put("host_id", "srv-1")
                        .put("host_name", "Host")
                        .put("has_enabled_endpoints", true)
                        .put("endpoints", JSONArray())
                        .toString()
                }
            }
        }
        val uiScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        val refreshScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val wsUrl = "ws://127.0.0.1:${server.port}/acp"
            UnifiedPushManager.setHasEnabledPushForHost(app, hostId, true)
            val actions = PushSheetActions(
                appContext = app,
                hostId = hostId,
                wsUrl = wsUrl,
                token = null,
                onReload = {},
                onStatus = { _, _ -> },
            )

            // 1. Start DELETE; it pauses mid-flight on the server.
            val delJob = deletePushEndpoint(uiScope, sampleEndpoint("ep-1", enabled = true), actions)
            assertTrue("DELETE must start", delEntered.await(3, TimeUnit.SECONDS))

            // 2. Concurrent connect-time refresh starts during DELETE and finishes with stale `true`
            //    BEFORE DELETE returns.
            UnifiedPushManager.refreshHostPushStatusAsync(refreshScope, app, hostId, wsUrl, null)
            runBlocking {
                refreshScope.coroutineContext[Job]?.children?.forEach { it.join() }
                staleGetCompleted.countDown()
            }
            assertTrue(staleGetCompleted.await(3, TimeUnit.SECONDS))

            // 3. Dismiss sheet and let DELETE complete with authoritative `false`.
            uiScope.cancel()
            allowDelReply.countDown()
            runBlocking { assertNull(delJob.await().error) }

            // 4. DELETE's write generation was not invalidated by the read refresh, so `false` wins.
            assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, hostId))
        } finally {
            allowDelReply.countDown()
            uiScope.cancel()
            refreshScope.cancel()
            server.close()
        }
    }

    @Test
    fun deleteWithoutHasEnabledField_fallsBackToListEndpointsEvenAfterSheetDismissed() {
        val hostId = "local-r4-legacy-delete-fallback"
        val delEntered = CountDownLatch(1)
        val allowDelReply = CountDownLatch(1)

        val server = ScriptedPushMutationServer { req ->
            when (req.method) {
                "DELETE" -> {
                    delEntered.countDown()
                    allowDelReply.await(3, TimeUnit.SECONDS)
                    200 to JSONObject().put("ok", true).toString()
                }
                else -> 200 to JSONObject()
                    .put("host_id", "srv-1")
                    .put("host_name", "Host")
                    .put("has_enabled_endpoints", false)
                    .put("endpoints", JSONArray())
                    .toString()
            }
        }
        val uiScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val wsUrl = "ws://127.0.0.1:${server.port}/acp"
            UnifiedPushManager.setHasEnabledPushForHost(app, hostId, true)
            val actions = PushSheetActions(
                appContext = app,
                hostId = hostId,
                wsUrl = wsUrl,
                token = null,
                onReload = {},
                onStatus = { _, _ -> },
            )
            val job = deletePushEndpoint(uiScope, sampleEndpoint("ep-legacy", enabled = true), actions)
            assertTrue("DELETE must start", delEntered.await(3, TimeUnit.SECONDS))
            uiScope.cancel()
            allowDelReply.countDown()

            runBlocking { assertNull(job.await().error) }
            assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, hostId))
        } finally {
            allowDelReply.countDown()
            uiScope.cancel()
            server.close()
        }
    }

    private fun sampleEndpoint(id: String, enabled: Boolean): PushEndpointUi =
        PushEndpointUi(
            id = id,
            label = "ntfy-$id",
            kind = "ntfy",
            url = "https://ntfy.example.ts.net/$id",
            hasAuthToken = false,
            events = PushApiClient.DEFAULT_EVENTS,
            enabled = enabled,
            deviceId = null,
            lastSentAt = null,
            lastStatus = null,
            lastError = null,
        )

    private fun endpointJson(id: String, enabled: Boolean): JSONObject =
        JSONObject()
            .put("id", id)
            .put("label", "ntfy-$id")
            .put("kind", "ntfy")
            .put("url", "https://ntfy.example.ts.net/$id")
            .put("has_auth_token", false)
            .put("events", JSONArray(PushApiClient.DEFAULT_EVENTS))
            .put("enabled", enabled)
}

private data class ScriptedHttpRequest(
    val method: String,
    val path: String,
    val body: String,
)

private class ScriptedPushMutationServer(
    private val handler: (ScriptedHttpRequest) -> Pair<Int, String>,
) : Closeable {
    private val serverSocket = ServerSocket(0, 16, InetAddress.getByName("127.0.0.1"))
    private val stopped = AtomicBoolean(false)
    private val workers = Executors.newCachedThreadPool()
    private val acceptThread = Thread(::acceptLoop, "scripted-push-mutation-accept").apply {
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
            val requestLine = readAsciiLine(input) ?: return
            val parts = requestLine.split(' ')
            val method = parts.getOrNull(0).orEmpty()
            val path = parts.getOrNull(1).orEmpty()
            var contentLength = 0
            while (true) {
                val line = readAsciiLine(input) ?: break
                if (line.isEmpty()) break
                if (line.lowercase().startsWith("content-length:")) {
                    contentLength = line.substringAfter(':').trim().toIntOrNull() ?: 0
                }
            }
            val bodyBytes = ByteArray(contentLength)
            var offset = 0
            while (offset < contentLength) {
                val read = input.read(bodyBytes, offset, contentLength - offset)
                if (read <= 0) break
                offset += read
            }
            val (status, respBody) = handler(
                ScriptedHttpRequest(method, path, String(bodyBytes, 0, offset, Charsets.UTF_8)),
            )
            val payload = respBody.toByteArray(Charsets.UTF_8)
            val header =
                "HTTP/1.1 $status OK\r\n" +
                    "Content-Type: application/json\r\n" +
                    "Content-Length: ${payload.size}\r\n" +
                    "Connection: close\r\n\r\n"
            val out = sock.getOutputStream()
            out.write(header.toByteArray(Charsets.US_ASCII))
            out.write(payload)
            out.flush()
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
