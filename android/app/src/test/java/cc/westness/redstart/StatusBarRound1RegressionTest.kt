package cc.westness.redstart

import android.Manifest
import android.app.Activity
import android.app.Application
import android.app.KeyguardManager
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.BadParcelableException
import android.os.Bundle
import androidx.core.app.RemoteInput
import androidx.test.core.app.ApplicationProvider
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CancellationException
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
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
class StatusBarRound1RegressionTest {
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
    fun quickReplyFillInIntentExtrasCannotHijackSessionAndBadParcelableDoesNotCrash() {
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

        val baseIntent = NotificationQuickReply.buildQuickReplyIntent(context, 200_123, "sess-A")
        assertNotNull("Expected non-null signed data URI", baseIntent.data)

        // Simulate NotificationListenerService calling PendingIntent.send(..., fillInIntent) trying to overwrite
        // session/notifId via extras AND trying to overwrite intent.data without FILL_IN_DATA.
        val attackerFillIn = Intent().apply {
            data = Uri.parse("redstart-internal://quick-reply?session=sess-B&notifId=1001&sig=forged")
            putExtra(RedstartNotifications.EXTRA_SESSION_ID, "sess-B")
            putExtra(NotificationQuickReply.EXTRA_NOTIFICATION_ID, 1001)
        }
        val remoteInput = RemoteInput.Builder(NotificationQuickReply.KEY_QUICK_REPLY_TEXT).build()
        RemoteInput.addResultsToIntent(
            arrayOf(remoteInput),
            attackerFillIn,
            Bundle().apply { putCharSequence(NotificationQuickReply.KEY_QUICK_REPLY_TEXT, "hello") },
        )
        baseIntent.fillIn(attackerFillIn, 0)

        NotificationActionReceiver().onReceive(context, baseIntent)
        assertEquals(listOf("sess-A" to "hello"), received)

        // Directly forged URI with tampered sessionId must be rejected by HMAC check.
        val tamperedUri = baseIntent.data!!.buildUpon()
            .clearQuery()
            .appendQueryParameter("session", "sess-B")
            .appendQueryParameter("notifId", "200123")
            .appendQueryParameter("sig", baseIntent.data!!.getQueryParameter("sig"))
            .build()
        val forgedIntent = Intent(context, NotificationActionReceiver::class.java).apply {
            action = NotificationQuickReply.ACTION_QUICK_REPLY
            data = tamperedUri
        }
        RemoteInput.addResultsToIntent(
            arrayOf(remoteInput),
            forgedIntent,
            Bundle().apply { putCharSequence(NotificationQuickReply.KEY_QUICK_REPLY_TEXT, "hijack") },
        )
        NotificationActionReceiver().onReceive(context, forgedIntent)
        assertEquals(1, received.size)

        // Poisoned Parcelable throwing BadParcelableException must not crash the Main thread.
        val poisoned = object : Intent(NotificationQuickReply.ACTION_QUICK_REPLY) {
            override fun getData(): Uri? {
                throw BadParcelableException("poisoned parcelable")
            }
        }
        NotificationActionReceiver().onReceive(context, poisoned)
        assertEquals(1, received.size)
    }

