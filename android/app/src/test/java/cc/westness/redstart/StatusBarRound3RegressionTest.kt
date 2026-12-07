package cc.westness.redstart

import android.Manifest
import android.app.Application
import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import uniffi.redstart_core.PromptResourceAttachment

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class StatusBarRound3RegressionTest {
    private lateinit var context: Context

    @Before
    fun setUp() {
        context = ApplicationProvider.getApplicationContext()
        shadowOf(context as Application).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        TurnActionBridge.resetForTest(defaultForeground = false)
        RedstartTurnService.stop(context)
        shadowOf(Looper.getMainLooper()).idle()
    }

    @After
    fun tearDown() {
        TurnActionBridge.resetForTest(defaultForeground = true)
        RedstartTurnService.stop(context)
        shadowOf(Looper.getMainLooper()).idle()
    }

    @Test
    fun backgroundQuickReplyRevivesMidStopTurnServiceBeforePendingStopRuns() {
        val controller = Robolectric.buildService(RedstartTurnService::class.java)
        val executor = Executors.newSingleThreadExecutor()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            TurnActionBridge.isAppInForeground = true
            val startIntent = Intent(context, RedstartTurnService::class.java).apply {
                putExtra("extra_title", "Active Turn")
                putExtra("extra_status", "Streaming…")
                putExtra("extra_show_stop", true)
            }
            assertTrue(RedstartTurnService.startOrUpdate(context, "Active Turn", "Streaming…", showStopAction = true))
            val service = controller.create().startCommand(0, 0).get()
            service.onStartCommand(startIntent, 0, 1)
            assertTrue(RedstartTurnService.isActive())
            assertTrue(RedstartTurnService.isWanted())

            // Simulate an active turn finishing on IO: stop() clears shouldStayRunning immediately
            // and queues stopRunnable on Main while isRunning is still true.
            val bgStopDone = CountDownLatch(1)
            executor.execute {
                RedstartTurnService.stop(context)
                bgStopDone.countDown()
            }
            assertTrue(bgStopDone.await(3, TimeUnit.SECONDS))
            assertTrue("isActive() is still true while stopRunnable is pending on Main", RedstartTurnService.isActive())
            assertFalse("shouldStayRunning must be false mid-stop", RedstartTurnService.isWanted())

            // Before stopRunnable drains on Main, a background Quick-Reply broadcast arrives on Main.
            TurnActionBridge.isAppInForeground = false
            val gate = CompletableDeferred<Unit>()
            val started = CountDownLatch(1)
            val settled = CountDownLatch(1)
            val bgFinished = AtomicInteger(0)
            val env = NotificationQuickReply.QuickReplyDispatchEnv(
                appContext = context,
                state = RedstartUiState(sessionId = "sess-active", isConnected = true, hostName = "Workstation"),
                scope = scope,
                sendBackgroundPrompt = { _, _, _ ->
                    started.countDown()
                    gate.await()
                },
                sendActiveSessionText = { _, _ -> false },
                onBackgroundDispatched = {},
                onBackgroundError = {},
                onBackgroundFinished = {
                    bgFinished.incrementAndGet()
                    RedstartTurnService.stop(context)
                },
            )

            assertTrue(
                NotificationQuickReply.dispatchFromViewModel(
                    env,
                    QuickReplyBroadcast("sess-bg", "Quick follow-up", 200_951, onDispatchSettled = { settled.countDown() }),
                ),
            )
            assertTrue("Background reply must revive shouldStayRunning atomically", RedstartTurnService.isWanted())
            assertTrue(NotificationQuickReply.hasActiveBackgroundReplies())

            // Now drain Main so the stale stopRunnable from the finished turn executes.
            shadowOf(Looper.getMainLooper()).idle()
            assertTrue("Stale stopRunnable must NOT kill revived RedstartTurnService", RedstartTurnService.isActive())
            assertTrue("RedstartTurnService must remain wanted while reply is in flight", RedstartTurnService.isWanted())
            assertFalse("Running service must NOT call stopSelf()", shadowOf(service).isStoppedBySelf)

            assertTrue(started.await(3, TimeUnit.SECONDS))
            gate.complete(Unit)
            assertTrue(settled.await(3, TimeUnit.SECONDS))
            assertEquals(1, bgFinished.get())
            shadowOf(Looper.getMainLooper()).idle()
            assertFalse("Service must stop cleanly once background reply completes", RedstartTurnService.isActive())
        } finally {
            scope.cancel()
            executor.shutdownNow()
            runCatching { controller.destroy() }
        }
    }

    @Test
    fun backgroundQuickReplyCountsBeforeServiceStartAndRollsBackOnPreJobError() {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val activeSeenDuringDispatch = AtomicBoolean(false)
            val gate = CompletableDeferred<Unit>()
            val settled = CountDownLatch(1)

            TurnActionBridge.isAppInForeground = false
            val env = NotificationQuickReply.QuickReplyDispatchEnv(
                appContext = context,
                state = RedstartUiState(sessionId = "sess-A", isConnected = true),
                scope = scope,
                sendBackgroundPrompt = { _, _, _ -> gate.await() },
                sendActiveSessionText = { _, _ -> false },
                onBackgroundDispatched = {
                    activeSeenDuringDispatch.set(NotificationQuickReply.hasActiveBackgroundReplies())
                },
                onBackgroundError = {},
                onBackgroundFinished = {},
            )
            assertTrue(
                NotificationQuickReply.dispatchFromViewModel(
                    env,
                    QuickReplyBroadcast("sess-B", "Count first", 200_952, onDispatchSettled = { settled.countDown() }),
                ),
            )
            assertTrue(
                "activeBackgroundReplies must already be incremented before onBackgroundDispatched / FGS promotion",
                activeSeenDuringDispatch.get(),
            )
            assertFalse(
                "stopIf with idle predicate must NOT stop RedstartTurnService while bg reply is active",
                RedstartTurnService.stopIf(context) { !NotificationQuickReply.hasActiveBackgroundReplies() },
            )
            assertTrue(RedstartTurnService.isWanted())

            gate.complete(Unit)
            assertTrue(settled.await(3, TimeUnit.SECONDS))
            assertFalse(NotificationQuickReply.hasActiveBackgroundReplies())
            assertTrue(RedstartTurnService.stopIf(context) { !NotificationQuickReply.hasActiveBackgroundReplies() })
            assertFalse(RedstartTurnService.isWanted())

            // Verify rollback if a synchronous callback throws before job.invokeOnCompletion takes ownership.
            val rollbackFinished = AtomicInteger(0)
            val throwingEnv = env.copy(
                onBackgroundDispatched = { throw IllegalStateException("boom") },
                onBackgroundFinished = { rollbackFinished.incrementAndGet() },
            )
            val threw = runCatching {
                NotificationQuickReply.dispatchFromViewModel(
                    throwingEnv,
                    QuickReplyBroadcast("sess-C", "Should roll back", 200_953),
                )
            }.isFailure
            assertTrue(threw)
            assertFalse("Rollback must decrement activeBackgroundReplies back to 0", NotificationQuickReply.hasActiveBackgroundReplies())
            assertEquals(1, rollbackFinished.get())
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun ensureStartedIfNotWantedPreservesActivelyWantedTurnNotification() {
        val controller = Robolectric.buildService(RedstartTurnService::class.java)
        try {
            TurnActionBridge.isAppInForeground = true
            assertTrue(RedstartTurnService.startOrUpdate(context, "Active Turn", "Writing code…", showStopAction = true))
            val service = controller.create().startCommand(0, 0).get()
            val startIntent = Intent(context, RedstartTurnService::class.java).apply {
                putExtra("extra_title", "Active Turn")
                putExtra("extra_status", "Writing code…")
                putExtra("extra_show_stop", true)
            }
            service.onStartCommand(startIntent, 0, 1)
            shadowOf(Looper.getMainLooper()).idle()

            // A background quick-reply calling ensureStartedIfNotWanted must NOT overwrite the
            // actively wanted turn's notification title/status/Stop action.
            TurnActionBridge.isAppInForeground = false
            assertTrue(
                RedstartTurnService.ensureStartedIfNotWanted(
                    context = context,
                    title = "Background Session",
                    status = "Thinking…",
                    showStopAction = false,
                    allowFromNotificationAction = true,
                ),
            )
            shadowOf(Looper.getMainLooper()).idle()
            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            val ongoing = shadowOf(nm).getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID)
            assertNotNull(ongoing)
            assertEquals("Active Turn", ongoing.extras.getCharSequence(Notification.EXTRA_TITLE).toString())
            assertEquals("Writing code…", ongoing.extras.getCharSequence(Notification.EXTRA_TEXT).toString())
        } finally {
            RedstartTurnService.stop(context)
            shadowOf(Looper.getMainLooper()).idle()
            runCatching { controller.destroy() }
        }
    }

    @Test
    fun promptExecutionOutcomeAndActiveQuickReplyTrackerPreserveErrorsAcrossStaleReconnect() {
        // 1. Stale RPC failure must preserve error so Quick-Reply fallback notification can still fire.
        val staleErrOutcome = resolvePromptExecutionOutcome(
            res = Result.failure(IllegalStateException("socket closed")),
            isStale = true,
        )
        assertNotNull("Stale prompt failure must preserve error", staleErrOutcome.error)
        assertEquals("socket closed", staleErrOutcome.error?.message)

        // 2. Stale RPC success must still report null error (server accepted the prompt).
        val staleOkOutcome = resolvePromptExecutionOutcome(
            res = Result.success("""{"result":{"stopReason":"end_turn"}}"""),
            isStale = true,
        )
        assertNull(staleOkOutcome.error)
        assertFalse(staleOkOutcome.acceptedAsync)

        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val shadowNm = shadowOf(nm)
        TurnActionBridge.isAppInForeground = false

        // 3. Reconnect CancellationException before RPC succeeds must post retry fallback preserving draft.
        val settledReconnect = AtomicBoolean(false)
        val reconnectTracker = ActiveQuickReplyTracker(
            appContext = context,
            quickReply = ActiveQuickReplyContext(
                sessionId = "sess-reconnect",
                notifId = 200_961,
                replyText = "Keep draft across reconnect",
                onClearNotification = {},
                onDispatchSettled = { settledReconnect.set(true) },
            ),
        )
        reconnectTracker.onJobCompleted(CancellationException("Connection interrupted"))
        assertTrue(settledReconnect.get())
        val reconnectNotif = shadowNm.getNotification(200_961)
        assertNotNull("Reconnect cancellation must post Quick-Reply retry notification", reconnectNotif)
        assertEquals("Redstart · Quick reply failed", reconnectNotif.extras.getCharSequence(Notification.EXTRA_TITLE).toString())
        assertEquals(
            "Tap to open Redstart and retry (Connection interrupted).",
            reconnectNotif.extras.getCharSequence(Notification.EXTRA_TEXT).toString(),
        )
        assertEquals(
            "Keep draft across reconnect",
            shadowOf(reconnectNotif.contentIntent).savedIntent.getStringExtra(NotificationQuickReply.EXTRA_QUICK_REPLY_DRAFT),
        )

        // 4. User-superseded steer prompt cancellation must NOT post a spurious failure notification.
        val settledSuperseded = AtomicBoolean(false)
        val supersededTracker = ActiveQuickReplyTracker(
            appContext = context,
            quickReply = ActiveQuickReplyContext(
                sessionId = "sess-superseded",
                notifId = 200_962,
                replyText = "Old turn",
                onClearNotification = {},
                onDispatchSettled = { settledSuperseded.set(true) },
            ),
        )
        supersededTracker.onJobCompleted(SupersededPromptCancellationException())
        assertTrue(settledSuperseded.get())
        assertNull("Superseded turn must NOT post failure notification", shadowNm.getNotification(200_962))

        // 5. Already-succeeded RPC cancelled during post-turn cleanup must NOT post failure notification.
        val settledOk = AtomicBoolean(false)
        val okTracker = ActiveQuickReplyTracker(
            appContext = context,
            quickReply = ActiveQuickReplyContext(
                sessionId = "sess-ok",
                notifId = 200_963,
                replyText = "Delivered reply",
                onClearNotification = {},
                onDispatchSettled = { settledOk.set(true) },
            ),
        )
        okTracker.markSucceeded()
        okTracker.onJobCompleted(CancellationException("Connection interrupted"))
        assertTrue(settledOk.get())
        assertNull("Succeeded RPC must NOT post failure notification on later cancel", shadowNm.getNotification(200_963))

        // 6. RPC error followed by job cancellation must post failure only once (keeping original error message).
        val settledOnce = AtomicBoolean(false)
        val onceTracker = ActiveQuickReplyTracker(
            appContext = context,
            quickReply = ActiveQuickReplyContext(
                sessionId = "sess-once",
                notifId = 200_964,
                replyText = "Single alert",
                onClearNotification = {},
                onDispatchSettled = { settledOnce.set(true) },
            ),
        )
        onceTracker.reportFailure(IllegalStateException("broken pipe"))
        onceTracker.onJobCompleted(CancellationException("Connection interrupted"))
        assertTrue(settledOnce.get())
        val onceNotif = shadowNm.getNotification(200_964)
        assertNotNull(onceNotif)
        assertEquals(
            "Tap to open Redstart and retry (broken pipe).",
            onceNotif.extras.getCharSequence(Notification.EXTRA_TEXT).toString(),
        )
    }

    @Test
    fun persistEnqueuedPromptReportsQuickReplyFailureEvenAfterEpochChanges() {
        val server = ServerSocket(0, 4, InetAddress.getByName("127.0.0.1"))
        val requestReceived = CountDownLatch(1)
        val releaseResponse = CountDownLatch(1)
        val serverThread = Thread {
            runCatching {
                server.accept().use { sock ->
                    val reader = BufferedReader(InputStreamReader(sock.getInputStream()))
                    while (true) {
                        val line = reader.readLine() ?: break
                        if (line.isEmpty()) break
                    }
                    requestReceived.countDown()
                    releaseResponse.await(5, TimeUnit.SECONDS)
                    sock.getOutputStream().write(
                        "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".toByteArray(),
                    )
                    sock.getOutputStream().flush()
                }
            }
        }.apply { start() }

        val vm = RedstartViewModel(context as Application)
        try {
            TurnActionBridge.isAppInForeground = false
            val wsUrl = "ws://127.0.0.1:${server.localPort}/ws"
            val state = RedstartUiState(
                url = wsUrl,
                sessionId = "sess-queue-race",
                isConnected = true,
                isGenerating = true,
            )
            val epochField = RedstartViewModel::class.java.getDeclaredField("connectionEpoch").apply { isAccessible = true }
            val epoch = epochField.get(vm) as AtomicLong
            val persistMethod = RedstartViewModel::class.java.getDeclaredMethod(
                "persistEnqueuedPromptAsync",
                RedstartUiState::class.java,
                String::class.java,
                String::class.java,
                String::class.java,
                List::class.java,
                List::class.java,
                RecordedAudioClip::class.java,
                ActiveQuickReplyContext::class.java,
            ).apply { isAccessible = true }

            val settled = CountDownLatch(1)
            val qr = ActiveQuickReplyContext(
                sessionId = "sess-queue-race",
                notifId = 200_971,
                replyText = "Queued while reconnecting",
                onClearNotification = {},
                onDispatchSettled = { settled.countDown() },
            )
            persistMethod.invoke(
                vm,
                state,
                "sess-queue-race",
                "pending-1",
                "Queued while reconnecting",
                emptyList<PendingImageAttachment>(),
                emptyList<PromptResourceAttachment>(),
                null,
                qr,
            )

            assertTrue("Enqueue HTTP POST must reach test server", requestReceived.await(3, TimeUnit.SECONDS))
            // Advance connectionEpoch while the enqueue HTTP request is in flight (simulating reconnect).
            epoch.incrementAndGet()
            releaseResponse.countDown()
            assertTrue("Quick-Reply settlement must complete", settled.await(5, TimeUnit.SECONDS))

            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            val fallback = shadowOf(nm).getNotification(200_971)
            assertNotNull(
                "Failed active-session queued Quick-Reply must still post retry notification when connectionEpoch advanced",
                fallback,
            )
            assertEquals("Redstart · Quick reply failed", fallback.extras.getCharSequence(Notification.EXTRA_TITLE).toString())
            assertEquals(
                "Queued while reconnecting",
                shadowOf(fallback.contentIntent).savedIntent.getStringExtra(NotificationQuickReply.EXTRA_QUICK_REPLY_DRAFT),
            )
        } finally {
            releaseResponse.countDown()
            runCatching { server.close() }
            serverThread.join(2_000)
            RedstartViewModel::class.java.getDeclaredMethod("onCleared").apply { isAccessible = true }.invoke(vm)
        }
    }

    @Test
    fun prepareOptimisticPromptTurnSetsIsGeneratingBeforeTurnServiceAndResistsIdleStop() {
        val vm = RedstartViewModel(context as Application)
        try {
            TurnActionBridge.isAppInForeground = false
            val stateField = RedstartViewModel::class.java.getDeclaredField("_state").apply { isAccessible = true }
            @Suppress("UNCHECKED_CAST")
            val stateFlow = stateField.get(vm) as MutableStateFlow<RedstartUiState>
            stateFlow.value = RedstartUiState(
                url = "ws://127.0.0.1:8080/ws",
                sessionId = "sess-opt",
                isConnected = true,
                isGenerating = false,
            )

            val prepareMethod = RedstartViewModel::class.java.getDeclaredMethod(
                "prepareOptimisticPromptTurn",
                String::class.java,
                String::class.java,
                String::class.java,
                RecordedAudioClip::class.java,
                List::class.java,
                List::class.java,
                Boolean::class.javaPrimitiveType,
                Boolean::class.javaPrimitiveType,
            ).apply { isAccessible = true }
            val stopIfIdleMethod = RedstartViewModel::class.java.getDeclaredMethod("stopTurnServiceIfIdle").apply {
                isAccessible = true
            }

            // clearComposerDraft = false corresponds to Quick-Reply (notification-action FGS exemption).
            prepareMethod.invoke(
                vm,
                "sess-opt",
                "u-1",
                "Hello from shade",
                null,
                emptyList<PendingImageAttachment>(),
                emptyList<PromptResourceAttachment>(),
                false,
                false,
            )

            assertTrue("isGenerating must be true immediately after prepareOptimisticPromptTurn", stateFlow.value.isGenerating)
            assertTrue("RedstartTurnService must be wanted", RedstartTurnService.isWanted())

            stopIfIdleMethod.invoke(vm)
            assertTrue("stopTurnServiceIfIdle must NOT kill FGS while optimistic turn is generating", RedstartTurnService.isWanted())
        } finally {
            RedstartViewModel::class.java.getDeclaredMethod("onCleared").apply { isAccessible = true }.invoke(vm)
        }
    }
}
