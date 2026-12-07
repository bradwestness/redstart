package cc.westness.redstart

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import java.util.concurrent.ConcurrentHashMap

object RedstartNotifications {
    private const val LEGACY_CHANNEL_ACTIVE_TURN = "redstart_active_turn"
    const val CHANNEL_ACTIVE_TURN = "redstart_active_turn_v2"
    const val CHANNEL_ALERTS = "redstart_alerts"

    const val ONGOING_NOTIFICATION_ID = 1001
    private const val COMPLETION_NOTIFICATION_ID = 1002
    private const val PERMISSION_NOTIFICATION_BASE = 100_000
    private const val WAITING_NOTIFICATION_BASE = 200_000
    private val sessionNotificationIds = ConcurrentHashMap<String, MutableSet<Int>>()

    const val ACTION_STOP_TURN = "cc.westness.redstart.ACTION_STOP_TURN"
    const val ACTION_PERMISSION_APPROVE = "cc.westness.redstart.ACTION_PERMISSION_APPROVE"
    const val ACTION_PERMISSION_DENY = "cc.westness.redstart.ACTION_PERMISSION_DENY"
    const val EXTRA_REQUEST_ID = "extra_request_id"
    const val EXTRA_OPTION_ID = "extra_option_id"
    const val EXTRA_SESSION_ID = "extra_session_id"

    fun ensureChannels(context: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return

        NotificationLiveUpdates.createSilentOngoingChannel(
            nm = nm,
            channelId = CHANNEL_ACTIVE_TURN,
            name = "Active Agent Turns",
            description = "Shows active agent turns in the status bar without sound or vibration.",
            legacyChannelId = LEGACY_CHANNEL_ACTIVE_TURN,
        )

        val alertsChannel = NotificationChannel(
            CHANNEL_ALERTS,
            "Agent Alerts & Permissions",
            NotificationManager.IMPORTANCE_HIGH,
        ).apply {
            description = "Notifies you when an agent finishes a turn, asks a question, or requests approval."
            setShowBadge(true)
            enableVibration(true)
            vibrationPattern = longArrayOf(0L, 45L, 75L, 65L)
            lockscreenVisibility = Notification.VISIBILITY_PRIVATE
        }

        nm.createNotificationChannel(alertsChannel)
    }

