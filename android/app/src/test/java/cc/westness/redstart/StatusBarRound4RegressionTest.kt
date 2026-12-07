package cc.westness.redstart

import android.Manifest
import android.app.Application
import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Looper
import androidx.lifecycle.viewModelScope
import androidx.test.core.app.ApplicationProvider
import java.lang.reflect.Modifier
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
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

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class StatusBarRound4RegressionTest {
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
    fun stopTurnSettlementAndTimeoutPreserveNewlyGeneratingTurnFgs() {
        val generating = AtomicBoolean(true)
        val settleRef = AtomicReference<(() -> Unit)?>(null)
        TurnActionBridge.registerNotificationHandlers(
            owner = this,
            onCancelTurn = { settle -> settleRef.set(settle) },
            onPermissionDecision = { _, _, settle -> settle() },
            onQuickReply = null,
            isTurnGenerating = { generating.get() },
        )

        TurnActionBridge.isAppInForeground = false
        assertTrue(RedstartTurnService.startOrUpdate(context, "Turn #1", "Thinking…", allowFromNotificationAction = true))
        assertTrue(RedstartTurnService.isWanted())

        // User taps Stop on Turn #1; before cancelTurn settles, Turn #2 starts (generating stays true).
        val receiver = NotificationActionReceiver()
        receiver.onReceive(context, Intent(RedstartNotifications.ACTION_STOP_TURN))
        val firstSettle = settleRef.getAndSet(null)
        assertNotNull("ACTION_STOP_TURN must invoke async cancel handler", firstSettle)

        firstSettle!!.invoke()
        shadowOf(Looper.getMainLooper()).idle()
        assertTrue(
            "Stale Turn #1 cancel settlement must NOT kill RedstartTurnService while Turn #2 is generating",
            RedstartTurnService.isWanted(),
        )

        // Also test the runGoAsync timeout path while Turn #2 is still actively generating.
        receiver.onReceive(context, Intent(RedstartNotifications.ACTION_STOP_TURN))
        assertNotNull(settleRef.get())
        shadowOf(Looper.getMainLooper()).idleFor(NotificationQuickReply.GO_ASYNC_TIMEOUT_MS + 500L, TimeUnit.MILLISECONDS)
        assertTrue(
            "ACTION_STOP_TURN goAsync timeout must NOT kill RedstartTurnService while Turn #2 is generating",
            RedstartTurnService.isWanted(),
        )

        // Once no turn is generating, settlement cleanly stops RedstartTurnService.
        generating.set(false)
        receiver.onReceive(context, Intent(RedstartNotifications.ACTION_STOP_TURN))
        settleRef.get()!!.invoke()
        shadowOf(Looper.getMainLooper()).idle()
        assertFalse("RedstartTurnService must stop when cancel settles and no turn is generating", RedstartTurnService.isActive())
    }

    @Test
    fun redstartTurnServiceOnTimeoutUnconditionallyStopsSelfWithStaleStartId() {
        val controller = Robolectric.buildService(RedstartTurnService::class.java)
        try {
            TurnActionBridge.isAppInForeground = true
            assertTrue(RedstartTurnService.startOrUpdate(context, "Session", "Streaming…"))
            val service = controller.create().get()
            val intent = Intent(context, RedstartTurnService::class.java).apply {
                putExtra("extra_title", "Session")
                putExtra("extra_status", "Streaming…")
            }
            service.onStartCommand(intent, 0, 1)
            service.onStartCommand(intent, 0, 2)
            assertTrue(RedstartTurnService.isActive())
            assertTrue(RedstartTurnService.isWanted())

            // Android 15/16 may pass the earlier startId (1) when dataSync FGS quota expires.
            service.onTimeout(1, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)

            val shadow = shadowOf(service)
            assertTrue("onTimeout must unconditionally stop service", shadow.isStoppedBySelf)
            assertTrue("onTimeout must exit foreground state", shadow.isForegroundStopped)
            assertFalse("onTimeout must clear active state", RedstartTurnService.isActive())
            assertFalse("onTimeout must clear wanted state", RedstartTurnService.isWanted())
        } finally {
            runCatching { controller.destroy() }
        }
    }

    @Test
    fun redstartTurnServiceOnStartCommandNotWantedClearsInstanceBeforeSelfStop() {
        val app = context as Application
        val controller = Robolectric.buildService(RedstartTurnService::class.java)
        try {
            TurnActionBridge.isAppInForeground = true
            val service = controller.create().get()
            // Service was stopped before onStartCommand delivered.
            RedstartTurnService.stop(context)
            assertFalse(RedstartTurnService.isWanted())
            shadowOf(app).clearStartedServices()

            val intent = Intent(context, RedstartTurnService::class.java).apply {
                putExtra("extra_title", "Stale")
                putExtra("extra_status", "Thinking…")
            }
            service.onStartCommand(intent, 0, 1)

            assertTrue("Not-wanted onStartCommand must self-stop", shadowOf(service).isStoppedBySelf)
            assertFalse("activeInstance/isRunning must be cleared atomically", RedstartTurnService.isActive())

            // A subsequent start must start a fresh service intent (not assume the stopped instance is running).
            assertTrue(RedstartTurnService.ensureStartedIfNotWanted(context, "Fresh", "Thinking…"))
            assertNotNull(
                "Revival after atomic teardown must enqueue a new startForegroundService intent",
                shadowOf(app).nextStartedService,
            )
            assertTrue(RedstartTurnService.isWanted())
        } finally {
            runCatching { controller.destroy() }
        }
    }

    @Test
    fun redstartTurnServiceStopRunnableClearsStateAtomicallyForImmediateRevival() {
        val app = context as Application
        val controller = Robolectric.buildService(RedstartTurnService::class.java)
        try {
            TurnActionBridge.isAppInForeground = true
            assertTrue(RedstartTurnService.startOrUpdate(context, "Turn #1", "Streaming…"))
            val service = controller.create().get()
            service.onStartCommand(
                Intent(context, RedstartTurnService::class.java).apply {
                    putExtra("extra_title", "Turn #1")
                    putExtra("extra_status", "Streaming…")
                },
                0,
                1,
            )
            assertTrue(RedstartTurnService.isActive())
            shadowOf(app).clearStartedServices()

            RedstartTurnService.stop(context)
            shadowOf(Looper.getMainLooper()).idle()

            assertTrue("stopRunnable must stop the service", shadowOf(service).isStoppedBySelf)
            assertFalse("stopRunnable must atomically clear activeInstance/isRunning", RedstartTurnService.isActive())
            assertFalse(RedstartTurnService.isWanted())

            assertTrue(RedstartTurnService.ensureStartedIfNotWanted(context, "Turn #2", "Thinking…"))
            assertNotNull(
                "Immediate revival after stopRunnable must enqueue a new startForegroundService intent",
                shadowOf(app).nextStartedService,
            )
            assertTrue(RedstartTurnService.isWanted())
        } finally {
            runCatching { controller.destroy() }
        }
    }

    @Test
    fun activePromptJobIsVolatileAndLazyJobProtectsOptimisticTurnFromSyncActiveTurns() {
        val vm = RedstartViewModel(context as Application)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val jobField = RedstartViewModel::class.java.getDeclaredField("activePromptJob").apply { isAccessible = true }
            assertTrue(
                "activePromptJob must be @Volatile for cross-thread IO visibility",
                Modifier.isVolatile(jobField.modifiers),
            )
            val ownerField = RedstartViewModel::class.java.getDeclaredField("activePromptOwner").apply { isAccessible = true }
            val hasLocalMethod = RedstartViewModel::class.java
                .getDeclaredMethod("hasActiveLocalPromptFor", String::class.java)
                .apply { isAccessible = true }

            val ownerClass = Class.forName("cc.westness.redstart.ActivePromptOwner")
            val ownerCtor = ownerClass.getDeclaredConstructor(Long::class.javaPrimitiveType, String::class.java).apply {
                isAccessible = true
            }
            val owner = ownerCtor.newInstance(1L, "sess-sync-race")
            @Suppress("UNCHECKED_CAST")
            val ownerRef = ownerField.get(vm) as AtomicReference<Any?>
            ownerRef.set(owner)

            // CoroutineStart.LAZY job in New state (before job.start(), where job.isActive == false).
            val gate = CompletableDeferred<Unit>()
            val lazyJob: Job = scope.launch(start = CoroutineStart.LAZY) { gate.await() }
            assertFalse("Unstarted LAZY job has isActive == false", lazyJob.isActive)
            jobField.set(vm, lazyJob)

            val hasLocalBeforeStart = hasLocalMethod.invoke(vm, "sess-sync-race") as Boolean
            assertTrue(
                "hasActiveLocalPromptFor must return true for assigned LAZY prompt job before job.start()",
                hasLocalBeforeStart,
            )

            val optimisticState = RedstartUiState(
                sessionId = "sess-sync-race",
                isConnected = true,
                isGenerating = true,
                activityLabel = "Thinking…",
            )
            val synced = SessionForegroundSync.applyActiveTurnsResult(
                optimisticState,
                emptyMap(),
                hasLocalBeforeStart,
            )
            assertTrue(
                "In-flight syncActiveTurns with empty turnMap must NOT clear isGenerating while LAZY prompt job is queued",
                synced.state.isGenerating,
            )

            // Once cancelled, hasActiveLocalPromptFor must return false.
            lazyJob.cancel()
            assertFalse(
                "Cancelled prompt job must no longer report active local prompt",
                hasLocalMethod.invoke(vm, "sess-sync-race") as Boolean,
            )
        } finally {
            scope.cancel()
            RedstartViewModel::class.java.getDeclaredMethod("onCleared").apply { isAccessible = true }.invoke(vm)
        }
    }

    @Test
    fun backgroundQuickReplyPostsRetryFallbackOnCoroutineCancellation() {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        val executor = Executors.newSingleThreadExecutor()
        try {
            TurnActionBridge.isAppInForeground = false
            val started = CountDownLatch(1)
            val settled = CountDownLatch(1)
            val cleared = AtomicBoolean(false)
            val bgErrors = AtomicReference<String?>(null)
            val bgFinished = AtomicInteger(0)
            val gate = CompletableDeferred<Unit>()
            val notifId = 200_981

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
                onBackgroundError = { bgErrors.set(it) },
                onBackgroundFinished = { bgFinished.incrementAndGet() },
            )

            assertTrue(
                NotificationQuickReply.dispatchFromViewModel(
                    env,
                    QuickReplyBroadcast(
                        sessionId = "sess-bg-cancel",
                        replyText = "Do not drop this reply",
                        notifId = notifId,
                        onDispatchSettled = { settled.countDown() },
                        onClearNotification = { cleared.set(true) },
                    ),
                ),
            )
            assertTrue("Source notification is cleared before IO starts", cleared.get())
            assertTrue("Background reply coroutine must start", started.await(3, TimeUnit.SECONDS))

            // Simulate ViewModel.onCleared() cancelling the scope while the IO RPC is in flight.
            executor.execute { scope.cancel(CancellationException("ViewModel cleared")) }

            assertTrue("goAsync settlement must complete after cancellation", settled.await(3, TimeUnit.SECONDS))
            assertFalse("Active background reply count must return to 0", NotificationQuickReply.hasActiveBackgroundReplies())
            assertEquals(1, bgFinished.get())
            assertNotNull("onBackgroundError must be notified on cancellation", bgErrors.get())

            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            val fallback = shadowOf(nm).getNotification(notifId)
            assertNotNull("Cancelled background Quick-Reply must post retry fallback notification", fallback)
            assertEquals(
                "Redstart · Quick reply failed",
                fallback.extras.getCharSequence(Notification.EXTRA_TITLE).toString(),
            )
            assertEquals(
                "Do not drop this reply",
                shadowOf(fallback.contentIntent).savedIntent.getStringExtra(NotificationQuickReply.EXTRA_QUICK_REPLY_DRAFT),
            )

            // Also verify pre-cancelled scope posts retry fallback without dropping the draft.
            val preCancelledSettled = CountDownLatch(1)
            val preCancelledNotifId = 200_982
            assertTrue(
                NotificationQuickReply.dispatchFromViewModel(
                    env,
                    QuickReplyBroadcast(
                        sessionId = "sess-bg-precancel",
                        replyText = "Pre-cancelled draft",
                        notifId = preCancelledNotifId,
                        onDispatchSettled = { preCancelledSettled.countDown() },
                        onClearNotification = {},
                    ),
                ),
            )
            assertTrue(preCancelledSettled.await(3, TimeUnit.SECONDS))
            val preFallback = shadowOf(nm).getNotification(preCancelledNotifId)
            assertNotNull("Pre-cancelled scope must still post retry fallback notification", preFallback)
            assertEquals(
                "Pre-cancelled draft",
                shadowOf(preFallback.contentIntent).savedIntent.getStringExtra(NotificationQuickReply.EXTRA_QUICK_REPLY_DRAFT),
            )
        } finally {
            scope.cancel()
            executor.shutdownNow()
        }
    }

    @Test
    fun activeElicitationAndPermissionQuickReplyReportFailureOnDisconnectOrCancel() {
        val vm = RedstartViewModel(context as Application)
        try {
            TurnActionBridge.isAppInForeground = false
            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager

            // 1. Mid-dispatch disconnect (client == null) in respondToElicitation must report failure & settle.
            val elicitSettled = AtomicBoolean(false)
            val elicitNotifId = 200_983
            val elicitTracker = ActiveQuickReplyTracker(
                appContext = context,
                quickReply = ActiveQuickReplyContext(
                    sessionId = "sess-elicit",
                    notifId = elicitNotifId,
                    replyText = "Yes, proceed with migration",
                    onClearNotification = {},
                    onDispatchSettled = { elicitSettled.set(true) },
                ),
            )
            vm.respondToElicitation(
                requestIdJson = "1",
                action = "accept",
                contentJson = """{"answer":"Yes"}""",
                onSettled = { elicitTracker.onJobCompleted(null) },
                onFailure = { elicitTracker.reportFailure(it) },
            )
            assertTrue("respondToElicitation must settle when client is null", elicitSettled.get())
            val elicitFallback = shadowOf(nm).getNotification(elicitNotifId)
            assertNotNull("respondToElicitation must post retry fallback when client became null", elicitFallback)
            assertEquals(
                "Yes, proceed with migration",
                shadowOf(elicitFallback.contentIntent).savedIntent.getStringExtra(NotificationQuickReply.EXTRA_QUICK_REPLY_DRAFT),
            )

            // 2. Mid-dispatch disconnect (client == null) in respondToPermission must also report failure & settle.
            val permSettled = AtomicBoolean(false)
            val permNotifId = 200_984
            val permTracker = ActiveQuickReplyTracker(
                appContext = context,
                quickReply = ActiveQuickReplyContext(
                    sessionId = "sess-perm",
                    notifId = permNotifId,
                    replyText = "Approve once",
                    onClearNotification = {},
                    onDispatchSettled = { permSettled.set(true) },
                ),
            )
            vm.respondToPermission(
                requestId = 42UL,
                option = null,
                onSettled = { permTracker.onJobCompleted(null) },
                onFailure = { permTracker.reportFailure(it) },
            )
            assertTrue("respondToPermission must settle when client is null", permSettled.get())
            val permFallback = shadowOf(nm).getNotification(permNotifId)
            assertNotNull("respondToPermission must post retry fallback when client became null", permFallback)
            assertEquals(
                "Approve once",
                shadowOf(permFallback.contentIntent).savedIntent.getStringExtra(NotificationQuickReply.EXTRA_QUICK_REPLY_DRAFT),
            )

            // 3. CancellationException during launchInteractiveResponse must post retry fallback once and settle.
            val launchMethod = RedstartViewModel::class.java.declaredMethods
                .first { it.name == "launchInteractiveResponse" }
                .apply { isAccessible = true }
            val okNotifId = 200_985
            val okSettled = CountDownLatch(1)
            val okTracker = ActiveQuickReplyTracker(
                appContext = context,
                quickReply = ActiveQuickReplyContext(
                    sessionId = "sess-ok",
                    notifId = okNotifId,
                    replyText = "Already delivered",
                    onClearNotification = {},
                    onDispatchSettled = { okSettled.countDown() },
                ),
            )
            val okRpc: suspend () -> Unit = {}
            val noopRevert: (RedstartUiState, Throwable) -> RedstartUiState = { s, _ -> s }
            launchMethod.invoke(
                vm,
                okRpc,
                { okTracker.onJobCompleted(null) },
                { err: Throwable -> okTracker.reportFailure(err) },
                noopRevert,
            )
            assertTrue("Successful interactive response must settle", okSettled.await(3, TimeUnit.SECONDS))
            assertNull("Successful interactive response must NOT post failure fallback", shadowOf(nm).getNotification(okNotifId))

            val cancelNotifId = 200_986
            val rpcStarted = CountDownLatch(1)
            val cancelSettled = CountDownLatch(1)
            val gate = CompletableDeferred<Unit>()
            val cancelTracker = ActiveQuickReplyTracker(
                appContext = context,
                quickReply = ActiveQuickReplyContext(
                    sessionId = "sess-cancel",
                    notifId = cancelNotifId,
                    replyText = "Cancelled mid-RPC",
                    onClearNotification = {},
                    onDispatchSettled = { cancelSettled.countDown() },
                ),
            )
            val hangingRpc: suspend () -> Unit = {
                rpcStarted.countDown()
                gate.await()
            }
            launchMethod.invoke(
                vm,
                hangingRpc,
                { cancelTracker.onJobCompleted(null) },
                { err: Throwable -> cancelTracker.reportFailure(err) },
                noopRevert,
            )
            assertTrue("Interactive response RPC must start before cancellation", rpcStarted.await(3, TimeUnit.SECONDS))

            // Cancel viewModelScope (as AndroidX ViewModelStore.clear() does on ViewModel teardown).
            vm.viewModelScope.cancel(CancellationException("ViewModel cleared"))

            assertTrue("Cancelled interactive response must settle", cancelSettled.await(3, TimeUnit.SECONDS))
            val cancelFallback = shadowOf(nm).getNotification(cancelNotifId)
            assertNotNull("Cancelled interactive Quick-Reply must post retry fallback notification", cancelFallback)
            assertEquals(
                "Cancelled mid-RPC",
                shadowOf(cancelFallback.contentIntent).savedIntent.getStringExtra(NotificationQuickReply.EXTRA_QUICK_REPLY_DRAFT),
            )
        } finally {
            runCatching {
                RedstartViewModel::class.java.getDeclaredMethod("onCleared").apply { isAccessible = true }.invoke(vm)
            }
        }
    }
}
