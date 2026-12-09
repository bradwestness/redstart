package cc.westness.redstart

import android.app.Activity
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import androidx.core.app.NotificationCompat
import androidx.core.app.RemoteInput
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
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
import org.robolectric.Shadows

@RunWith(RobolectricTestRunner::class)
class CrossAgentNotificationRoutingTest {
    private lateinit var context: Context

    @Before
    fun setUp() {
        context = ApplicationProvider.getApplicationContext()
        TurnActionBridge.isAppInForeground = false
        TurnActionBridge.onQuickReply = null
        val app = context as android.app.Application
        Shadows.shadowOf(app).grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
    }

    @Test
    fun awaitingResponseNotificationEmbedsAgentIdOnContentIntentAndExtras() {
        RedstartNotifications.notifyAwaitingResponse(
            context = context,
            sessionId = "sess-qwen-1",
            sessionTitle = "Weekly .NET & Backend Roundup",
            messagePreview = "Here is this week's roundup.",
            isQuestion = false,
            isActiveSession = false,
            hostId = "host-workstation",
            hostName = "workstation",
            agentId = "qwen",
        )

        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val posted = Shadows.shadowOf(nm).allNotifications.lastOrNull()
        assertNotNull("Expected notification to be posted", posted)
        val notif = posted!!
        assertEquals("qwen", notif.extras.getString(RedstartNotifications.EXTRA_AGENT_ID))
        assertEquals("sess-qwen-1", notif.extras.getString(RedstartNotifications.EXTRA_SESSION_ID))
        assertEquals("host-workstation", notif.extras.getString(RedstartNotifications.EXTRA_HOST_ID))

        val savedIntent = Shadows.shadowOf(notif.contentIntent).savedIntent
        assertEquals("qwen", savedIntent.getStringExtra(RedstartNotifications.EXTRA_AGENT_ID))
        assertEquals("sess-qwen-1", savedIntent.getStringExtra(RedstartNotifications.EXTRA_SESSION_ID))
        assertEquals("host-workstation", savedIntent.getStringExtra(RedstartNotifications.EXTRA_HOST_ID))
    }

