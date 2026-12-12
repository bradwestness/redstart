package cc.westness.redstart

import android.app.Application
import android.content.Context
import android.content.Intent
import android.os.BadParcelableException
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33])
class PushNotificationsRound1RegressionTest {
    private lateinit var app: Application

    @Before
    fun setUp() {
        app = ApplicationProvider.getApplicationContext()
        app.getSharedPreferences("redstart_push_prefs", Context.MODE_PRIVATE).edit().clear().commit()
        app.getSharedPreferences("redstart_prefs", Context.MODE_PRIVATE).edit().clear().commit()
    }

    @Test
    fun unifiedPushReceiver_catchesBadParcelableExceptionFromMaliciousBroadcasts() {
        val token = UnifiedPushManager.registerWithDistributor(app, "local-h1", "io.heckel.ntfy")
        val receiver = UnifiedPushReceiver()
        val nm = app.getSystemService(Context.NOTIFICATION_SERVICE) as android.app.NotificationManager
        val shadowNm = shadowOf(nm)

        // 1. Poisoned Parcelable throwing on first extra read (EXTRA_TOKEN).
        val poisonedTokenIntent = object : Intent(UnifiedPushManager.ACTION_CONNECTOR_NEW_ENDPOINT) {
            override fun getStringExtra(name: String?): String? {
                throw BadParcelableException("ClassNotFoundException when unmarshalling custom parcelable")
            }
        }
        receiver.onReceive(app, poisonedTokenIntent)
        assertNull(UnifiedPushManager.registeredEndpointForHost(app, "local-h1"))

        // 2. Poisoned Parcelable throwing on EXTRA_BYTES_MESSAGE after valid token.
        val poisonedMessageIntent = object : Intent(UnifiedPushManager.ACTION_CONNECTOR_MESSAGE) {
            override fun getStringExtra(name: String?): String? =
                if (name == UnifiedPushManager.EXTRA_TOKEN) token else super.getStringExtra(name)

            override fun getByteArrayExtra(name: String?): ByteArray? {
                throw BadParcelableException("poisoned bytesMessage parcelable")
            }
        }
        receiver.onReceive(app, poisonedMessageIntent)
        assertEquals(0, shadowNm.allNotifications.size)

        // 3. Poisoned Parcelable throwing on EXTRA_MESSAGE in REGISTRATION_FAILED.
        val poisonedFailedIntent = object : Intent(UnifiedPushManager.ACTION_CONNECTOR_REGISTRATION_FAILED) {
            override fun getStringExtra(name: String?): String? =
                if (name == UnifiedPushManager.EXTRA_TOKEN) {
                    token
                } else {
                    throw BadParcelableException("poisoned error message parcelable")
                }
        }
        receiver.onReceive(app, poisonedFailedIntent)
        assertNull(UnifiedPushManager.lastErrorForHost(app, "local-h1"))
    }

