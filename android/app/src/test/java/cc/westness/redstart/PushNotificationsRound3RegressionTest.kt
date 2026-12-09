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
import org.junit.Assert.assertFalse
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
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33])
class PushNotificationsRound3RegressionTest {
    private lateinit var app: Application

    @Before
    fun setUp() {
        app = ApplicationProvider.getApplicationContext()
        app.getSharedPreferences("redstart_push_prefs", Context.MODE_PRIVATE).edit().clear().commit()
        app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE).edit().clear().commit()
    }

    @Test
    fun setHasEnabledPushForHost_expectedGenerationCommitAdvancesGenerationAndRejectsStaleWriter() {
        val hostId = "local-gen-commit"
        UnifiedPushManager.setHasEnabledPushForHost(app, hostId, true)
        val sharedGen = UnifiedPushManager.invalidateHostPushStatus(hostId)

        // First commit with expectedGeneration succeeds and must advance the generation.
        assertTrue(
            UnifiedPushManager.setHasEnabledPushForHost(
                context = app,
                hostId = hostId,
                enabled = false,
                expectedGeneration = sharedGen,
            ),
        )
        assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, hostId))

        // A stale caller carrying the same pre-commit generation must be rejected.
        assertFalse(
            UnifiedPushManager.setHasEnabledPushForHost(
                context = app,
                hostId = hostId,
                enabled = true,
                expectedGeneration = sharedGen,
            ),
        )
        assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, hostId))

        // Explicit invalidation (e.g., before endpoint toggle/delete) must reject older refresh tokens.
        val refreshGen = UnifiedPushManager.invalidateHostPushStatus(hostId)
        val afterMutationGen = UnifiedPushManager.invalidateHostPushStatus(hostId)
        assertTrue(afterMutationGen > refreshGen)
        assertFalse(
            UnifiedPushManager.setHasEnabledPushForHost(
                context = app,
                hostId = hostId,
                enabled = true,
                expectedGeneration = refreshGen,
            ),
        )
        assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, hostId))
    }

    @Test
    fun invalidateHostPushStatus_newerRefreshWinsRegardlessOfResponseOrder() {
        val hostId = "local-gen-order"
        UnifiedPushManager.setHasEnabledPushForHost(app, hostId, true)

        // Order A: newer refresh (#2) finishes first, then older refresh (#1) finishes.
        val olderA = UnifiedPushManager.invalidateHostPushStatus(hostId)
        val newerA = UnifiedPushManager.invalidateHostPushStatus(hostId)
        assertTrue(UnifiedPushManager.setHasEnabledPushForHost(app, hostId, false, expectedGeneration = newerA))
        assertFalse(UnifiedPushManager.setHasEnabledPushForHost(app, hostId, true, expectedGeneration = olderA))
        assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, hostId))

        // Order B: older refresh (#1) finishes first while newer refresh (#2) is still in flight.
        val olderB = UnifiedPushManager.invalidateHostPushStatus(hostId)
        val newerB = UnifiedPushManager.invalidateHostPushStatus(hostId)
        assertFalse(UnifiedPushManager.setHasEnabledPushForHost(app, hostId, true, expectedGeneration = olderB))
        assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, hostId))
        assertTrue(UnifiedPushManager.setHasEnabledPushForHost(app, hostId, false, expectedGeneration = newerB))
        assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, hostId))
    }

    @Test
    fun staleRefreshHostPushStatusAsync_cannotReEnableFgsBypassAfterEndpointDisabledAndReloaded() {
        val hostId = "local-h1-conc1"
        val get1Entered = CountDownLatch(1)
        val allowGet1Reply = CountDownLatch(1)
        val getCount = AtomicInteger(0)

        val server = ScriptedPushStatusServer {
            when (getCount.incrementAndGet()) {
                1 -> {
                    get1Entered.countDown()
                    allowGet1Reply.await(3, TimeUnit.SECONDS)
                    true // Stale response from before endpoint was disabled/deleted
                }
                else -> false // Fresh response after endpoint was disabled/deleted
            }
        }
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val wsUrl = "ws://127.0.0.1:${server.port}/acp"
            val baseState = RedstartUiState(activeHostId = hostId, isDrivingMode = false)

            // Host initially has an enabled ntfy/webhook push target.
            UnifiedPushManager.setHasEnabledPushForHost(app, hostId, true)
            assertFalse(UnifiedPushManager.shouldStartTurnService(app, baseState))

            // 1. Slow connect-time refresh starts (GET #1 will return stale has_enabled_endpoints = true).
            UnifiedPushManager.refreshHostPushStatusAsync(scope, app, hostId, wsUrl, null)
            assertTrue("Stale GET #1 must start", get1Entered.await(3, TimeUnit.SECONDS))

            // 2. User disables/deletes the endpoint and PushNotificationsBottomSheet reloads (GET #2 -> false).
            UnifiedPushManager.invalidateHostPushStatus(hostId)
            val reloadGen = UnifiedPushManager.invalidateHostPushStatus(hostId)
            val reloadRes = PushApiClient.listEndpoints(wsUrl, null)
            assertFalse(reloadRes.value!!.hasEnabledEndpoints)
            assertTrue(
                UnifiedPushManager.setHasEnabledPushForHost(
                    context = app,
                    hostId = hostId,
                    enabled = reloadRes.value!!.hasEnabledEndpoints,
                    expectedGeneration = reloadGen,
                ),
            )
            assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, hostId))
            assertTrue(UnifiedPushManager.shouldStartTurnService(app, baseState))

            // 3. Release slow GET #1 (stale true) and wait for refreshHostPushStatusAsync to finish.
            allowGet1Reply.countDown()
            runBlocking {
                scope.coroutineContext[Job]?.children?.forEach { it.join() }
            }

            // 4. Stale refresh must NOT overwrite false back to true or suppress RedstartTurnService.
            assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, hostId))
            assertTrue(UnifiedPushManager.shouldStartTurnService(app, baseState))
        } finally {
            allowGet1Reply.countDown()
            scope.cancel()
            server.close()
        }
    }
}

private class ScriptedPushStatusServer(
    private val hasEnabledProvider: () -> Boolean,
) : Closeable {
    private val serverSocket = ServerSocket(0, 16, InetAddress.getByName("127.0.0.1"))
    private val stopped = AtomicBoolean(false)
    private val workers = Executors.newCachedThreadPool()
    private val acceptThread = Thread(::acceptLoop, "scripted-push-status-accept").apply {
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
            while (true) {
                val line = readAsciiLine(input) ?: break
                if (line.isEmpty()) break
            }
            val hasEnabled = hasEnabledProvider()
            val body = JSONObject()
                .put("host_id", "srv-uuid-1")
                .put("host_name", "Workstation")
                .put("has_enabled_endpoints", hasEnabled)
                .put("endpoints", JSONArray())
                .toString()
                .toByteArray(Charsets.UTF_8)
            val header =
                "HTTP/1.1 200 OK\r\n" +
                    "Content-Type: application/json\r\n" +
                    "Content-Length: ${body.size}\r\n" +
                    "Connection: close\r\n\r\n"
            val out = sock.getOutputStream()
            out.write(header.toByteArray(Charsets.US_ASCII))
            out.write(body)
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