    @Test
    fun quickReplyRejectsCrossAgentDispatchAndPreservesAgentIdOnFallbackIntent() {
        val replyIntent = NotificationQuickReply.buildQuickReplyIntent(
            context = context,
            notifId = 200_123,
            sessionId = "sess-qwen-1",
            hostId = "host-1",
            agentId = "qwen",
        )
        assertEquals("qwen", replyIntent.data?.getQueryParameter("agent"))

        // Tampering with agent query param fails HMAC verification and does not invoke handler.
        var handlerCalls = 0
        TurnActionBridge.onQuickReply = {
            handlerCalls++
            true
        }
        val tamperedUri = Uri.parse(replyIntent.dataString!!.replace("agent=qwen", "agent=agy"))
        val tamperedIntent = Intent(replyIntent).apply { data = tamperedUri }
        RemoteInput.addResultsToIntent(
            arrayOf(RemoteInput.Builder(NotificationQuickReply.KEY_QUICK_REPLY_TEXT).build()),
            tamperedIntent,
            Bundle().apply { putCharSequence(NotificationQuickReply.KEY_QUICK_REPLY_TEXT, "hello") },
        )
        NotificationQuickReply.handleBroadcast(context, tamperedIntent)
        assertEquals(0, handlerCalls)

        // Dispatching while activeAgentId is "agy" rejects background send so it never hits the wrong agent.
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        try {
            val env = NotificationQuickReply.QuickReplyDispatchEnv(
                appContext = context,
                state = RedstartUiState(
                    isConnected = true,
                    activeHostId = "host-1",
                    activeAgentId = "agy",
                    sessionId = "sess-agy-1",
                ),
                scope = scope,
                sendBackgroundPrompt = { _, _, _ -> },
                sendActiveSessionText = { _, _ -> true },
                onBackgroundDispatched = {},
                onBackgroundError = {},
                onBackgroundFinished = {},
            )
            val mismatched = NotificationQuickReply.dispatchFromViewModel(
                env,
                QuickReplyBroadcast(
                    sessionId = "sess-qwen-1",
                    replyText = "thanks!",
                    notifId = 200_123,
                    hostId = "host-1",
                    agentId = "qwen",
                ),
            )
            assertFalse(mismatched)

            // When handler returns false, handleBroadcast posts a fallback notification carrying EXTRA_AGENT_ID.
            TurnActionBridge.onQuickReply = { req ->
                NotificationQuickReply.dispatchFromViewModel(env, req)
            }
            RemoteInput.addResultsToIntent(
                arrayOf(RemoteInput.Builder(NotificationQuickReply.KEY_QUICK_REPLY_TEXT).build()),
                replyIntent,
                Bundle().apply { putCharSequence(NotificationQuickReply.KEY_QUICK_REPLY_TEXT, "follow up") },
            )
            NotificationQuickReply.handleBroadcast(context, replyIntent)
            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            val fallback = Shadows.shadowOf(nm).allNotifications.lastOrNull()
            assertNotNull(fallback)
            val openIntent = Shadows.shadowOf(fallback!!.contentIntent).savedIntent
            assertEquals("qwen", openIntent.getStringExtra(RedstartNotifications.EXTRA_AGENT_ID))
            assertEquals("sess-qwen-1", openIntent.getStringExtra(RedstartNotifications.EXTRA_SESSION_ID))
            assertEquals("follow up", openIntent.getStringExtra(NotificationQuickReply.EXTRA_QUICK_REPLY_DRAFT))
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun foregroundNotifyBannerPreservesBannerAgentId() {
        val initial = RedstartUiState(activeAgentId = "agy", sessionId = "sess-agy-1")
        val updated = SessionForegroundSync.applyNotifyBanner(
            current = initial,
            title = "Weekly .NET & Backend Roundup",
            body = "Finished roundup",
            sessionId = "sess-qwen-1",
            isActiveSession = false,
            isAppInForeground = true,
            systemNotificationsEnabled = false,
            agentId = "qwen",
        )
        assertEquals("sess-qwen-1", updated.bannerSessionId)
        assertEquals("qwen", updated.bannerAgentId)
        assertTrue(updated.bannerMessage!!.contains("Weekly .NET & Backend Roundup"))

        // System-only notification without sessionId clears any prior bannerSessionId and bannerAgentId.
        val noSid = SessionForegroundSync.applyNotifyBanner(
            current = updated,
            title = "Notice",
            body = "Done",
            sessionId = null,
            isActiveSession = false,
            isAppInForeground = true,
            agentId = "qwen",
        )
        assertNull(noSid.bannerSessionId)
        assertNull(noSid.bannerAgentId)
    }

    @Test
    fun completedTurnFromTimelineEmbedsAgentIdOnContentIntentExtrasAndQuickReply() {
        val items = listOf(TimelineItem.Chat("a-1", "Agent", "Build passed on qwen"))
        RedstartNotifications.notifyCompletedTurnFromTimeline(
            context = context,
            sessionTitle = "Backend Repo",
            items = items,
            sessionId = "sess-qwen-9",
            wasStillActive = true,
            hostId = "host-1",
            hostName = "workstation",
            agentId = "qwen",
        )

        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val notifId = RedstartNotifications.waitingNotificationId("sess-qwen-9", "host-1", "qwen")
        val notif = Shadows.shadowOf(nm).getNotification(notifId)
        assertNotNull("Expected turn-completion notification", notif)
        assertEquals("qwen", notif!!.extras.getString(RedstartNotifications.EXTRA_AGENT_ID))
        assertEquals("qwen", Shadows.shadowOf(notif.contentIntent).savedIntent.getStringExtra(RedstartNotifications.EXTRA_AGENT_ID))
        val replyAction = NotificationCompat.getAction(notif, 0)
        assertNotNull(replyAction)
        val replyIntent = Shadows.shadowOf(replyAction!!.actionIntent).savedIntent
        assertEquals("qwen", replyIntent.data?.getQueryParameter("agent"))
    }

    @Test
    fun permissionNotificationBindsAgentIdAndReceiverEnforcesCrossAgentGuard() {
        val qwenId = RedstartNotifications.permissionNotificationId(1UL, "host-1", "qwen")
        val agyId = RedstartNotifications.permissionNotificationId(1UL, "host-1", "agy")
        assertNotEquals("Same requestId on different agents must not collide", qwenId, agyId)

        RedstartNotifications.notifyPermissionRequest(
            context = context,
            requestId = 1UL,
            title = "Run tests?",
            approveOptionId = "allow_once",
            approveLabel = "Allow once",
            sessionId = "sess-qwen-1",
            sessionTitle = "Backend",
            isActiveSession = false,
            hostId = "host-1",
            hostName = "workstation",
            agentId = "qwen",
        )

        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val notif = Shadows.shadowOf(nm).getNotification(qwenId)
        assertNotNull("Expected permission notification", notif)
        assertEquals("qwen", notif!!.extras.getString(RedstartNotifications.EXTRA_AGENT_ID))
        assertEquals("qwen", Shadows.shadowOf(notif.contentIntent).savedIntent.getStringExtra(RedstartNotifications.EXTRA_AGENT_ID))

        val approveIntent = Shadows.shadowOf(NotificationCompat.getAction(notif, 0)!!.actionIntent).savedIntent
        val denyIntent = Shadows.shadowOf(NotificationCompat.getAction(notif, 1)!!.actionIntent).savedIntent
        assertEquals("qwen", approveIntent.getStringExtra(RedstartNotifications.EXTRA_AGENT_ID))
        assertEquals("qwen", denyIntent.getStringExtra(RedstartNotifications.EXTRA_AGENT_ID))

        TurnActionBridge.resetForTest(defaultForeground = false)
        try {
            var handledTarget: Pair<String?, String?>? = null
            TurnActionBridge.registerNotificationHandlers(
                owner = this,
                onCancelTurn = { it() },
                onPermissionDecision = { _, _, s -> s() },
                onQuickReply = null,
                activeHostIdProvider = { "host-1" },
                activeAgentIdProvider = { "agy" },
                onPermissionDecisionForTarget = { host, agent, _, _, s ->
                    handledTarget = host to agent
                    s()
                },
            )
            // Mismatched active agent ("agy" vs "qwen") must be rejected.
            NotificationActionReceiver().onReceive(context, approveIntent)
            assertNull(handledTarget)
            NotificationActionReceiver().onReceive(context, denyIntent)
            assertNull(handledTarget)

            // Matching active agent ("qwen") is forwarded and dismisses the notification.
            TurnActionBridge.activeAgentIdProvider = { "qwen" }
            NotificationActionReceiver().onReceive(context, approveIntent)
            assertEquals("host-1" to "qwen", handledTarget)
            assertNull(Shadows.shadowOf(nm).getNotification(qwenId))
        } finally {
            TurnActionBridge.resetForTest(defaultForeground = false)
        }
    }

    @Test
    fun malformedAgentIdAndControlCharsAreRejectedAcrossQuickReplyAndDeepLinks() {
        var handlerCalls = 0
        TurnActionBridge.onQuickReply = {
            handlerCalls++
            true
        }
        val badAgentReply = NotificationQuickReply.buildQuickReplyIntent(
            context = context,
            notifId = 200_124,
            sessionId = "sess-1",
            hostId = "host-1",
            agentId = "../admin",
        )
        assertNull("Malformed agentId must not produce a signed quick-reply URI", badAgentReply.data)
        val nullByteHostReply = NotificationQuickReply.buildQuickReplyIntent(
            context = context,
            notifId = 200_125,
            sessionId = "sess-1",
            hostId = "host-1\u0000qwen",
            agentId = "",
        )
        assertNull("Control characters in hostId must not produce a signed quick-reply URI", nullByteHostReply.data)
        NotificationQuickReply.handleBroadcast(context, badAgentReply)
        NotificationQuickReply.handleBroadcast(context, nullByteHostReply)
        assertEquals(0, handlerCalls)

        val controller = Robolectric.buildActivity(Activity::class.java).create()
        val activity = controller.get()
        val vm = RedstartViewModel(activity.application)
        val initialAgent = vm.state.value.activeAgentId
        val badNotifIntent = Intent(activity, MainActivity::class.java).apply {
            putExtra(RedstartNotifications.EXTRA_SESSION_ID, "sess-1")
            putExtra(RedstartNotifications.EXTRA_AGENT_ID, "../admin")
            IntentSecurityHelper.stampInternalIntent(activity, this)
        }
        IntentSecurityHelper.dispatchIncomingIntent(activity, badNotifIntent, vm)
        assertEquals(initialAgent, vm.state.value.activeAgentId)

        vm.selectAgentAndSession("../admin", "sess-1")
        assertEquals(initialAgent, vm.state.value.activeAgentId)
        vm.selectAgentAndSession("qwen\u0000x", "sess-1")
        assertEquals(initialAgent, vm.state.value.activeAgentId)
    }

    @Test
    fun reducersNeverLeakStaleBannerAgentIdAcrossAttentionClearOrConnect() {
        val withQwenBanner = SessionForegroundSync.applyNotifyBanner(
            current = RedstartUiState(activeAgentId = "agy", sessionId = "sess-agy-1"),
            title = "Qwen Task",
            body = "Done",
            sessionId = "sess-qwen-1",
            isActiveSession = false,
            isAppInForeground = true,
            systemNotificationsEnabled = false,
            agentId = "qwen",
        )
        assertEquals("qwen", withQwenBanner.bannerAgentId)
        assertEquals("sess-qwen-1", withQwenBanner.bannerSessionId)

        // Background attention on active agent "agy" must overwrite bannerAgentId to "agy".
        val agyBg = ElicitationStateReducers.applyBackgroundAttention(
            current = withQwenBanner,
            sessionId = "sess-agy-2",
            sessionTitle = "Agy Session",
            verb = "is waiting for your response",
            preview = "",
            showBanner = true,
        )
        assertEquals("sess-agy-2", agyBg.bannerSessionId)
        assertEquals("agy", agyBg.bannerAgentId)

        // clearSessionAttention clears both bannerSessionId and bannerAgentId.
        val cleared = SessionHistoryReconciler.clearSessionAttention(withQwenBanner, "sess-qwen-1")
        assertNull(cleared.bannerMessage)
        assertNull(cleared.bannerSessionId)
        assertNull(cleared.bannerAgentId)

        // applyConnectStart clears bannerAgentId on both reconnect and host switch.
        val reconnecting = SessionLifecycleReducers.applyConnectStart(
            current = withQwenBanner,
            trimmedUrl = "wss://box.ts.net/acp/agy",
            cwd = ".",
            token = null,
            hostName = "box",
            isAutoReconnect = false,
            switchingTarget = false,
            switchingHost = true,
        )
        assertNull(reconnecting.bannerMessage)
        assertNull(reconnecting.bannerSessionId)
        assertNull(reconnecting.bannerAgentId)
        assertNull(reconnecting.bannerHostId)
    }
}