    @Test
    @Config(sdk = [29])
    fun api29LockscreenBlocksPermissionStopQuickReplyAndDownloadCancel() {
        val km = context.getSystemService(Context.KEYGUARD_SERVICE) as KeyguardManager
        shadowOf(km).setIsDeviceLocked(true)

        val cancelledTurn = AtomicBoolean(false)
        val permDecisions = AtomicInteger(0)
        val replies = mutableListOf<String>()
        TurnActionBridge.registerHandlers(
            owner = this,
            onCancelTurn = { cancelledTurn.set(true) },
            onPermissionDecision = { _, _ -> permDecisions.incrementAndGet() },
            onQuickReply = { _, text ->
                replies += text
                true
            },
        )

        val receiver = NotificationActionReceiver()
        receiver.onReceive(context, Intent(RedstartNotifications.ACTION_STOP_TURN))
        receiver.onReceive(
            context,
            Intent(RedstartNotifications.ACTION_PERMISSION_APPROVE).apply {
                putExtra(RedstartNotifications.EXTRA_REQUEST_ID, 42L)
                putExtra(RedstartNotifications.EXTRA_OPTION_ID, "allow")
            },
        )
        receiver.onReceive(
            context,
            Intent(RedstartNotifications.ACTION_PERMISSION_DENY).apply {
                putExtra(RedstartNotifications.EXTRA_REQUEST_ID, 42L)
            },
        )
        val replyIntent = NotificationQuickReply.buildQuickReplyIntent(context, 200_321, "sess-locked")
        val remoteInput = RemoteInput.Builder(NotificationQuickReply.KEY_QUICK_REPLY_TEXT).build()
        RemoteInput.addResultsToIntent(
            arrayOf(remoteInput),
            replyIntent,
            Bundle().apply { putCharSequence(NotificationQuickReply.KEY_QUICK_REPLY_TEXT, "bystander prompt") },
        )
        receiver.onReceive(context, replyIntent)

        assertFalse("ACTION_STOP_TURN must be blocked while locked on API 29", cancelledTurn.get())
        assertEquals("Permission actions must be blocked while locked on API 29", 0, permDecisions.get())
        assertTrue("Quick-Reply must be blocked while locked on API 29", replies.isEmpty())

        // Verify unlock-required notification does NOT preserve untrusted bystander text.
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val unlockNotif = shadowOf(nm).getNotification(200_321)
        assertNotNull("Expected unlock-required notification to clear RemoteInput spinner", unlockNotif)
        val openIntent = shadowOf(unlockNotif.contentIntent).savedIntent
        assertNull(
            "Untrusted lockscreen reply text must NOT be staged into draft",
            openIntent.getStringExtra(NotificationQuickReply.EXTRA_QUICK_REPLY_DRAFT),
        )

        // Verify download ACTION_CANCEL via notification PendingIntent is blocked while locked on API 29.
        val dlId = WorkspaceDownloadService.allocateId()
        val dlOutcome = AtomicReference<Result<DownloadedFileResult>?>(null)
        val req = DownloadTaskRequest(
            id = dlId,
            dedupKey = "/tmp\u0000locked.apk",
            fileName = "locked.apk",
            wsUrl = "ws://127.0.0.1:9123/ws",
            token = null,
            cwd = "/tmp",
            path = "locked.apk",
            onFinished = { dlOutcome.set(it) },
        )
        assertTrue(WorkspaceDownloadService.start(context, req))
        val controller = Robolectric.buildService(WorkspaceDownloadService::class.java).create()
        controller.get().onStartCommand(
            Intent(context, WorkspaceDownloadService::class.java).apply {
                action = "cc.westness.redstart.DOWNLOAD_CANCEL"
                putExtra("extra_download_id", dlId)
            },
            0,
            1,
        )
        assertNull("Download cancel via PendingIntent must be blocked while locked on API 29", dlOutcome.get())
        // Clean up pending request after unlocking
        shadowOf(km).setIsDeviceLocked(false)
        WorkspaceDownloadService.cancel(context, dlId)
        controller.destroy()
        assertTrue(dlOutcome.get()?.exceptionOrNull() is CancellationException)
    }

    @Test
    fun blankQuickReplyClearsNotificationSpinnerWithSilentRetry() {
        val settled = AtomicBoolean(false)
        val replyIntent = NotificationQuickReply.buildQuickReplyIntent(context, 200_444, "sess-empty")
        val remoteInput = RemoteInput.Builder(NotificationQuickReply.KEY_QUICK_REPLY_TEXT).build()
        RemoteInput.addResultsToIntent(
            arrayOf(remoteInput),
            replyIntent,
            Bundle().apply { putCharSequence(NotificationQuickReply.KEY_QUICK_REPLY_TEXT, "  \u202E\u0007  ") },
        )

        NotificationQuickReply.handleBroadcast(context, replyIntent) { settled.set(true) }
        assertTrue("Expected async settlement callback on blank reply", settled.get())

        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val updated = shadowOf(nm).getNotification(200_444)
        assertNotNull("Blank reply must update notification so SystemUI dismisses RemoteInput spinner", updated)
        val retryAction = updated.actions?.firstOrNull { !it.remoteInputs.isNullOrEmpty() }
        assertNotNull("Expected silent retry notification to keep Quick-Reply action", retryAction)
    }