    fun hasNotificationPermission(context: Context): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return true
        return ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.POST_NOTIFICATIONS,
        ) == PackageManager.PERMISSION_GRANTED
    }

    fun areAlertNotificationsEnabled(context: Context): Boolean {
        if (!hasNotificationPermission(context)) return false
        if (!NotificationManagerCompat.from(context).areNotificationsEnabled()) return false
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
            val ch = nm?.getNotificationChannel(CHANNEL_ALERTS)
            if (ch != null && ch.importance == NotificationManager.IMPORTANCE_NONE) return false
        }
        return true
    }

    fun buildOngoingTurnNotification(
        context: Context,
        sessionTitle: String,
        statusText: String,
        showStopAction: Boolean = true,
    ): Notification {
        ensureChannels(context)

        val openIntent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val openPending = PendingIntent.getActivity(
            context,
            0,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val stopPending = if (showStopAction) {
            val stopIntent = Intent(context, NotificationActionReceiver::class.java).apply {
                action = ACTION_STOP_TURN
            }
            PendingIntent.getBroadcast(
                context,
                1,
                stopIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
        } else {
            null
        }

        return NotificationLiveUpdates.buildOngoingTurnNotification(
            context = context,
            spec = OngoingTurnNotificationSpec(
                channelId = CHANNEL_ACTIVE_TURN,
                sessionTitle = sessionTitle,
                statusText = statusText,
                openPending = openPending,
                stopPending = stopPending,
                publicVersion = buildPublicAlert(
                    context,
                    CHANNEL_ACTIVE_TURN,
                    "Redstart",
                    "Active agent turn",
                    RedstartStatusBarState.ACTIVE_TURN,
                ),
            ),
        )
    }

    internal fun buildPublicAlert(
        context: Context,
        channelId: String,
        title: String,
        text: String,
        state: RedstartStatusBarState = RedstartStatusBarState.ACTIVE_TURN,
    ): Notification = NotificationCompat.Builder(context, channelId)
        .setSmallIcon(NotificationLiveUpdates.statusBarIconRes(state))
        .setContentTitle(title)
        .setContentText(text)
        .build()

    private fun buildSecureAction(icon: Int, label: CharSequence, pendingIntent: PendingIntent): NotificationCompat.Action =
        NotificationCompat.Action.Builder(icon, label, pendingIntent)
            .setAuthenticationRequired(true)
            .build()

    private fun openSessionPendingIntent(context: Context, notifId: Int, sessionId: String?): PendingIntent {
        val openIntent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            if (!sessionId.isNullOrBlank()) {
                putExtra(EXTRA_SESSION_ID, sessionId)
                IntentSecurityHelper.stampInternalIntent(context, this)
            }
        }
        return PendingIntent.getActivity(
            context,
            notifId,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    fun notifyCompletedTurnFromTimeline(
        context: Context,
        sessionTitle: String,
        items: List<TimelineItem>,
        sessionId: String,
        wasStillActive: Boolean,
    ) {
        val replyText = if (wasStillActive) {
            (items.lastOrNull() as? TimelineItem.Chat)?.takeIf { it.sender == "Agent" }?.body.orEmpty()
        } else {
            "Agent finished its turn."
        }
        if (replyText.isNotBlank()) {
            notifyTurnCompleted(context, sessionTitle, replyText, sessionId, wasStillActive)
        }
    }

    fun notifyTurnCompleted(
        context: Context,
        sessionTitle: String,
        replyPreview: String,
        sessionId: String? = null,
        isActiveSession: Boolean = true,
        badgeCount: Int = 1,
    ) {
        if (TurnActionBridge.isAppInForeground && isActiveSession) {
            RedstartHaptics.vibrateSoftComplete(context)
            return
        }
        RedstartHaptics.vibrateAttention(context)
        if (!hasNotificationPermission(context)) return
        ensureChannels(context)

        val notifId = if (!sessionId.isNullOrBlank()) {
            waitingNotificationId(sessionId)
        } else {
            COMPLETION_NOTIFICATION_ID
        }
        val openPending = openSessionPendingIntent(context, notifId, sessionId)

        val safeSessionTitle = IntentSecurityHelper.sanitizeNotificationLine(sessionTitle).ifBlank { "Redstart" }
        val cleanSnippet = IntentSecurityHelper.sanitizeNotificationLine(
            replyPreview.replace(Regex("""```[\s\S]*?```"""), "[code]"),
        ).ifBlank { "Waiting for your response." }.take(180)

        val notification = NotificationCompat.Builder(context, CHANNEL_ALERTS)
            .setSmallIcon(NotificationLiveUpdates.statusBarIconRes(RedstartStatusBarState.TURN_READY))
            .setContentTitle("$safeSessionTitle · Ready")
            .setContentText(cleanSnippet)
            .setStyle(NotificationCompat.BigTextStyle().bigText(cleanSnippet))
            .setAutoCancel(true)
            .setNumber(badgeCount.coerceAtLeast(1))
            .setBadgeIconType(NotificationCompat.BADGE_ICON_SMALL)
            .setContentIntent(openPending)
            .setDefaults(NotificationCompat.DEFAULT_ALL)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(
                buildPublicAlert(context, CHANNEL_ALERTS, "Redstart", "Agent reply ready", RedstartStatusBarState.TURN_READY),
            )
            .apply {
                if (!sessionId.isNullOrBlank()) {
                    addAction(NotificationQuickReply.buildQuickReplyAction(context, notifId, sessionId))
                    addExtras(Bundle().apply { putString(EXTRA_SESSION_ID, sessionId) })
                }
            }
            .build()

        runCatching {
            NotificationManagerCompat.from(context).notify(notifId, notification)
            trackSessionNotification(sessionId, notifId)
        }
    }

    fun notifyAwaitingResponse(
        context: Context,
        sessionId: String,
        sessionTitle: String,
        messagePreview: String,
        isQuestion: Boolean,
        isActiveSession: Boolean,
        badgeCount: Int = 1,
        allowQuickReply: Boolean = true,
    ) {
        RedstartHaptics.vibrateAttention(context)
        val shouldNotify = !TurnActionBridge.isAppInForeground || !isActiveSession
        if (!shouldNotify || !hasNotificationPermission(context)) return
        ensureChannels(context)

        val notifId = waitingNotificationId(sessionId)
        val openPending = openSessionPendingIntent(context, notifId, sessionId)

        val safeSessionTitle = IntentSecurityHelper.sanitizeNotificationLine(sessionTitle).ifBlank { "Redstart" }
        val titleSuffix = if (isQuestion) "Needs your answer" else "Waiting for response"
        val cleanPreview = IntentSecurityHelper.sanitizeNotificationLine(messagePreview)
            .ifBlank { if (isQuestion) "Agent asked a question." else "Agent is ready for your reply." }
            .take(180)

        val notification = NotificationCompat.Builder(context, CHANNEL_ALERTS)
            .setSmallIcon(NotificationLiveUpdates.statusBarIconRes(RedstartStatusBarState.AWAITING_INPUT))
            .setContentTitle("$safeSessionTitle · $titleSuffix")
            .setContentText(cleanPreview)
            .setStyle(NotificationCompat.BigTextStyle().bigText(cleanPreview))
            .setAutoCancel(true)
            .setNumber(badgeCount.coerceAtLeast(1))
            .setBadgeIconType(NotificationCompat.BADGE_ICON_SMALL)
            .setContentIntent(openPending)
            .setDefaults(NotificationCompat.DEFAULT_ALL)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(
                buildPublicAlert(
                    context,
                    CHANNEL_ALERTS,
                    "Redstart",
                    "Agent is waiting for input",
                    RedstartStatusBarState.AWAITING_INPUT,
                ),
            )
            .apply {
                if (allowQuickReply) {
                    addAction(
                        NotificationQuickReply.buildQuickReplyAction(
                            context = context,
                            notifId = notifId,
                            sessionId = sessionId,
                            replyLabel = if (isQuestion) "Answer" else "Reply",
                            replyHint = if (isQuestion) "Type your answer…" else "Reply to agent…",
                        ),
                    )
                }
            }
            .addExtras(Bundle().apply { putString(EXTRA_SESSION_ID, sessionId) })
            .build()

        runCatching {
            NotificationManagerCompat.from(context).notify(notifId, notification)
            trackSessionNotification(sessionId, notifId)
        }
    }

    fun notifyPermissionRequest(
        context: Context,
        requestId: ULong,
        title: String,
        approveOptionId: String?,
        approveLabel: String,
        sessionId: String? = null,
        sessionTitle: String? = null,
        isActiveSession: Boolean = true,
        badgeCount: Int = 1,
    ) {
        RedstartHaptics.vibrateAttention(context)
        val shouldNotify = !TurnActionBridge.isAppInForeground || !isActiveSession
        if (!shouldNotify || !hasNotificationPermission(context)) return
        ensureChannels(context)

        val notifId = permissionNotificationId(requestId)
        val openPending = openSessionPendingIntent(context, notifId, sessionId)

        val safeSessionTitle = sessionTitle
            ?.let(IntentSecurityHelper::sanitizeNotificationLine)
            ?.takeIf { it.isNotBlank() }
        val safeTitleLine = IntentSecurityHelper.sanitizeNotificationLine(title).ifBlank { "Permission requested" }
        val safeBigText = IntentSecurityHelper.sanitizeMultiLineDisplay(title).ifBlank { "Permission requested" }
        val safeApproveLabel = IntentSecurityHelper.sanitizeNotificationLine(approveLabel).ifBlank { "Approve" }

        val notifTitle = if (safeSessionTitle != null) {
            "$safeSessionTitle · Permission requested"
        } else {
            "Permission requested"
        }
        val builder = NotificationCompat.Builder(context, CHANNEL_ALERTS)
            .setSmallIcon(NotificationLiveUpdates.statusBarIconRes(RedstartStatusBarState.AWAITING_INPUT))
            .setContentTitle(notifTitle)
            .setContentText(safeTitleLine)
            .setStyle(NotificationCompat.BigTextStyle().bigText(safeBigText))
            .setAutoCancel(true)
            .setNumber(badgeCount.coerceAtLeast(1))
            .setBadgeIconType(NotificationCompat.BADGE_ICON_SMALL)
            .setContentIntent(openPending)
            .setDefaults(NotificationCompat.DEFAULT_ALL)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(
                buildPublicAlert(
                    context,
                    CHANNEL_ALERTS,
                    "Redstart",
                    "Permission requested",
                    RedstartStatusBarState.AWAITING_INPUT,
                ),
            )

        if (approveOptionId != null) {
            val approveIntent = Intent(context, NotificationActionReceiver::class.java).apply {
                action = ACTION_PERMISSION_APPROVE
                putExtra(EXTRA_REQUEST_ID, requestId.toLong())
                putExtra(EXTRA_OPTION_ID, approveOptionId)
            }
            val approvePending = PendingIntent.getBroadcast(
                context,
                notifId * 10 + 1,
                approveIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            builder.addAction(buildSecureAction(android.R.drawable.ic_input_add, safeApproveLabel, approvePending))
        }

        val denyIntent = Intent(context, NotificationActionReceiver::class.java).apply {
            action = ACTION_PERMISSION_DENY
            putExtra(EXTRA_REQUEST_ID, requestId.toLong())
        }
        val denyPending = PendingIntent.getBroadcast(
            context,
            notifId * 10 + 2,
            denyIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        builder.addAction(buildSecureAction(android.R.drawable.ic_delete, "Deny", denyPending))

        if (!sessionId.isNullOrBlank()) {
            builder.addExtras(Bundle().apply { putString(EXTRA_SESSION_ID, sessionId) })
        }
        runCatching {
            NotificationManagerCompat.from(context).notify(notifId, builder.build())
            trackSessionNotification(sessionId, notifId)
        }
    }

    fun dismissPermissionNotification(context: Context, requestId: ULong) {
        runCatching {
            NotificationManagerCompat.from(context).cancel(permissionNotificationId(requestId))
        }
    }

    fun clearSessionNotification(context: Context, sessionId: String) {
        if (sessionId.isBlank()) return
        runCatching {
            val nmCompat = NotificationManagerCompat.from(context)
            nmCompat.cancel(waitingNotificationId(sessionId))
            sessionNotificationIds.remove(sessionId)?.forEach { id -> nmCompat.cancel(id) }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
                nm?.activeNotifications?.forEach { sbn ->
                    if (sbn.notification.extras.getString(EXTRA_SESSION_ID) == sessionId) {
                        nm.cancel(sbn.tag, sbn.id)
                    }
                }
            }
        }
    }

    private fun trackSessionNotification(sessionId: String?, notifId: Int) {
        if (sessionId.isNullOrBlank()) return
        sessionNotificationIds
            .computeIfAbsent(sessionId) { ConcurrentHashMap.newKeySet() }
            .add(notifId)
    }

    fun clearCompletionNotification(context: Context) {
        runCatching {
            NotificationManagerCompat.from(context).cancel(COMPLETION_NOTIFICATION_ID)
        }
    }

    internal fun permissionNotificationId(requestId: ULong): Int =
        PERMISSION_NOTIFICATION_BASE + (requestId.toInt() and 0x7FFF)

    internal fun waitingNotificationId(sessionId: String): Int =
        WAITING_NOTIFICATION_BASE + (sessionId.hashCode() and 0x7FFF)
}
