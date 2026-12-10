package cc.westness.redstart

import android.Manifest
import android.app.Application
import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.Looper
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.core.app.RemoteInput
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.RedstartEvent
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.flow.MutableStateFlow

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class StatusBarLiveUpdatesTest {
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
    }

    @Test
    fun distinctMonochromeStatusBarIconsMappedPerState() {
        val turn = NotificationLiveUpdates.statusBarIconRes(RedstartStatusBarState.ACTIVE_TURN)
        val download = NotificationLiveUpdates.statusBarIconRes(RedstartStatusBarState.ACTIVE_DOWNLOAD)
        val done = NotificationLiveUpdates.statusBarIconRes(RedstartStatusBarState.DOWNLOAD_DONE)
        val attention = NotificationLiveUpdates.statusBarIconRes(RedstartStatusBarState.AWAITING_INPUT)
        val pty = NotificationLiveUpdates.statusBarIconRes(RedstartStatusBarState.BACKGROUND_PTY)

        val unique = setOf(turn, download, done, attention, pty)
        assertEquals(5, unique.size)
        unique.forEach { res ->
            assertNotEquals("Must never use launcher mipmap", R.mipmap.ic_launcher, res)
        }
    }

    @Test
    fun ongoingChannelsUseLowImportanceForGenericTurnsAndDefaultForAttentionAndDownloads() {
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        nm.createNotificationChannel(
            android.app.NotificationChannel("redstart_active_turn", "Legacy v1", NotificationManager.IMPORTANCE_LOW),
        )
        nm.createNotificationChannel(
            android.app.NotificationChannel("redstart_active_turn_v2", "Legacy v2", NotificationManager.IMPORTANCE_DEFAULT),
        )
        nm.createNotificationChannel(
            android.app.NotificationChannel("redstart_downloads", "Legacy dl", NotificationManager.IMPORTANCE_LOW),
        )
        RedstartNotifications.ensureChannels(context)
        WorkspaceDownloadService.ensureDownloadChannel(context)

        assertNull(nm.getNotificationChannel("redstart_active_turn"))
        assertNull(nm.getNotificationChannel("redstart_active_turn_v2"))
        assertNull(nm.getNotificationChannel("redstart_downloads"))

        val turnCh = nm.getNotificationChannel(RedstartNotifications.CHANNEL_ACTIVE_TURN)
        assertNotNull(turnCh)
        assertEquals(NotificationManager.IMPORTANCE_LOW, turnCh.importance)
        assertNull(turnCh.sound)
        assertFalse(turnCh.shouldVibrate())
        assertFalse(turnCh.canShowBadge())

        val attentionCh = nm.getNotificationChannel(RedstartNotifications.CHANNEL_ACTIVE_TURN_ATTENTION)
        assertNotNull(attentionCh)
        assertEquals(NotificationManager.IMPORTANCE_DEFAULT, attentionCh.importance)
        assertNull(attentionCh.sound)
        assertFalse(attentionCh.shouldVibrate())
        assertFalse(attentionCh.canShowBadge())

        val dlCh = nm.getNotificationChannel(WorkspaceDownloadService.CHANNEL_DOWNLOADS)
        assertNotNull(dlCh)
        assertEquals(NotificationManager.IMPORTANCE_DEFAULT, dlCh.importance)
        assertNull(dlCh.sound)
        assertFalse(dlCh.shouldVibrate())
        assertFalse(dlCh.canShowBadge())

        val alertsCh = nm.getNotificationChannel(RedstartNotifications.CHANNEL_ALERTS)
        assertNotNull(alertsCh)
        assertEquals(NotificationManager.IMPORTANCE_HIGH, alertsCh.importance)
        assertTrue(alertsCh.canShowBadge())
    }

    @Test
    fun liveChipFormattersKeepTextConciseAndStateAware() {
        assertEquals("Think", NotificationLiveUpdates.formatTurnChipText("Thinking…"))
        assertEquals("Tool", NotificationLiveUpdates.formatTurnChipText("Running cargo test…"))
        assertEquals("Tool", NotificationLiveUpdates.formatTurnChipText("Running wait_for_db…"))
        assertEquals("Reply", NotificationLiveUpdates.formatTurnChipText("Responding…"))
        assertEquals("Input", NotificationLiveUpdates.formatTurnChipText("Waiting for approval…"))
        assertEquals("Input", NotificationLiveUpdates.formatTurnChipText("Waiting for elicitation…"))
        assertEquals("Steer", NotificationLiveUpdates.formatTurnChipText("Steering…"))
        assertEquals("Live", NotificationLiveUpdates.formatTurnChipText("Working…"))

        assertEquals(RedstartStatusBarState.AWAITING_INPUT, NotificationLiveUpdates.resolveOngoingTurnIconState("Waiting for input…"))
        assertEquals(RedstartStatusBarState.AWAITING_INPUT, NotificationLiveUpdates.resolveOngoingTurnIconState("Needs elicitation…"))
        assertEquals(RedstartStatusBarState.ACTIVE_TURN, NotificationLiveUpdates.resolveOngoingTurnIconState("Thinking…"))
        assertEquals(RedstartStatusBarState.ACTIVE_TURN, NotificationLiveUpdates.resolveOngoingTurnIconState("Responding…"))
        assertEquals(RedstartStatusBarState.ACTIVE_TURN, NotificationLiveUpdates.resolveOngoingTurnIconState("Running wait_for_input.sh…"))

        val pendingElicitation = TimelineItem.Elicitation("el-1", "\"r1\"", "form", "Pick one", resolvedLabel = null)
        val resolvedElicitation = pendingElicitation.copy(resolvedLabel = "Submitted")
        assertEquals(
            "Waiting for input…",
            NotificationLiveUpdates.resolveTurnStatusAfterInteractiveChange(listOf(pendingElicitation), "Working…"),
        )
        assertEquals(
            "Working…",
            NotificationLiveUpdates.resolveTurnStatusAfterInteractiveChange(listOf(resolvedElicitation), "Waiting for input…"),
        )
        assertEquals(
            "Responding…",
            NotificationLiveUpdates.resolveTurnStatusAfterInteractiveChange(listOf(resolvedElicitation), "Responding…"),
        )

        assertEquals("42%", NotificationLiveUpdates.formatDownloadChipText(42))
        assertEquals("100%", NotificationLiveUpdates.formatDownloadChipText(140))
        assertEquals("DL…", NotificationLiveUpdates.formatDownloadChipText(null))
    }

    @Test
    fun ongoingTurnNotificationUsesVectorIconAndPrivateVisibility() {
        val n = RedstartNotifications.buildOngoingTurnNotification(
            context = context,
            sessionTitle = "Fix parser",
            statusText = "Thinking…",
            showStopAction = true,
        )
        assertEquals(RedstartNotifications.CHANNEL_ACTIVE_TURN, n.channelId)
        assertEquals(R.drawable.ic_stat_redstart_turn, n.smallIcon.resId)
        assertEquals(Notification.VISIBILITY_PRIVATE, n.visibility)
        assertTrue((n.flags and Notification.FLAG_ONGOING_EVENT) != 0)
        assertFalse(n.extras.getBoolean(NotificationLiveUpdates.EXTRA_REQUEST_PROMOTED_ONGOING, false))
        assertEquals(1, n.actions?.size)
        assertEquals("Stop", n.actions?.first()?.title)

        val replying = RedstartNotifications.buildOngoingTurnNotification(
            context = context,
            sessionTitle = "Fix parser",
            statusText = "Responding…",
            showStopAction = true,
        )
        assertEquals(RedstartNotifications.CHANNEL_ACTIVE_TURN, replying.channelId)
        assertEquals(R.drawable.ic_stat_redstart_turn, replying.smallIcon.resId)
        assertFalse(replying.extras.getBoolean(NotificationLiveUpdates.EXTRA_REQUEST_PROMOTED_ONGOING, false))

        val waiting = RedstartNotifications.buildOngoingTurnNotification(
            context = context,
            sessionTitle = "Fix parser",
            statusText = "Waiting for approval…",
            showStopAction = true,
        )
        assertEquals(RedstartNotifications.CHANNEL_ACTIVE_TURN_ATTENTION, waiting.channelId)
        assertEquals(R.drawable.ic_stat_attention, waiting.smallIcon.resId)
        assertEquals(RedstartNotifications.CHANNEL_ACTIVE_TURN_ATTENTION, waiting.publicVersion.channelId)
    }

    @Test
    fun completedAndAwaitingNotificationsAttachRemoteInputQuickReplyAndMonochromeIcons() {
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val shadowNm = shadowOf(nm)

        RedstartNotifications.notifyTurnCompleted(
            context = context,
            sessionTitle = "Refactor auth",
            replyPreview = "All tests pass.",
            sessionId = "sess-1",
            isActiveSession = false,
        )
        val completed = shadowNm.getNotification(RedstartNotifications.waitingNotificationId("sess-1"))
        assertNotNull(completed)
        assertEquals(R.drawable.ic_stat_redstart_turn, completed.smallIcon.resId)
        val replyAction = completed.actions?.firstOrNull { !it.remoteInputs.isNullOrEmpty() }
        assertNotNull("Expected RemoteInput quick-reply action on completed turn notification", replyAction)
        assertEquals(NotificationQuickReply.KEY_QUICK_REPLY_TEXT, replyAction!!.remoteInputs!!.first().resultKey)

        RedstartNotifications.notifyAwaitingResponse(
            context = context,
            sessionId = "sess-2",
            sessionTitle = "Deploy check",
            messagePreview = "Which target should I deploy?",
            isQuestion = true,
            isActiveSession = false,
        )
        val awaiting = shadowNm.getNotification(RedstartNotifications.waitingNotificationId("sess-2"))
        assertNotNull(awaiting)
        assertEquals(R.drawable.ic_stat_attention, awaiting.smallIcon.resId)
        val answerAction = awaiting.actions?.firstOrNull { !it.remoteInputs.isNullOrEmpty() }
        assertNotNull("Expected RemoteInput quick-reply action on awaiting question notification", answerAction)
        assertEquals("Answer", answerAction!!.title)
    }

    @Test
    fun quickReplySanitizesControlCharsAndRejectsUntrustedBroadcasts() {
        assertEquals("Ship it!\nNow", NotificationQuickReply.sanitizeReplyText("  Ship\u202E it!\u0007\nNow  "))
        assertNull(NotificationQuickReply.sanitizeReplyText("   \u200E\u0000  "))

        val received = mutableListOf<Pair<String, String>>()
        TurnActionBridge.registerHandlers(
            owner = this,
            onCancelTurn = {},
            onPermissionDecision = { _, _ -> },
            onQuickReply = { sid, text ->
                received += sid to text
                true
            },
        )

        val forged = Intent(context, NotificationActionReceiver::class.java).apply {
            action = NotificationQuickReply.ACTION_QUICK_REPLY
            putExtra(RedstartNotifications.EXTRA_SESSION_ID, "sess-1")
            IntentSecurityHelper.stampInternalIntent(context, this)
        }
        val remoteInput = RemoteInput.Builder(NotificationQuickReply.KEY_QUICK_REPLY_TEXT).build()
        RemoteInput.addResultsToIntent(
            arrayOf(remoteInput),
            forged,
            Bundle().apply { putCharSequence(NotificationQuickReply.KEY_QUICK_REPLY_TEXT, "evil") },
        )
        NotificationActionReceiver().onReceive(context, forged)
        assertTrue("Untrusted quick-reply broadcast without signed data URI must be ignored", received.isEmpty())

        val valid = NotificationQuickReply.buildQuickReplyIntent(context, 200_099, "sess-1")
        RemoteInput.addResultsToIntent(
            arrayOf(remoteInput),
            valid,
            Bundle().apply { putCharSequence(NotificationQuickReply.KEY_QUICK_REPLY_TEXT, "Run cargo test") },
        )
        NotificationActionReceiver().onReceive(context, valid)
        assertEquals(listOf("sess-1" to "Run cargo test"), received)
    }

    @Test
    fun activeDownloadSummaryAndComposeChipCancelWorkEndToEnd() {
        assertNull(summarizeActiveDownloads(emptyList()))

        val single = summarizeActiveDownloads(
            listOf(ActiveDownloadUi(id = 7, fileName = "app-debug.apk", bytesRead = 420L, totalBytes = 1000L, percent = 42)),
        )!!
        assertEquals("app-debug.apk · 42%", single.label)
        assertEquals(7, single.singleDownloadId)

        val multi = summarizeActiveDownloads(
            listOf(
                ActiveDownloadUi(id = 7, fileName = "a.apk", bytesRead = 500L, totalBytes = 1000L, percent = 50),
                ActiveDownloadUi(id = 8, fileName = "b.zip", bytesRead = 500L, totalBytes = 1000L, percent = 50),
            ),
        )!!
        assertEquals("2 downloads · 50%", multi.label)
        assertNull(multi.singleDownloadId)

        var cancelledId: Int? = -999
        composeRule.setContent {
            MaterialTheme {
                ActiveDownloadStatusChip(
                    downloads = listOf(
                        ActiveDownloadUi(id = 7, fileName = "app-debug.apk", bytesRead = 420L, totalBytes = 1000L, percent = 42),
                    ),
                    onCancel = { cancelledId = it },
                )
            }
        }
        composeRule.onNodeWithText("app-debug.apk · 42%").assertIsDisplayed()
        composeRule.onNodeWithContentDescription("Cancel download").performClick()
        assertEquals(7, cancelledId)
    }

    @Test
    fun pendingInteractiveTurnStatusAndToolActivityPreserveAttentionUntilResolved() {
        val pendingPerm = TimelineItem.Permission("p-1", 1uL, "Run deploy?", emptyList(), resolvedLabel = null)
        val pendingQuestion = TimelineItem.Tool("t-q1", "q1", "ask_user_question", "other", "in_progress")
        val doneQuestion = pendingQuestion.copy(status = "completed")

        assertEquals(
            "Waiting for approval…",
            NotificationLiveUpdates.resolveTurnStatusAfterInteractiveChange(listOf(pendingPerm), "Responding…"),
        )
        assertEquals(
            "Waiting for your answer…",
            NotificationLiveUpdates.resolveTurnStatusAfterInteractiveChange(listOf(pendingQuestion), "Running read_file…"),
        )
        assertEquals(
            "Working…",
            NotificationLiveUpdates.resolveTurnStatusAfterInteractiveChange(listOf(doneQuestion), "Waiting for your answer…"),
        )
        val userReply = TimelineItem.Chat(id = "u-1", sender = "You", body = "Deploy to staging")
        assertNull(NotificationLiveUpdates.pendingInteractiveTurnStatus(listOf(pendingQuestion, userReply)))
        assertEquals(
            "Responding…",
            NotificationLiveUpdates.resolveTurnStatusAfterInteractiveChange(listOf(pendingQuestion, userReply), "Responding…"),
        )
        assertEquals(
            "Waiting for approval…",
            NotificationLiveUpdates.pendingInteractiveTurnStatus(listOf(pendingPerm, userReply)),
        )
        val followUpQuestion = TimelineItem.Tool("t-q2", "q2", "ask_user_question", "other", "in_progress")
        assertEquals(
            "Waiting for your answer…",
            NotificationLiveUpdates.pendingInteractiveTurnStatus(listOf(pendingQuestion, userReply, followUpQuestion)),
        )
        assertEquals(
            "Waiting for your answer…",
            NotificationLiveUpdates.resolveToolTurnActivity(null, null, "ask_user_question", "in_progress"),
        )
        assertEquals(
            "Working…",
            NotificationLiveUpdates.resolveToolTurnActivity("ask_user_question", "in_progress", "", "completed"),
        )
        assertEquals(
            "Running read_file…",
            NotificationLiveUpdates.resolveToolTurnActivity(null, null, "read_file", "in_progress"),
        )
    }

    @Test
    fun turnServiceUpdateIfRunningPreservesTransitionsDuringAsyncStartupWindow() {
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val shadowNm = shadowOf(nm)
        RedstartNotifications.ensureChannels(context)
        TurnActionBridge.isAppInForeground = true
        val controller1 = Robolectric.buildService(RedstartTurnService::class.java)
        try {
            assertTrue(RedstartTurnService.startOrUpdate(context, "Repo", "Thinking…", showStopAction = true))
            // Attention arrives before onCreate()/onStartCommand() runs on Main.
            assertTrue(RedstartTurnService.updateIfRunning(context, "Repo", "Waiting for approval…"))
            val svc = controller1.create().get()
            val staleIntent = Intent(context, RedstartTurnService::class.java).apply {
                putExtra("extra_title", "Repo")
                putExtra("extra_status", "Thinking…")
                putExtra("extra_show_stop", true)
            }
            svc.onStartCommand(staleIntent, 0, 1)
            shadowOf(Looper.getMainLooper()).idle()
            val promoted = shadowOf(svc).lastForegroundNotification
            assertNotNull(promoted)
            assertEquals(RedstartNotifications.CHANNEL_ACTIVE_TURN_ATTENTION, promoted.channelId)
            assertEquals("Waiting for approval…", promoted.extras.getString(Notification.EXTRA_TEXT))
        } finally {
            RedstartTurnService.stop(context)
            shadowOf(Looper.getMainLooper()).idle()
            runCatching { controller1.destroy() }
        }

        // Reverse race: started with attention, then resolved before onStartCommand delivers stale intent.
        val controller2 = Robolectric.buildService(RedstartTurnService::class.java)
        try {
            assertTrue(RedstartTurnService.startOrUpdate(context, "Repo", "Waiting for input…", showStopAction = true))
            assertTrue(RedstartTurnService.updateIfRunning(context, "Repo", "Working…"))
            val svc2 = controller2.create().get()
            val staleAttentionIntent = Intent(context, RedstartTurnService::class.java).apply {
                putExtra("extra_title", "Repo")
                putExtra("extra_status", "Waiting for input…")
                putExtra("extra_show_stop", true)
            }
            svc2.onStartCommand(staleAttentionIntent, 0, 1)
            shadowOf(Looper.getMainLooper()).idle()
            val promoted2 = shadowOf(svc2).lastForegroundNotification
            assertNotNull(promoted2)
            assertEquals(RedstartNotifications.CHANNEL_ACTIVE_TURN, promoted2.channelId)
            assertEquals("Working…", promoted2.extras.getString(Notification.EXTRA_TEXT))

            RedstartTurnService.stop(context)
            shadowOf(Looper.getMainLooper()).idle()
            assertFalse(RedstartTurnService.updateIfRunning(context, "Repo", "Late update…"))
            assertNull(shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID))
        } finally {
            RedstartTurnService.stop(context)
            shadowOf(Looper.getMainLooper()).idle()
            runCatching { controller2.destroy() }
        }
    }

    @Test
    fun turnServiceUpdateIfRunningDeduplicatesUnchangedStateAndPreservesRoundTrips() {
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val shadowNm = shadowOf(nm)
        RedstartNotifications.ensureChannels(context)
        TurnActionBridge.isAppInForeground = true
        val controller = Robolectric.buildService(RedstartTurnService::class.java)
        try {
            assertTrue(RedstartTurnService.startOrUpdate(context, "Repo", "Thinking…", showStopAction = true))
            val svc = controller.create().get()
            svc.onStartCommand(Intent(context, RedstartTurnService::class.java), 0, 1)
            shadowOf(Looper.getMainLooper()).idle()

            assertTrue(RedstartTurnService.updateIfRunning(context, "Repo", "Waiting for approval…"))
            shadowOf(Looper.getMainLooper()).idle()
            val firstAttention = shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID)
            assertEquals(RedstartNotifications.CHANNEL_ACTIVE_TURN_ATTENTION, firstAttention?.channelId)

            // Identical state is deduplicated under stateLock (no redundant notify).
            assertTrue(RedstartTurnService.updateIfRunning(context, "Repo", "Waiting for approval…"))
            shadowOf(Looper.getMainLooper()).idle()
            assertTrue(firstAttention === shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID))

            // Round-trip demotion -> re-promotion always updates (no stale cache drop).
            assertTrue(RedstartTurnService.updateIfRunning(context, "Repo", "Working…"))
            shadowOf(Looper.getMainLooper()).idle()
            assertEquals(
                RedstartNotifications.CHANNEL_ACTIVE_TURN,
                shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID)?.channelId,
            )
            assertTrue(RedstartTurnService.updateIfRunning(context, "Repo", "Waiting for approval…"))
            shadowOf(Looper.getMainLooper()).idle()
            assertEquals(
                RedstartNotifications.CHANNEL_ACTIVE_TURN_ATTENTION,
                shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID)?.channelId,
            )
        } finally {
            RedstartTurnService.stop(context)
            shadowOf(Looper.getMainLooper()).idle()
            runCatching { controller.destroy() }
        }
    }

    @Test
    @Suppress("UNCHECKED_CAST")
    fun viewModelStreamingAndPauseDoNotDemotePendingQuestionOrPermissionAttention() {
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val shadowNm = shadowOf(nm)
        RedstartNotifications.ensureChannels(context)
        TurnActionBridge.isAppInForeground = true
        val controller = Robolectric.buildService(RedstartTurnService::class.java)
        val vm = RedstartViewModel(context as Application)
        try {
            val stateField = RedstartViewModel::class.java.getDeclaredField("_state").apply { isAccessible = true }
            val stateFlow = stateField.get(vm) as MutableStateFlow<RedstartUiState>
            val epochField = RedstartViewModel::class.java.getDeclaredField("connectionEpoch").apply { isAccessible = true }
            val epoch = (epochField.get(vm) as AtomicLong).get()
            val handleEvent = RedstartViewModel::class.java.getDeclaredMethod(
                "handleEvent",
                Long::class.javaPrimitiveType,
                RedstartEvent::class.java,
            ).apply { isAccessible = true }

            stateFlow.value = RedstartUiState(
                sessionId = "sess-1",
                isConnected = true,
                isGenerating = true,
                activityLabel = "Thinking…",
            )
            assertTrue(RedstartTurnService.startOrUpdate(context, "Repo", "Thinking…", showStopAction = true))
            val svc = controller.create().get()
            svc.onStartCommand(Intent(context, RedstartTurnService::class.java), 0, 1)
            shadowOf(Looper.getMainLooper()).idle()

            // 1. Question tool starts -> activityLabel & ongoing notification move to ATTENTION.
            handleEvent.invoke(
                vm,
                epoch,
                RedstartEvent.ToolCall("sess-1", "q-1", "ask_user_question", "other", "in_progress", null),
            )
            shadowOf(Looper.getMainLooper()).idle()
            assertEquals("Waiting for your answer…", vm.state.value.activityLabel)
            assertEquals(
                RedstartNotifications.CHANNEL_ACTIVE_TURN_ATTENTION,
                shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID)?.channelId,
            )

            // 2. Concurrent TextDelta, parallel non-question ToolCall, and onAppPausing must NOT demote.
            handleEvent.invoke(vm, epoch, RedstartEvent.TextDelta("sess-1", "Picking option…"))
            handleEvent.invoke(vm, epoch, RedstartEvent.ToolCall("sess-1", "t-2", "read_file", "read", "in_progress", null))
            vm.onAppPausing()
            shadowOf(Looper.getMainLooper()).idle()
            assertEquals("Waiting for your answer…", vm.state.value.activityLabel)
            assertEquals(
                RedstartNotifications.CHANNEL_ACTIVE_TURN_ATTENTION,
                shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID)?.channelId,
            )

            // 3. Question tool completes (even with blank title) -> reverts to LOW importance.
            handleEvent.invoke(vm, epoch, RedstartEvent.ToolCall("sess-1", "q-1", "", null, "completed", null))
            shadowOf(Looper.getMainLooper()).idle()
            assertEquals("Working…", vm.state.value.activityLabel)
            assertEquals(
                RedstartNotifications.CHANNEL_ACTIVE_TURN,
                shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID)?.channelId,
            )

            // 4. PermissionRequest + concurrent TextDelta keeps ATTENTION channel.
            handleEvent.invoke(
                vm,
                epoch,
                RedstartEvent.PermissionRequest(
                    requestId = 42uL,
                    sessionId = "sess-1",
                    title = "Run cargo test?",
                    options = listOf(PermissionOption("allow", "Allow", "allow_once")),
                    questions = emptyList(),
                ),
            )
            handleEvent.invoke(vm, epoch, RedstartEvent.TextDelta("sess-1", "Still explaining…"))
            shadowOf(Looper.getMainLooper()).idle()
            assertEquals("Waiting for approval…", vm.state.value.activityLabel)
            assertEquals(
                RedstartNotifications.CHANNEL_ACTIVE_TURN_ATTENTION,
                shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID)?.channelId,
            )
        } finally {
            RedstartTurnService.stop(context)
            shadowOf(Looper.getMainLooper()).idle()
            runCatching { controller.destroy() }
            RedstartViewModel::class.java.getDeclaredMethod("onCleared").apply { isAccessible = true }.invoke(vm)
        }
    }

    @Test
    @Suppress("UNCHECKED_CAST")
    fun answeredQuestionToolDoesNotKeepSubsequentTurnsInAttentionState() {
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val shadowNm = shadowOf(nm)
        RedstartNotifications.ensureChannels(context)
        TurnActionBridge.isAppInForeground = true
        val controller = Robolectric.buildService(RedstartTurnService::class.java)
        val vm = RedstartViewModel(context as Application)
        try {
            val stateField = RedstartViewModel::class.java.getDeclaredField("_state").apply { isAccessible = true }
            val stateFlow = stateField.get(vm) as MutableStateFlow<RedstartUiState>
            val epochField = RedstartViewModel::class.java.getDeclaredField("connectionEpoch").apply { isAccessible = true }
            val epoch = (epochField.get(vm) as AtomicLong).get()
            val handleEvent = RedstartViewModel::class.java.getDeclaredMethod(
                "handleEvent",
                Long::class.javaPrimitiveType,
                RedstartEvent::class.java,
            ).apply { isAccessible = true }

            // Turn 1 left an in_progress question tool; user answered in Turn 2 with a follow-up prompt.
            stateFlow.value = RedstartUiState(
                sessionId = "sess-1",
                isConnected = true,
                isGenerating = true,
                activityLabel = "Thinking…",
                items = listOf(
                    TimelineItem.Tool("t-q1", "q-1", "ask_user_question", "other", "in_progress"),
                    TimelineItem.Chat(id = "u-1", sender = "You", body = "Option A"),
                ),
            )
            assertTrue(RedstartTurnService.startOrUpdate(context, "Repo", "Thinking…", showStopAction = true))
            val svc = controller.create().get()
            svc.onStartCommand(Intent(context, RedstartTurnService::class.java), 0, 1)
            shadowOf(Looper.getMainLooper()).idle()

            handleEvent.invoke(vm, epoch, RedstartEvent.TextDelta("sess-1", "Got it, applying Option A."))
            handleEvent.invoke(vm, epoch, RedstartEvent.ToolCall("sess-1", "t-2", "read_file", "read", "in_progress", null))
            vm.onAppPausing()
            shadowOf(Looper.getMainLooper()).idle()
            assertEquals("Running read_file…", vm.state.value.activityLabel)
            assertEquals(
                RedstartNotifications.CHANNEL_ACTIVE_TURN,
                shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID)?.channelId,
            )

            // Even a late in_progress update for the historical Turn-1 question tool must not re-promote.
            handleEvent.invoke(vm, epoch, RedstartEvent.ToolCall("sess-1", "q-1", "ask_user_question", "other", "in_progress", null))
            shadowOf(Looper.getMainLooper()).idle()
            assertEquals("Working…", vm.state.value.activityLabel)
            assertEquals(
                RedstartNotifications.CHANNEL_ACTIVE_TURN,
                shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID)?.channelId,
            )
        } finally {
            RedstartTurnService.stop(context)
            shadowOf(Looper.getMainLooper()).idle()
            runCatching { controller.destroy() }
            RedstartViewModel::class.java.getDeclaredMethod("onCleared").apply { isAccessible = true }.invoke(vm)
        }
    }

    @Test
    @Suppress("UNCHECKED_CAST")
    fun permissionAndElicitationPromoteTurnServiceAfterMutateEvenFromIdleState() {
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val shadowNm = shadowOf(nm)
        RedstartNotifications.ensureChannels(context)
        TurnActionBridge.isAppInForeground = true
        val controller = Robolectric.buildService(RedstartTurnService::class.java)
        val vm = RedstartViewModel(context as Application)
        try {
            val stateField = RedstartViewModel::class.java.getDeclaredField("_state").apply { isAccessible = true }
            val stateFlow = stateField.get(vm) as MutableStateFlow<RedstartUiState>
            val epochField = RedstartViewModel::class.java.getDeclaredField("connectionEpoch").apply { isAccessible = true }
            val epoch = (epochField.get(vm) as AtomicLong).get()
            val handleEvent = RedstartViewModel::class.java.getDeclaredMethod(
                "handleEvent",
                Long::class.javaPrimitiveType,
                RedstartEvent::class.java,
            ).apply { isAccessible = true }

            // Service already running (e.g. background quick reply), while local UI state is not yet isGenerating.
            stateFlow.value = RedstartUiState(
                sessionId = "sess-1",
                isConnected = true,
                isGenerating = false,
                activityLabel = null,
            )
            assertTrue(RedstartTurnService.startOrUpdate(context, "Repo", "Thinking…", showStopAction = false))
            val svc = controller.create().get()
            svc.onStartCommand(Intent(context, RedstartTurnService::class.java), 0, 1)
            shadowOf(Looper.getMainLooper()).idle()

            handleEvent.invoke(
                vm,
                epoch,
                RedstartEvent.PermissionRequest(
                    requestId = 77uL,
                    sessionId = "sess-1",
                    title = "Run deploy script?",
                    options = listOf(PermissionOption("allow", "Allow", "allow_once")),
                    questions = emptyList(),
                ),
            )
            shadowOf(Looper.getMainLooper()).idle()
            assertTrue(vm.state.value.isGenerating)
            assertEquals(
                RedstartNotifications.CHANNEL_ACTIVE_TURN_ATTENTION,
                shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID)?.channelId,
            )
            assertEquals(
                "Waiting for approval…",
                shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID)?.extras?.getString(Notification.EXTRA_TEXT),
            )

            // Resolve permission and verify re-promotion via ElicitationRequest from idle state too.
            stateFlow.value = stateFlow.value.copy(isGenerating = false, items = emptyList())
            assertTrue(RedstartTurnService.updateIfRunning(context, "Repo", "Thinking…"))
            shadowOf(Looper.getMainLooper()).idle()
            assertEquals(
                RedstartNotifications.CHANNEL_ACTIVE_TURN,
                shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID)?.channelId,
            )

            handleEvent.invoke(
                vm,
                epoch,
                RedstartEvent.ElicitationRequest(
                    requestIdJson = "\"el-77\"",
                    sessionId = "sess-1",
                    mode = "form",
                    message = "Select region",
                    elicitationId = "e-77",
                    url = null,
                    fields = emptyList(),
                ),
            )
            vm.onAppPausing()
            shadowOf(Looper.getMainLooper()).idle()
            assertEquals(
                RedstartNotifications.CHANNEL_ACTIVE_TURN_ATTENTION,
                shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID)?.channelId,
            )
            assertEquals(
                "Waiting for input…",
                shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID)?.extras?.getString(Notification.EXTRA_TEXT),
            )
        } finally {
            RedstartTurnService.stop(context)
            shadowOf(Looper.getMainLooper()).idle()
            runCatching { controller.destroy() }
            RedstartViewModel::class.java.getDeclaredMethod("onCleared").apply { isAccessible = true }.invoke(vm)
        }
    }
}
