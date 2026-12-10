package cc.westness.redstart

import android.Manifest
import android.app.Application
import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Bundle
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.dp
import androidx.core.app.NotificationCompat
import androidx.core.app.RemoteInput
import androidx.test.core.app.ApplicationProvider
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class StatusBarRound2RegressionTest {
    @get:Rule
    @Suppress("DEPRECATION")
    val composeRule = createComposeRule()

    private lateinit var context: Context

    @Before
    fun setUp() {
        context = ApplicationProvider.getApplicationContext()
        shadowOf(context as Application).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        TurnActionBridge.resetForTest(defaultForeground = false)
        ActiveDownloadTracker.clearAll()
    }

    @After
    fun tearDown() {
        TurnActionBridge.resetForTest(defaultForeground = true)
        ActiveDownloadTracker.clearAll()
        RedstartTurnService.stop(context)
    }

    @Test
    fun permissionAlertAndOngoingNotificationsStripBidiAndControlCharacters() {
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val shadowNm = shadowOf(nm)

        RedstartNotifications.notifyPermissionRequest(
            context = context,
            requestId = 77UL,
            title = "Run \u202Erm -rf /\u0007\nSecond\u2066Line\u0085",
            approveOptionId = "allow_once",
            approveLabel = "\u202E\u0007",
            sessionId = "sess-sec",
            sessionTitle = "Repo\u202E\u0000Title",
            isActiveSession = false,
        )
        val permNotif = shadowNm.getNotification(RedstartNotifications.permissionNotificationId(77UL))
        assertNotNull(permNotif)
        val permTitle = permNotif.extras.getCharSequence(Notification.EXTRA_TITLE).toString()
        val permText = permNotif.extras.getCharSequence(Notification.EXTRA_TEXT).toString()
        val permBigText = permNotif.extras.getCharSequence(NotificationCompat.EXTRA_BIG_TEXT).toString()
        assertEquals("RepoTitle · Permission requested", permTitle)
        assertEquals("Run rm -rf / SecondLine", permText)
        assertEquals("Run rm -rf /\nSecondLine", permBigText)
        assertFalse(IntentSecurityHelper.containsForbiddenChars(permTitle))
        assertFalse(IntentSecurityHelper.containsForbiddenChars(permText))
        assertFalse(IntentSecurityHelper.containsForbiddenChars(permBigText, allowNewlines = true))
        val approveAction = permNotif.actions?.firstOrNull()
        assertNotNull(approveAction)
        assertEquals("Blank/control-only approveLabel must fall back to Approve", "Approve", approveAction!!.title.toString())

        RedstartNotifications.notifyTurnCompleted(
            context = context,
            sessionTitle = "Agent\u202E\u0007",
            replyPreview = "Done\u202E \u0007ok\u200F",
            sessionId = "sess-done",
            isActiveSession = false,
        )
        val doneNotif = shadowNm.getNotification(RedstartNotifications.waitingNotificationId("sess-done"))
        assertNotNull(doneNotif)
        assertEquals("Agent · Ready", doneNotif.extras.getCharSequence(Notification.EXTRA_TITLE).toString())
        assertEquals("Done ok", doneNotif.extras.getCharSequence(Notification.EXTRA_TEXT).toString())

        RedstartNotifications.notifyAwaitingResponse(
            context = context,
            sessionId = "sess-wait",
            sessionTitle = "Build\u2066Box\u0000",
            messagePreview = "Pick\u202E one\u0085",
            isQuestion = true,
            isActiveSession = false,
        )
        val waitNotif = shadowNm.getNotification(RedstartNotifications.waitingNotificationId("sess-wait"))
        assertNotNull(waitNotif)
        assertEquals("BuildBox · Needs your answer", waitNotif.extras.getCharSequence(Notification.EXTRA_TITLE).toString())
        assertEquals("Pick one", waitNotif.extras.getCharSequence(Notification.EXTRA_TEXT).toString())

        val ongoingTurn = RedstartNotifications.buildOngoingTurnNotification(
            context = context,
            sessionTitle = "Fix\u202Ebug\u0007",
            statusText = "Running\u200F tool\u0000…",
            showStopAction = true,
        )
        assertEquals("Fixbug", ongoingTurn.extras.getCharSequence(Notification.EXTRA_TITLE).toString())
        assertEquals("Running tool…", ongoingTurn.extras.getCharSequence(Notification.EXTRA_TEXT).toString())

        val dummyPending = PendingIntent.getActivity(
            context,
            999,
            Intent(context, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val ongoingDl = NotificationLiveUpdates.buildOngoingDownloadNotification(
            context = context,
            spec = OngoingDownloadNotificationSpec(
                channelId = WorkspaceDownloadService.CHANNEL_DOWNLOADS,
                title = "Downloading \u202Eapk\u0007",
                text = "50%\u2066 \u0085done",
                percent = 50,
                openPending = dummyPending,
                cancelLabel = "Cancel",
                cancelPending = dummyPending,
                publicVersion = RedstartNotifications.buildPublicAlert(
                    context,
                    WorkspaceDownloadService.CHANNEL_DOWNLOADS,
                    "Redstart",
                    "Downloading",
                ),
            ),
        )
        assertEquals("Downloading apk", ongoingDl.extras.getCharSequence(Notification.EXTRA_TITLE).toString())
        assertEquals("50% done", ongoingDl.extras.getCharSequence(Notification.EXTRA_TEXT).toString())
    }

    @Test
    fun quickReplyClearRunsBeforeFastFailureFallbackNotification() {
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val shadowNm = shadowOf(nm)
        val notifId = 200_777
        val sessionId = "sess-fast-fail"

        // Post an initial notification for this session.
        RedstartNotifications.notifyAwaitingResponse(
            context = context,
            sessionId = sessionId,
            sessionTitle = "Session B",
            messagePreview = "Ready",
            isQuestion = false,
            isActiveSession = false,
        )

        // Simulate a handler that clears synchronously before launching IO, then IO fails immediately
        // and posts the retry fallback notification BEFORE handleBroadcast resumes after handler.invoke().
        TurnActionBridge.registerQuickReplyHandler(
            owner = this,
            onCancelTurn = {},
            onPermissionDecision = { _, _ -> },
            onQuickReply = { req ->
                req.onClearNotification()
                NotificationQuickReply.postQuickReplyFailureFallback(
                    context = context,
                    notifId = req.notifId,
                    sessionId = req.sessionId,
                    replyText = req.replyText,
                    err = IllegalStateException("broken pipe"),
                )
                req.onDispatchSettled()
                true
            },
        )

        val replyIntent = NotificationQuickReply.buildQuickReplyIntent(context, notifId, sessionId)
        val remoteInput = RemoteInput.Builder(NotificationQuickReply.KEY_QUICK_REPLY_TEXT).build()
        RemoteInput.addResultsToIntent(
            arrayOf(remoteInput),
            replyIntent,
            Bundle().apply { putCharSequence(NotificationQuickReply.KEY_QUICK_REPLY_TEXT, "Keep my reply") },
        )
        NotificationQuickReply.handleBroadcast(context, replyIntent)

        val fallback = shadowNm.getNotification(notifId)
        assertNotNull("Fast-failing retry fallback notification must NOT be cancelled by handleBroadcast", fallback)
        assertEquals("Redstart · Quick reply failed", fallback.extras.getCharSequence(Notification.EXTRA_TITLE).toString())
        val openIntent = shadowOf(fallback.contentIntent).savedIntent
        assertEquals("Keep my reply", openIntent.getStringExtra(NotificationQuickReply.EXTRA_QUICK_REPLY_DRAFT))
    }

    @Test
    fun fallbackDownloadPreDispatchAndCancelledScopeReleaseDedupKeyAndTracker() {
        val cancelledScope = CoroutineScope(SupervisorJob() + Dispatchers.IO).apply { cancel() }
        val key1 = "/repo\u0000cancelled-scope.apk"
        val id1 = WorkspaceDownloadService.allocateId()
        assertTrue(WorkspaceDownloadCoordinator.reserveKeyForTest(key1))
        ActiveDownloadTracker.onStarted(id1, "cancelled-scope.apk")

        WorkspaceDownloadCoordinator.launchFallbackJob(cancelledScope, id1, key1) {
            // Never executes because scope is already cancelled.
        }

        assertFalse("Cancelled-scope fallback must release dedup key via invokeOnCompletion", WorkspaceDownloadCoordinator.hasInFlightKeyForTest(key1))
        assertTrue("Cancelled-scope fallback must clear ActiveDownloadTracker", ActiveDownloadTracker.downloads.value.none { it.id == id1 })

        // Active scope cancelled via cancelDownload before completion must also release key & tracker.
        val activeScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val key2 = "/repo\u0000pre-cancel.apk"
            val id2 = WorkspaceDownloadService.allocateId()
            val gate = CompletableDeferred<Unit>()
            assertTrue(WorkspaceDownloadCoordinator.reserveKeyForTest(key2))
            ActiveDownloadTracker.onStarted(id2, "pre-cancel.apk")

            val job = WorkspaceDownloadCoordinator.launchFallbackJob(activeScope, id2, key2) {
                gate.await()
            }
            WorkspaceDownloadCoordinator.cancelDownload(context, id2)

            val done = CountDownLatch(1)
            job.invokeOnCompletion { done.countDown() }
            assertTrue(done.await(3, TimeUnit.SECONDS))
            assertFalse("cancelDownload must release dedup key", WorkspaceDownloadCoordinator.hasInFlightKeyForTest(key2))
            assertTrue("cancelDownload must clear ActiveDownloadTracker", ActiveDownloadTracker.downloads.value.none { it.id == id2 })
        } finally {
            activeScope.cancel()
        }
    }

    @Test
    fun stageFallbackDraftNeverCorruptsOtherSessionOrDuplicatesUnderContention() {
        val drafts = java.util.concurrent.ConcurrentHashMap<String, SessionDraft>()
        val state = MutableStateFlow(
            RedstartUiState(sessionId = "sess-A", composerDraft = "Draft for A", isConnected = false),
        )

        NotificationQuickReply.stageFallbackDraft(drafts, state, "sess-B", "Reply for B")
        assertEquals("sess-A", state.value.sessionId)
        assertEquals("Draft for A", state.value.composerDraft)
        assertEquals("Reply for B", drafts["sess-B"]?.text)

        // Connecting to sess-B with cleared composer restores sess-B's staged draft via applyConnectSuccess.
        val connectedB = SessionLifecycleReducers.applyConnectSuccess(
            current = RedstartUiState(sessionId = "sess-B", composerDraft = ""),
            activeSession = "sess-B",
            updatedSessions = emptyList(),
            restoredDraft = drafts["sess-B"],
        )
        assertEquals("Reply for B", connectedB.composerDraft)

        // Concurrent _state CAS updates during stageFallbackDraft must never duplicate draft text.
        val contentionScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val stopHammer = AtomicBoolean(false)
            val hammerStarted = CountDownLatch(1)
            val hammer = contentionScope.launch {
                hammerStarted.countDown()
                while (!stopHammer.get()) {
                    state.update { it.copy(hapticEventSeq = it.hapticEventSeq + 1) }
                }
            }
            assertTrue(hammerStarted.await(2, TimeUnit.SECONDS))
            NotificationQuickReply.stageFallbackDraft(drafts, state, "sess-A", "Appended once")
            stopHammer.set(true)
            hammer.cancel()
            assertEquals("Draft for A\n\nAppended once", state.value.composerDraft)
            assertEquals("Draft for A\n\nAppended once", drafts["sess-A"]?.text)
        } finally {
            contentionScope.cancel()
        }
    }

    @Test
    fun stopTurnAndPermissionReceiverActionsDeferSettlementAndFgsStopUntilAsyncCompletes() {
        val stopSettleRef = AtomicReference<(() -> Unit)?>(null)
        val permSettleRef = AtomicReference<(() -> Unit)?>(null)
        val permReceived = AtomicReference<Pair<ULong, String?>?>(null)

        TurnActionBridge.registerNotificationHandlers(
            owner = this,
            onCancelTurn = { settle -> stopSettleRef.set(settle) },
            onPermissionDecision = { reqId, optId, settle ->
                permReceived.set(reqId to optId)
                permSettleRef.set(settle)
            },
            onQuickReply = null,
        )

        // Start turn FGS via notification exemption; ACTION_STOP_TURN must NOT tear it down before cancelTurn settles.
        TurnActionBridge.isAppInForeground = false
        assertTrue(RedstartTurnService.startOrUpdate(context, "Session", "Thinking…", allowFromNotificationAction = true))
        assertTrue(RedstartTurnService.isActive())

        val receiver = NotificationActionReceiver()
        receiver.onReceive(context, Intent(RedstartNotifications.ACTION_STOP_TURN))
        assertNotNull("ACTION_STOP_TURN must pass async settlement callback", stopSettleRef.get())
        assertTrue("RedstartTurnService must remain active until cancelTurn settles", RedstartTurnService.isActive())

        stopSettleRef.get()!!.invoke()
        assertFalse("RedstartTurnService must stop once cancelTurn settles", RedstartTurnService.isActive())

        receiver.onReceive(
            context,
            Intent(RedstartNotifications.ACTION_PERMISSION_APPROVE).apply {
                putExtra(RedstartNotifications.EXTRA_REQUEST_ID, 99L)
                putExtra(RedstartNotifications.EXTRA_OPTION_ID, "allow_always")
            },
        )
        assertEquals(99UL to "allow_always", permReceived.get())
        assertNotNull("ACTION_PERMISSION_APPROVE must hold async settlement until RPC finishes", permSettleRef.get())
        permSettleRef.get()!!.invoke()
    }

    @Test
    fun activeSessionQuickReplyDefersSettlementAndPostsBackgroundFailureFallback() {
        val settled = AtomicBoolean(false)
        val capturedCtx = AtomicReference<ActiveQuickReplyContext?>(null)
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val env = NotificationQuickReply.QuickReplyDispatchEnv(
                appContext = context,
                state = RedstartUiState(sessionId = "sess-active", isConnected = true, isLoadingSession = false),
                scope = scope,
                sendBackgroundPrompt = { _, _, _ -> },
                sendActiveSessionText = { _, ctx ->
                    capturedCtx.set(ctx)
                    true
                },
                onBackgroundDispatched = {},
                onBackgroundError = {},
                onBackgroundFinished = {},
            )
            val req = QuickReplyBroadcast(
                sessionId = "sess-active",
                replyText = "Answer from shade",
                notifId = 200_888,
                onDispatchSettled = { settled.set(true) },
            )

            assertTrue(NotificationQuickReply.dispatchFromViewModel(env, req))
            assertNotNull("Active-session dispatch must pass ActiveQuickReplyContext", capturedCtx.get())
            assertFalse("Active-session Quick-Reply must NOT settle goAsync() synchronously before IO finishes", settled.get())

            TurnActionBridge.isAppInForeground = false
            NotificationQuickReply.reportActiveReplyFailureIfBackground(
                context = context,
                qr = capturedCtx.get()!!,
                err = IllegalStateException("socket \u202Ereset"),
            )
            capturedCtx.get()!!.onDispatchSettled()
            assertTrue(settled.get())

            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            val fallback = shadowOf(nm).getNotification(200_888)
            assertNotNull("Active-session background Quick-Reply failure must post retry notification", fallback)
            assertEquals("Redstart · Quick reply failed", fallback.extras.getCharSequence(Notification.EXTRA_TITLE).toString())
            assertEquals(
                "Tap to open Redstart and retry (socket reset).",
                fallback.extras.getCharSequence(Notification.EXTRA_TEXT).toString(),
            )
            val openIntent = shadowOf(fallback.contentIntent).savedIntent
            assertEquals("Answer from shade", openIntent.getStringExtra(NotificationQuickReply.EXTRA_QUICK_REPLY_DRAFT))
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun concurrentBackgroundRepliesAndCancelledScopeTrackActiveCountAndProtectTurnService() {
        // 1. Already-cancelled scope must NOT leak activeBackgroundReplies > 0.
        val cancelledScope = CoroutineScope(SupervisorJob() + Dispatchers.IO).apply { cancel() }
        val cancelledFinished = AtomicInteger(0)
        val cancelledSettled = AtomicBoolean(false)
        val cancelledEnv = NotificationQuickReply.QuickReplyDispatchEnv(
            appContext = context,
            state = RedstartUiState(sessionId = "sess-A", isConnected = true),
            scope = cancelledScope,
            sendBackgroundPrompt = { _, _, _ -> },
            sendActiveSessionText = { _, _ -> false },
            onBackgroundDispatched = {},
            onBackgroundError = {},
            onBackgroundFinished = { cancelledFinished.incrementAndGet() },
        )
        assertTrue(
            NotificationQuickReply.dispatchFromViewModel(
                cancelledEnv,
                QuickReplyBroadcast("sess-B", "hello", 200_901, onDispatchSettled = { cancelledSettled.set(true) }),
            ),
        )
        assertFalse("Cancelled scope must never leak activeBackgroundReplies", NotificationQuickReply.hasActiveBackgroundReplies())
        assertTrue("Cancelled scope must still invoke onDispatchSettled", cancelledSettled.get())
        assertEquals(1, cancelledFinished.get())

        // 2. Two concurrent background replies must not race or stop RedstartTurnService while one is still active.
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val gate1 = CompletableDeferred<Unit>()
            val gate2 = CompletableDeferred<Unit>()
            val started1 = CountDownLatch(1)
            val started2 = CountDownLatch(1)
            val settled1 = CountDownLatch(1)
            val settled2 = CountDownLatch(1)
            val bgFinishedCount = AtomicInteger(0)

            val env = NotificationQuickReply.QuickReplyDispatchEnv(
                appContext = context,
                state = RedstartUiState(sessionId = "sess-A", isConnected = true, isGenerating = false),
                scope = scope,
                sendBackgroundPrompt = { sid, _, _ ->
                    if (sid == "sess-B") {
                        started1.countDown()
                        gate1.await()
                    } else {
                        started2.countDown()
                        gate2.await()
                    }
                },
                sendActiveSessionText = { _, _ -> false },
                onBackgroundDispatched = {},
                onBackgroundError = {},
                onBackgroundFinished = { bgFinishedCount.incrementAndGet() },
            )

            TurnActionBridge.isAppInForeground = false
            assertTrue(
                NotificationQuickReply.dispatchFromViewModel(
                    env,
                    QuickReplyBroadcast("sess-B", "first", 200_902, onDispatchSettled = { settled1.countDown() }),
                ),
            )
            assertTrue(
                NotificationQuickReply.dispatchFromViewModel(
                    env,
                    QuickReplyBroadcast("sess-C", "second", 200_903, onDispatchSettled = { settled2.countDown() }),
                ),
            )
            assertTrue(started1.await(3, TimeUnit.SECONDS))
            assertTrue(started2.await(3, TimeUnit.SECONDS))
            assertTrue(NotificationQuickReply.hasActiveBackgroundReplies())
            assertTrue("Background reply must promote RedstartTurnService", RedstartTurnService.isActive())

            // ViewModel foreground/background idle checks must NOT kill RedstartTurnService while bg replies run.
            val vm = RedstartViewModel(context as Application)
            vm.onAppForegrounded()
            assertTrue("onAppForegrounded() must keep RedstartTurnService alive during active bg reply", RedstartTurnService.isActive())

            // Completing reply 1 must NOT reset count or trigger onBackgroundFinished while reply 2 is active.
            gate1.complete(Unit)
            assertTrue(settled1.await(3, TimeUnit.SECONDS))
            assertTrue("hasActiveBackgroundReplies must stay true while second reply is active", NotificationQuickReply.hasActiveBackgroundReplies())
            assertEquals("onBackgroundFinished must not fire until all bg replies finish", 0, bgFinishedCount.get())

            // Completing reply 2 drops count to 0 and fires onBackgroundFinished once.
            gate2.complete(Unit)
            assertTrue(settled2.await(3, TimeUnit.SECONDS))
            assertFalse(NotificationQuickReply.hasActiveBackgroundReplies())
            assertEquals(1, bgFinishedCount.get())
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun activeDownloadChipKeepsCancelButtonVisibleAndClickableInNarrow150dpContainer() {
        val cancelled = AtomicInteger(-999)
        composeRule.setContent {
            MaterialTheme {
                Box(modifier = Modifier.width(150.dp)) {
                    ActiveDownloadStatusChip(
                        downloads = listOf(
                            ActiveDownloadUi(
                                id = 42,
                                fileName = "very-long-release-universal-signed.apk",
                                bytesRead = 420_000L,
                                totalBytes = 1_000_000L,
                                percent = 42,
                            ),
                        ),
                        onCancel = { cancelled.set(it ?: -1) },
                    )
                }
            }
        }

        val cancelNode = composeRule.onNodeWithContentDescription("Cancel download")
        cancelNode.assertIsDisplayed()
        val bounds = cancelNode.getUnclippedBoundsInRoot()
        assertTrue(
            "Cancel button right edge (${bounds.right}) must fit within 150.dp container",
            bounds.right <= 150.dp + 1.dp,
        )
        assertTrue(
            "Cancel button width (${bounds.right - bounds.left}) must be at least 28.dp",
            (bounds.right - bounds.left) >= 27.5.dp,
        )
        cancelNode.performClick()
        assertEquals(42, cancelled.get())
    }
}