    @Test
    fun reconnectFallbackPreservesReplyDraftAndDispatchIncomingIntentRestoresIt() {
        // Handler declines dispatch (offline or blocked elicitation) -> must preserve reply text on openIntent.
        TurnActionBridge.registerHandlers(
            owner = this,
            onCancelTurn = {},
            onPermissionDecision = { _, _ -> },
            onQuickReply = { _, _ -> false },
        )
        val replyIntent = NotificationQuickReply.buildQuickReplyIntent(context, 200_555, "sess-offline")
        val remoteInput = RemoteInput.Builder(NotificationQuickReply.KEY_QUICK_REPLY_TEXT).build()
        RemoteInput.addResultsToIntent(
            arrayOf(remoteInput),
            replyIntent,
            Bundle().apply { putCharSequence(NotificationQuickReply.KEY_QUICK_REPLY_TEXT, "Please run cargo test") },
        )
        NotificationActionReceiver().onReceive(context, replyIntent)

        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val fallback = shadowOf(nm).getNotification(200_555)
        assertNotNull("Expected reconnect fallback notification", fallback)
        val openIntent = shadowOf(fallback.contentIntent).savedIntent
        assertEquals("sess-offline", openIntent.getStringExtra(RedstartNotifications.EXTRA_SESSION_ID))
        assertEquals("Please run cargo test", openIntent.getStringExtra(NotificationQuickReply.EXTRA_QUICK_REPLY_DRAFT))
        assertTrue(IntentSecurityHelper.hasValidInternalNonce(context, openIntent))

        // Verify IntentSecurityHelper.dispatchIncomingIntent stages the preserved reply draft in the ViewModel.
        val activity = Robolectric.buildActivity(Activity::class.java).create().get()
        val vm = RedstartViewModel(activity.application)
        IntentSecurityHelper.dispatchIncomingIntent(activity, openIntent, vm)
        assertEquals("Please run cargo test", vm.state.value.composerDraft)

        // Verify stageFallbackDraft preserves active session's unsent draft when staging for another session.
        val drafts = mutableMapOf<String, SessionDraft>()
        val stateFlow = kotlinx.coroutines.flow.MutableStateFlow(
            RedstartUiState(sessionId = "sess-A", composerDraft = "Unsent draft A", isConnected = false),
        )
        NotificationQuickReply.stageFallbackDraft(
            draftsBySession = drafts,
            state = stateFlow,
            sessionId = "sess-B",
            rawDraft = "Reply for B",
        )
        assertEquals("Unsent draft A", stateFlow.value.composerDraft)
        assertEquals("sess-A", stateFlow.value.sessionId)
        assertEquals("Reply for B", drafts["sess-B"]?.text)
    }

    @Test
    fun quickReplyDraftPreservationReducersKeepUnsentComposerDraftAndAttachments() {
        val img = PendingImageAttachment("img-1", "image/png", "AAAA", byteArrayOf(1, 2, 3), "shot.png")
        val res = PromptResourceAttachment("file:///tmp/a.kt", "a.kt", "text/plain", "fun main() {}")
        val before = RedstartUiState(
            sessionId = "sess-1",
            composerDraft = "Half-written prompt",
            pendingImages = listOf(img),
            pendingResources = listOf(res),
        )

        val afterOptimistic = SessionLifecycleReducers.applyOptimisticPromptTurn(
            current = before,
            label = "Thinking…",
            msgId = "u-1",
            displayBody = "Quick reply text",
            imageCount = 0,
            clearComposerDraft = false,
        )
        assertEquals("Half-written prompt", afterOptimistic.composerDraft)
        assertEquals(listOf(img), afterOptimistic.pendingImages)
        assertEquals(listOf(res), afterOptimistic.pendingResources)
        assertTrue(afterOptimistic.isGenerating)

        val queuedItem = QueuedFollowUp(id = "q-1", text = "Follow-up")
        val afterQueued = SessionLifecycleReducers.applyQueuedPrompt(
            current = before,
            sessionId = "sess-1",
            nextQueue = listOf(queuedItem),
            clearComposerDraft = false,
        )
        assertEquals("Half-written prompt", afterQueued.composerDraft)
        assertEquals(listOf(img), afterQueued.pendingImages)
        assertEquals(listOf(res), afterQueued.pendingResources)
        assertEquals(listOf(queuedItem), afterQueued.queuedPrompts)

        // Normal composer send (clearComposerDraft = true) still clears draft and attachments.
        val afterNormal = SessionLifecycleReducers.applyOptimisticPromptTurn(
            current = before,
            label = "Thinking…",
            msgId = "u-2",
            displayBody = "Half-written prompt",
            imageCount = 1,
            clearComposerDraft = true,
        )
        assertEquals("", afterNormal.composerDraft)
        assertTrue(afterNormal.pendingImages.isEmpty())
        assertTrue(afterNormal.pendingResources.isEmpty())
    }

