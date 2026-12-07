package cc.westness.redstart

import android.Manifest
import android.app.Application
import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.os.Bundle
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
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class StatusBarLiveUpdatesTest {
    @get:Rule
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
    fun ongoingChannelsUseSilentImportanceDefaultAndRemoveLegacyIds() {
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        RedstartNotifications.ensureChannels(context)
        WorkspaceDownloadService.ensureDownloadChannel(context)

        val turnCh = nm.getNotificationChannel(RedstartNotifications.CHANNEL_ACTIVE_TURN)
        assertNotNull(turnCh)
        assertEquals(NotificationManager.IMPORTANCE_DEFAULT, turnCh.importance)
        assertNull(turnCh.sound)
        assertFalse(turnCh.shouldVibrate())
        assertFalse(turnCh.canShowBadge())

        val dlCh = nm.getNotificationChannel(WorkspaceDownloadService.CHANNEL_DOWNLOADS)
        assertNotNull(dlCh)
        assertEquals(NotificationManager.IMPORTANCE_DEFAULT, dlCh.importance)
        assertNull(dlCh.sound)
        assertFalse(dlCh.shouldVibrate())
        assertFalse(dlCh.canShowBadge())
    }

    @Test
    fun liveChipFormattersKeepTextConciseAndStateAware() {
        assertEquals("Think", NotificationLiveUpdates.formatTurnChipText("Thinking…"))
        assertEquals("Tool", NotificationLiveUpdates.formatTurnChipText("Running cargo test…"))
        assertEquals("Reply", NotificationLiveUpdates.formatTurnChipText("Responding…"))
        assertEquals("Input", NotificationLiveUpdates.formatTurnChipText("Waiting for approval…"))
        assertEquals("Steer", NotificationLiveUpdates.formatTurnChipText("Steering…"))
        assertEquals("Live", NotificationLiveUpdates.formatTurnChipText("Working…"))

        assertEquals(RedstartStatusBarState.AWAITING_INPUT, NotificationLiveUpdates.resolveOngoingTurnIconState("Waiting for input…"))
        assertEquals(RedstartStatusBarState.ACTIVE_TURN, NotificationLiveUpdates.resolveOngoingTurnIconState("Thinking…"))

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
        assertEquals(R.drawable.ic_stat_redstart_turn, n.smallIcon.resId)
        assertEquals(Notification.VISIBILITY_PRIVATE, n.visibility)
        assertTrue((n.flags and Notification.FLAG_ONGOING_EVENT) != 0)
        assertEquals(1, n.actions?.size)
        assertEquals("Stop", n.actions?.first()?.title)

        val waiting = RedstartNotifications.buildOngoingTurnNotification(
            context = context,
            sessionTitle = "Fix parser",
            statusText = "Waiting for approval…",
            showStopAction = true,
        )
        assertEquals(R.drawable.ic_stat_attention, waiting.smallIcon.resId)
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
}