    @Test
    fun asyncRefreshHostPushStatus_doesNotReEnableFgsBypassAfterMidFlightUnregister() {
        val getEntered = CountDownLatch(1)
        val allowGetReply = CountDownLatch(1)
        val getFinished = CountDownLatch(1)
        val endpoints = CopyOnWriteArrayList(
            listOf(
                JSONObject()
                    .put("id", "push-up-1")
                    .put("label", "Android")
                    .put("kind", "unifiedpush")
                    .put("url", "https://up.example/active")
                    .put("events", JSONArray(PushApiClient.DEFAULT_EVENTS))
                    .put("enabled", true)
                    .put("device_id", UnifiedPushManager.deviceId(app)),
            ),
        )
        val server = TestPushHttpServer(
            endpoints = endpoints,
            onGetBeforeReply = {
                getEntered.countDown()
                allowGetReply.await(3, TimeUnit.SECONDS)
            },
            onGetAfterReply = { getFinished.countDown() },
        )
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val wsUrl = "ws://127.0.0.1:${server.port}/acp"
            saveSingleHost("local-h1", "srv-uuid-1", wsUrl)

            val token = UnifiedPushManager.registerWithDistributor(app, "local-h1", "io.heckel.ntfy")
            UnifiedPushManager.recordEndpointForToken(app, token, "https://up.example/active")
            UnifiedPushManager.setHasEnabledPushForHost(app, "local-h1", true)

            UnifiedPushManager.refreshHostPushStatusAsync(scope, app, "local-h1", wsUrl, null)
            assertTrue("GET /api/push/endpoints must start", getEntered.await(3, TimeUnit.SECONDS))

            // User unregisters while GET is still in flight.
            UnifiedPushManager.unregisterForHost(app, "local-h1")
            assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, "local-h1"))

            // Release the stale GET response (which still says has_enabled_endpoints = true).
            allowGetReply.countDown()
            assertTrue("GET reply must complete", getFinished.await(3, TimeUnit.SECONDS))
            runBlocking {
                scope.coroutineContext[kotlinx.coroutines.Job]?.children?.forEach { it.join() }
            }

            // Stale refresh must NOT re-enable FGS bypass after mid-flight unregister.
            assertFalse(UnifiedPushManager.hasEnabledPushForHost(app, "local-h1"))
            assertTrue(
                UnifiedPushManager.shouldStartTurnService(
                    app,
                    RedstartUiState(activeHostId = "local-h1", isHandsFreeMode = false),
                ),
            )

            // When no local mutation races in flight, refresh DOES commit true.
            val refreshScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
            try {
                UnifiedPushManager.refreshHostPushStatusAsync(refreshScope, app, "local-h1", wsUrl, null)
                runBlocking {
                    refreshScope.coroutineContext[kotlinx.coroutines.Job]?.children?.forEach { it.join() }
                }
                assertTrue(UnifiedPushManager.hasEnabledPushForHost(app, "local-h1"))
            } finally {
                refreshScope.cancel()
            }
        } finally {
            scope.cancel()
            server.close()
        }
    }

    @Test
    fun unifiedPush_endpointRotationMidFlightAndCleanupReRegisterReconcileServerState() {
        val deviceId = UnifiedPushManager.deviceId(app)
        val endpoints = CopyOnWriteArrayList<JSONObject>()
        val deletedIds = CopyOnWriteArrayList<String>()
        val upsertCount = AtomicInteger(0)
        var rotatedOnce = false
        var reRegisteredDuringDelete = false
        var activeToken = ""

        val server = TestPushHttpServer(
            endpoints = endpoints,
            deletedIds = deletedIds,
            onUpsertBeforeReply = { url ->
                upsertCount.incrementAndGet()
                if (url == "https://up.example/e1" && !rotatedOnce) {
                    rotatedOnce = true
                    // Distributor rotates E1 -> E2 while POST(E1) is in flight!
                    UnifiedPushManager.recordEndpointForToken(app, activeToken, "https://up.example/e2")
                }
            },
            onDeleteBeforeReply = {
                if (!reRegisteredDuringDelete) {
                    reRegisteredDuringDelete = true
                    // Fresh registration arrives while DELETE of old row is in flight!
                    activeToken = UnifiedPushManager.registerWithDistributor(app, "local-h1", "io.heckel.ntfy")
                    UnifiedPushManager.recordEndpointForToken(app, activeToken, "https://up.example/e3-fresh")
                }
            },
        )
        try {
            val wsUrl = "ws://127.0.0.1:${server.port}/acp"
            saveSingleHost("local-h1", "srv-uuid-1", wsUrl)

            // 1. Endpoint rotation E1 -> E2 while POST(E1) is in flight must converge server to E2.
            activeToken = UnifiedPushManager.registerWithDistributor(app, "local-h1", "io.heckel.ntfy")
            UnifiedPushManager.recordEndpointForToken(app, activeToken, "https://up.example/e1")

            val synced = UnifiedPushReceiver.syncEndpointToHost(app, "local-h1", "https://up.example/e1")
            assertTrue("Mid-flight rotation E1 -> E2 must reconcile to active E2", synced)
            assertEquals(2, upsertCount.get())
            assertEquals(1, endpoints.size)
            assertEquals("https://up.example/e2", endpoints[0].getString("url"))
            assertEquals(deviceId, endpoints[0].getString("device_id"))
            assertTrue(UnifiedPushManager.hasEnabledPushForHost(app, "local-h1"))

            // 2. Concurrent cleanupUnregisteredHost DELETE vs re-registration must not lose E3.
            UnifiedPushManager.unregisterForHost(app, "local-h1")
            val cleaned = UnifiedPushReceiver.cleanupUnregisteredHost(app, "local-h1")
            assertFalse("Cleanup that observed mid-flight re-registration must not report unregistered", cleaned)
            assertEquals(1, deletedIds.size)
            assertEquals(1, endpoints.size)
            assertEquals("https://up.example/e3-fresh", endpoints[0].getString("url"))
            assertEquals("https://up.example/e3-fresh", UnifiedPushManager.registeredEndpointForHost(app, "local-h1"))
            assertTrue(UnifiedPushManager.hasEnabledPushForHost(app, "local-h1"))
        } finally {
            server.close()
        }
    }

    @Test
    fun unifiedPush_concurrentNewEndpointThreadsSerializePerHostAndNeverOverwriteNewerUrl() {
        val endpoints = CopyOnWriteArrayList<JSONObject>()
        val postE1Entered = CountDownLatch(1)
        val allowPostE1Reply = CountDownLatch(1)
        val concurrentInFlight = AtomicInteger(0)
        val maxInFlight = AtomicInteger(0)

        val server = TestPushHttpServer(
            endpoints = endpoints,
            onUpsertBeforeReply = { url ->
                val active = concurrentInFlight.incrementAndGet()
                maxInFlight.accumulateAndGet(active, Math::max)
                try {
                    if (url == "https://up.example/concurrent-e1") {
                        postE1Entered.countDown()
                        allowPostE1Reply.await(3, TimeUnit.SECONDS)
                    }
                } finally {
                    concurrentInFlight.decrementAndGet()
                }
            },
        )
        val pool = Executors.newFixedThreadPool(2)
        try {
            val wsUrl = "ws://127.0.0.1:${server.port}/acp"
            saveSingleHost("local-h1", "srv-uuid-1", wsUrl)

            val token = UnifiedPushManager.registerWithDistributor(app, "local-h1", "io.heckel.ntfy")
            UnifiedPushManager.recordEndpointForToken(app, token, "https://up.example/concurrent-e1")

            val future1 = pool.submit<Boolean> {
                UnifiedPushReceiver.syncEndpointToHost(app, "local-h1", "https://up.example/concurrent-e1")
            }
            assertTrue("E1 upsert must start first", postE1Entered.await(3, TimeUnit.SECONDS))

            // While E1 POST is blocked on the server, E2 arrives and starts its own sync thread.
            UnifiedPushManager.recordEndpointForToken(app, token, "https://up.example/concurrent-e2")
            val future2 = pool.submit<Boolean> {
                UnifiedPushReceiver.syncEndpointToHost(app, "local-h1", "https://up.example/concurrent-e2")
            }

            // Release E1's HTTP response; per-host lock must serialize HTTP calls so E2 is never overwritten.
            allowPostE1Reply.countDown()
            assertTrue(future1.get(5, TimeUnit.SECONDS))
            assertTrue(future2.get(5, TimeUnit.SECONDS))
            assertEquals("Per-host sync lock must serialize concurrent upserts", 1, maxInFlight.get())
            assertEquals(1, endpoints.size)
            assertEquals("https://up.example/concurrent-e2", endpoints[0].getString("url"))
            assertTrue(UnifiedPushManager.hasEnabledPushForHost(app, "local-h1"))
        } finally {
            pool.shutdownNow()
            server.close()
        }
    }

    @Test
    fun unifiedPushManager_scopesDistributorPerHostAndRotatesTokenOnSwitch() {
        val shadowApp = shadowOf(app)

        // 1. Register host-1 with distributor Alpha and record an active endpoint.
        val tokenA = UnifiedPushManager.registerWithDistributor(app, "local-h1", "org.dist.alpha")
        UnifiedPushManager.recordEndpointForToken(app, tokenA, "https://up.example/alpha")
        UnifiedPushManager.setHasEnabledPushForHost(app, "local-h1", true)
        assertEquals("org.dist.alpha", UnifiedPushManager.selectedDistributorForHost(app, "local-h1"))

        shadowApp.clearBroadcastIntents()

        // 2. Switch host-1 to distributor Beta: must unregister Alpha with tokenA and issue fresh tokenB.
        val tokenB = UnifiedPushManager.registerWithDistributor(app, "local-h1", "org.dist.beta")
        assertNotEquals("Switching distributors must issue a fresh token", tokenA, tokenB)
        assertEquals("org.dist.beta", UnifiedPushManager.selectedDistributorForHost(app, "local-h1"))
        assertNull("Old token must no longer map to host-1", UnifiedPushManager.hostIdForToken(app, tokenA))
        assertEquals("local-h1", UnifiedPushManager.hostIdForToken(app, tokenB))
        assertNull("Stale endpoint from old distributor must be cleared on switch", UnifiedPushManager.registeredEndpointForHost(app, "local-h1"))
        assertFalse("FGS bypass must reset until new distributor registers", UnifiedPushManager.hasEnabledPushForHost(app, "local-h1"))

        val switchIntents = shadowApp.broadcastIntents
        val unregAlpha = switchIntents.firstOrNull {
            it.action == UnifiedPushManager.ACTION_DISTRIBUTOR_UNREGISTER && it.`package` == "org.dist.alpha"
        }
        val regBeta = switchIntents.firstOrNull {
            it.action == UnifiedPushManager.ACTION_DISTRIBUTOR_REGISTER && it.`package` == "org.dist.beta"
        }
        assertEquals(tokenA, unregAlpha?.getStringExtra(UnifiedPushManager.EXTRA_TOKEN))
        assertEquals(tokenB, regBeta?.getStringExtra(UnifiedPushManager.EXTRA_TOKEN))

        // Record Beta's active endpoint, then simulate late UNREGISTERED from Alpha with old tokenA.
        UnifiedPushManager.recordEndpointForToken(app, tokenB, "https://up.example/beta")
        UnifiedPushManager.setHasEnabledPushForHost(app, "local-h1", true)
        UnifiedPushReceiver().onReceive(
            app,
            Intent(UnifiedPushManager.ACTION_CONNECTOR_UNREGISTERED).apply {
                putExtra(UnifiedPushManager.EXTRA_TOKEN, tokenA)
            },
        )
        assertEquals("https://up.example/beta", UnifiedPushManager.registeredEndpointForHost(app, "local-h1"))
        assertEquals("org.dist.beta", UnifiedPushManager.selectedDistributorForHost(app, "local-h1"))
        assertTrue(UnifiedPushManager.hasEnabledPushForHost(app, "local-h1"))

        // 3. Register host-2 with a different distributor (Gamma) and verify strict per-host isolation.
        val tokenH2 = UnifiedPushManager.registerWithDistributor(app, "local-h2", "org.dist.gamma")
        assertEquals("org.dist.beta", UnifiedPushManager.selectedDistributorForHost(app, "local-h1"))
        assertEquals("org.dist.gamma", UnifiedPushManager.selectedDistributorForHost(app, "local-h2"))

        shadowApp.clearBroadcastIntents()
        UnifiedPushManager.unregisterForHost(app, "local-h1")
        val h1Unreg = shadowApp.broadcastIntents.singleOrNull {
            it.action == UnifiedPushManager.ACTION_DISTRIBUTOR_UNREGISTER
        }
        assertEquals("org.dist.beta", h1Unreg?.`package`)
        assertEquals(tokenB, h1Unreg?.getStringExtra(UnifiedPushManager.EXTRA_TOKEN))
        assertNull(UnifiedPushManager.selectedDistributorForHost(app, "local-h1"))
        assertEquals("org.dist.gamma", UnifiedPushManager.selectedDistributorForHost(app, "local-h2"))
        assertEquals("local-h2", UnifiedPushManager.hostIdForToken(app, tokenH2))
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