    @Test
    fun backgroundQuestionNotificationCanOmitQuickReplyAndTurnServiceHonorsNotificationActionExemption() {
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        RedstartNotifications.notifyAwaitingResponse(
            context = context,
            sessionId = "sess-bg-q",
            sessionTitle = "Background Session",
            messagePreview = "Pick an environment",
            isQuestion = true,
            isActiveSession = false,
            allowQuickReply = false,
        )
        val notif = shadowOf(nm).getNotification(RedstartNotifications.waitingNotificationId("sess-bg-q"))
        assertNotNull(notif)
        assertTrue(
            "Background question/elicitation notification must omit RemoteInput when allowQuickReply=false",
            notif.actions.isNullOrEmpty(),
        )

        // Background FGS start is denied by default, allowed under notification-action exemption.
        TurnActionBridge.isAppInForeground = false
        assertFalse(RedstartTurnService.startOrUpdate(context, "Session", "Thinking…", allowFromNotificationAction = false))
        assertTrue(RedstartTurnService.startOrUpdate(context, "Session", "Thinking…", allowFromNotificationAction = true))
        RedstartTurnService.stop(context)
    }

    @Test
    fun downloadCancelRemovesPendingRequestWithoutSpuriousServiceStartAndPreventsResurrection() {
        val app = context as Application
        val shadowApp = shadowOf(app)
        shadowApp.clearStartedServices()

        val id = WorkspaceDownloadService.allocateId()
        val outcome = AtomicReference<Result<DownloadedFileResult>?>(null)
        val req = DownloadTaskRequest(
            id = id,
            dedupKey = "/tmp\u0000queued.apk",
            fileName = "queued.apk",
            wsUrl = "ws://127.0.0.1:9123/ws",
            token = null,
            cwd = "/tmp",
            path = "queued.apk",
            onFinished = { outcome.set(it) },
        )
        ActiveDownloadTracker.onStarted(id, "queued.apk")
        assertTrue(WorkspaceDownloadService.start(context, req))
        shadowApp.clearStartedServices()

        // Cancel before WorkspaceDownloadService starts: must cancel pending request synchronously
        // and MUST NOT call startService() (avoiding spurious FGS startup on fallback/stopped cancel).
        WorkspaceDownloadService.cancel(context, id)
        assertTrue("Expected pending request to receive CancellationException", outcome.get()?.exceptionOrNull() is CancellationException)
        assertTrue("Expected download removed from ActiveDownloadTracker", ActiveDownloadTracker.downloads.value.isEmpty())
        assertNull("cancel() must not cold-start WorkspaceDownloadService when inactive", shadowApp.nextStartedService)

        // Trailing IO progress tick after cancel must NOT resurrect the cancelled download in ActiveDownloadTracker.
        ActiveDownloadTracker.onProgress(id, "queued.apk", 500L, 1000L)
        assertTrue("onProgress must not resurrect cancelled download", ActiveDownloadTracker.downloads.value.isEmpty())
    }

    @Test
    fun downloadCancelRequestCodesAndNotificationIdRangesAreStrictlyDisjoint() {
        val cancelAllCode = WorkspaceDownloadService.cancelRequestCode(-1)
        val zeroCode = WorkspaceDownloadService.cancelRequestCode(0)
        val firstDlCode = WorkspaceDownloadService.cancelRequestCode(1)
        val secondDlCode = WorkspaceDownloadService.cancelRequestCode(2)
        assertEquals(cancelAllCode, zeroCode)
        assertNotEquals("Cancel all must never collide with first download id=1", cancelAllCode, firstDlCode)
        assertNotEquals(firstDlCode, secondDlCode)

        val permMin = RedstartNotifications.permissionNotificationId(0UL)
        val permMax = RedstartNotifications.permissionNotificationId(0x7FFFUL)
        val waitMin = RedstartNotifications.waitingNotificationId("")
        val dlMin = WorkspaceDownloadService.completionNotificationId(0)
        val dlMax = WorkspaceDownloadService.completionNotificationId(999)

        assertTrue("Permission range [$permMin..$permMax] must be below waiting base", permMax < 200_000)
        assertTrue("Waiting ID $waitMin must be in [200_000..232_767]", waitMin in 200_000..232_767)
        assertTrue("Download completion range [$dlMin..$dlMax] must be disjoint above waiting range", dlMin >= 300_000 && dlMax < 301_000)
    }
}
