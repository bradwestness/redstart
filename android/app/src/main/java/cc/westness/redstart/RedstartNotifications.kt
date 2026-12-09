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
    private const val LEGACY_CHANNEL_ACTIVE_TURN_V1 = "redstart_active_turn"
    private const val LEGACY_CHANNEL_ACTIVE_TURN_V2 = "redstart_active_turn_v2"
    const val CHANNEL_ACTIVE_TURN = "redstart_active_turn_v3"
    const val CHANNEL_ACTIVE_TURN_ATTENTION = "redstart_active_turn_attention"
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
    const val EXTRA_HOST_ID = "extra_host_id"
    const val EXTRA_AGENT_ID = "extra_agent_id"

    fun ensureChannels(context: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return

        NotificationLiveUpdates.ensureActiveTurnChannels(
            nm = nm,
            lowImportanceChannelId = CHANNEL_ACTIVE_TURN,
            attentionChannelId = CHANNEL_ACTIVE_TURN_ATTENTION,
            legacyChannelIds = listOf(LEGACY_CHANNEL_ACTIVE_TURN_V1, LEGACY_CHANNEL_ACTIVE_TURN_V2),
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
        hostId: String? = null,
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
                if (!hostId.isNullOrBlank()) putExtra(EXTRA_HOST_ID, hostId)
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

        val safeStatus = IntentSecurityHelper.sanitizeNotificationLine(statusText).ifBlank { "Working…" }
        val iconState = NotificationLiveUpdates.resolveOngoingTurnIconState(safeStatus)
        val needsAttention = iconState == RedstartStatusBarState.AWAITING_INPUT
        val channelId = if (needsAttention) CHANNEL_ACTIVE_TURN_ATTENTION else CHANNEL_ACTIVE_TURN
        val publicText = if (needsAttention) "Agent is waiting for input" else "Active agent turn"
        return NotificationLiveUpdates.buildOngoingTurnNotification(
            context = context,
            spec = OngoingTurnNotificationSpec(
                channelId = channelId, sessionTitle = sessionTitle, statusText = safeStatus,
                openPending = openPending, stopPending = stopPending, promoteLiveUpdate = needsAttention,
                publicVersion = buildPublicAlert(context, channelId, "Redstart", publicText, iconState),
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

    private fun alertBuilder(
        context: Context,
        iconState: RedstartStatusBarState,
        title: String,
        text: String,
        bigText: String,
        openPending: PendingIntent,
        publicText: String,
        badgeCount: Int = 1,
        hostSubText: String? = null,
    ): NotificationCompat.Builder = NotificationCompat.Builder(context, CHANNEL_ALERTS)
        .setSmallIcon(NotificationLiveUpdates.statusBarIconRes(iconState))
        .setContentTitle(title)
        .setContentText(text)
        .setStyle(NotificationCompat.BigTextStyle().bigText(bigText))
        .setAutoCancel(true)
        .setNumber(badgeCount.coerceAtLeast(1))
        .setBadgeIconType(NotificationCompat.BADGE_ICON_SMALL)
        .setContentIntent(openPending)
        .setDefaults(NotificationCompat.DEFAULT_ALL)
        .setPriority(NotificationCompat.PRIORITY_HIGH)
        .setCategory(NotificationCompat.CATEGORY_MESSAGE)
        .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
        .setPublicVersion(buildPublicAlert(context, CHANNEL_ALERTS, "Redstart", publicText, iconState))
        .apply { if (hostSubText != null) setSubText(hostSubText) }

    private fun openSessionPendingIntent(
        context: Context,
        notifId: Int,
        sessionId: String?,
        hostId: String? = null,
        agentId: String? = null,
    ): PendingIntent {
        val validAgent = ServerUrlResolver.sanitizeAgentId(agentId)
        val openIntent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            if (!sessionId.isNullOrBlank()) {
                putExtra(EXTRA_SESSION_ID, sessionId)
                if (!hostId.isNullOrBlank()) putExtra(EXTRA_HOST_ID, hostId)
                if (validAgent != null) putExtra(EXTRA_AGENT_ID, validAgent)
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
        hostId: String? = null,
        hostName: String? = null,
        agentId: String? = null,
    ) {
        val replyText = if (wasStillActive) {
            (items.lastOrNull() as? TimelineItem.Chat)?.takeIf { it.sender == "Agent" }?.body.orEmpty()
        } else {
            "Agent finished its turn."
        }
        if (replyText.isNotBlank()) {
            notifyTurnCompleted(
                context = context,
                sessionTitle = sessionTitle,
                replyPreview = replyText,
                sessionId = sessionId,
                isActiveSession = wasStillActive,
                hostId = hostId,
                hostName = hostName,
                agentId = agentId,
            )
        }
    }

    fun notifyTurnCompleted(
        context: Context,
        sessionTitle: String,
        replyPreview: String,
        sessionId: String? = null,
        isActiveSession: Boolean = true,
        badgeCount: Int = 1,
        hostId: String? = null,
        hostName: String? = null,
        agentId: String? = null,
    ) {
        if (TurnActionBridge.isAppInForeground && isActiveSession) {
            RedstartHaptics.vibrateSoftComplete(context)
            return
        }
        RedstartHaptics.vibrateAttention(context)
        if (!hasNotificationPermission(context)) return
        ensureChannels(context)

        val validAgent = ServerUrlResolver.sanitizeAgentId(agentId)
        val notifId = if (!sessionId.isNullOrBlank()) {
            waitingNotificationId(sessionId, hostId, validAgent)
        } else {
            COMPLETION_NOTIFICATION_ID
        }
        val openPending = openSessionPendingIntent(context, notifId, sessionId, hostId, validAgent)
        val safeSessionTitle = IntentSecurityHelper.sanitizeNotificationLine(sessionTitle).ifBlank { "Redstart" }
        val cleanSnippet = IntentSecurityHelper.sanitizeNotificationLine(
            replyPreview.replace(Regex("""```[\s\S]*?```"""), "[code]"),
        ).ifBlank { "Waiting for your response." }.take(180)
        val safeHostSubText = hostName?.let(IntentSecurityHelper::sanitizeNotificationLine)?.takeIf { it.isNotBlank() }

        val notification = alertBuilder(
            context, RedstartStatusBarState.TURN_READY, "$safeSessionTitle · Ready",
            cleanSnippet, cleanSnippet, openPending, "Agent reply ready", badgeCount, safeHostSubText,
        ).apply {
            if (!sessionId.isNullOrBlank()) {
                addAction(NotificationQuickReply.buildQuickReplyAction(context, notifId, sessionId, hostId = hostId.orEmpty(), agentId = validAgent.orEmpty()))
                addExtras(sessionExtras(sessionId, hostId, validAgent))
            }
        }.build()

        runCatching {
            NotificationManagerCompat.from(context).notify(notifId, notification)
            trackSessionNotification(sessionId, notifId, hostId)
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
        hostId: String? = null,
        hostName: String? = null,
        agentId: String? = null,
    ) {
        RedstartHaptics.vibrateAttention(context)
        val shouldNotify = !TurnActionBridge.isAppInForeground || !isActiveSession
        if (!shouldNotify || !hasNotificationPermission(context)) return
        ensureChannels(context)

        val validAgent = ServerUrlResolver.sanitizeAgentId(agentId)
        val notifId = waitingNotificationId(sessionId, hostId, validAgent)
        val openPending = openSessionPendingIntent(context, notifId, sessionId, hostId, validAgent)
        val safeSessionTitle = IntentSecurityHelper.sanitizeNotificationLine(sessionTitle).ifBlank { "Redstart" }
        val titleSuffix = if (isQuestion) "Needs your answer" else "Waiting for response"
        val cleanPreview = IntentSecurityHelper.sanitizeNotificationLine(messagePreview)
            .ifBlank { if (isQuestion) "Agent asked a question." else "Agent is ready for your reply." }
            .take(180)
        val safeHostSubText = hostName?.let(IntentSecurityHelper::sanitizeNotificationLine)?.takeIf { it.isNotBlank() }

        val notification = alertBuilder(
            context, RedstartStatusBarState.AWAITING_INPUT, "$safeSessionTitle · $titleSuffix",
            cleanPreview, cleanPreview, openPending, "Agent is waiting for input", badgeCount, safeHostSubText,
        ).apply {
            if (allowQuickReply) {
                addAction(
                    NotificationQuickReply.buildQuickReplyAction(
                        context = context, notifId = notifId, sessionId = sessionId,
                        replyLabel = if (isQuestion) "Answer" else "Reply",
                        replyHint = if (isQuestion) "Type your answer…" else "Reply to agent…",
                        hostId = hostId.orEmpty(), agentId = validAgent.orEmpty(),
                    ),
                )
            }
        }.addExtras(sessionExtras(sessionId, hostId, validAgent)).build()

        runCatching {
            NotificationManagerCompat.from(context).notify(notifId, notification)
            trackSessionNotification(sessionId, notifId, hostId)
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
        hostId: String? = null,
        hostName: String? = null,
        agentId: String? = null,
    ) {
        RedstartHaptics.vibrateAttention(context)
        val shouldNotify = !TurnActionBridge.isAppInForeground || !isActiveSession
        if (!shouldNotify || !hasNotificationPermission(context)) return
        ensureChannels(context)

        val validAgent = ServerUrlResolver.sanitizeAgentId(agentId)
        val notifId = permissionNotificationId(requestId, hostId, validAgent)
        val openPending = openSessionPendingIntent(context, notifId, sessionId, hostId, validAgent)

        val safeSessionTitle = sessionTitle
            ?.let(IntentSecurityHelper::sanitizeNotificationLine)
            ?.takeIf { it.isNotBlank() }
        val safeTitleLine = IntentSecurityHelper.sanitizeNotificationLine(title).ifBlank { "Permission requested" }
        val safeBigText = IntentSecurityHelper.sanitizeMultiLineDisplay(title).ifBlank { "Permission requested" }
        val safeApproveLabel = IntentSecurityHelper.sanitizeNotificationLine(approveLabel).ifBlank { "Approve" }
        val safeHostSubText = hostName?.let(IntentSecurityHelper::sanitizeNotificationLine)?.takeIf { it.isNotBlank() }
        val notifTitle = if (safeSessionTitle != null) "$safeSessionTitle · Permission requested" else "Permission requested"

        val builder = alertBuilder(
            context, RedstartStatusBarState.AWAITING_INPUT, notifTitle,
            safeTitleLine, safeBigText, openPending, "Permission requested", badgeCount, safeHostSubText,
        )

        if (approveOptionId != null) {
            val approvePending = permissionActionPendingIntent(
                context, ACTION_PERMISSION_APPROVE, notifId * 10 + 1, requestId, approveOptionId, hostId, validAgent,
            )
            builder.addAction(buildSecureAction(android.R.drawable.ic_input_add, safeApproveLabel, approvePending))
        }
        val denyPending = permissionActionPendingIntent(
            context, ACTION_PERMISSION_DENY, notifId * 10 + 2, requestId, null, hostId, validAgent,
        )
        builder.addAction(buildSecureAction(android.R.drawable.ic_delete, "Deny", denyPending))

        val extras = sessionExtras(sessionId, hostId, validAgent)
        if (!extras.isEmpty) builder.addExtras(extras)
        runCatching {
            NotificationManagerCompat.from(context).notify(notifId, builder.build())
            trackSessionNotification(sessionId, notifId, hostId)
        }
    }

    private fun permissionActionPendingIntent(
        context: Context, action: String, requestCode: Int, requestId: ULong,
        optionId: String? = null, hostId: String? = null, agentId: String? = null,
    ): PendingIntent {
        val intent = Intent(context, NotificationActionReceiver::class.java).apply {
            this.action = action
            putExtra(EXTRA_REQUEST_ID, requestId.toLong())
            if (optionId != null) putExtra(EXTRA_OPTION_ID, optionId)
            if (!hostId.isNullOrBlank()) putExtra(EXTRA_HOST_ID, hostId)
            if (!agentId.isNullOrBlank()) putExtra(EXTRA_AGENT_ID, agentId)
        }
        return PendingIntent.getBroadcast(context, requestCode, intent, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
    }

    fun dismissPermissionNotification(context: Context, requestId: ULong, hostId: String? = null, agentId: String? = null) {
        val id = permissionNotificationId(requestId, hostId, ServerUrlResolver.sanitizeAgentId(agentId))
        runCatching { NotificationManagerCompat.from(context).cancel(id) }
    }

    fun clearSessionNotification(context: Context, sessionId: String, hostId: String? = null) {
        if (sessionId.isBlank()) return
        runCatching {
            val nmCompat = NotificationManagerCompat.from(context)
            nmCompat.cancel(waitingNotificationId(sessionId, hostId))
            sessionNotificationIds.remove(sessionTrackKey(hostId, sessionId))?.forEach { id -> nmCompat.cancel(id) }
            if (!hostId.isNullOrBlank()) {
                sessionNotificationIds.remove(sessionTrackKey(null, sessionId))?.forEach { id -> nmCompat.cancel(id) }
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
                nm?.activeNotifications?.forEach { sbn ->
                    val extras = sbn.notification.extras
                    val matchesSession = extras.getString(EXTRA_SESSION_ID) == sessionId
                    val notifHost = extras.getString(EXTRA_HOST_ID).orEmpty()
                    val matchesHost = hostId.isNullOrBlank() || notifHost.isEmpty() || notifHost == hostId
                    if (matchesSession && matchesHost) {
                        nm.cancel(sbn.tag, sbn.id)
                    }
                }
            }
        }
    }

    fun clearHostNotifications(context: Context, hostId: String) {
        val cleanHost = hostId.trim()
        if (cleanHost.isEmpty()) return
        runCatching {
            val nmCompat = NotificationManagerCompat.from(context)
            val prefix = "$cleanHost\u0000"
            sessionNotificationIds.keys.filter { it.startsWith(prefix) }.forEach { key ->
                sessionNotificationIds.remove(key)?.forEach { id -> nmCompat.cancel(id) }
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
                nm?.activeNotifications?.forEach { sbn ->
                    if (sbn.notification.extras.getString(EXTRA_HOST_ID) == cleanHost) {
                        nm.cancel(sbn.tag, sbn.id)
                    }
                }
            }
        }
    }

    internal fun sessionExtras(sessionId: String?, hostId: String?, agentId: String? = null): Bundle = Bundle().apply {
        val validAgent = ServerUrlResolver.sanitizeAgentId(agentId)
        if (!sessionId.isNullOrBlank()) putString(EXTRA_SESSION_ID, sessionId)
        if (!hostId.isNullOrBlank()) putString(EXTRA_HOST_ID, hostId)
        if (validAgent != null) putString(EXTRA_AGENT_ID, validAgent)
    }

    private fun sessionTrackKey(hostId: String?, sessionId: String): String =
        "${hostId.orEmpty()}\u0000$sessionId"

    private fun trackSessionNotification(sessionId: String?, notifId: Int, hostId: String? = null) {
        if (sessionId.isNullOrBlank()) return
        sessionNotificationIds
            .computeIfAbsent(sessionTrackKey(hostId, sessionId)) { ConcurrentHashMap.newKeySet() }
            .add(notifId)
    }

    fun clearCompletionNotification(context: Context) {
        runCatching {
            NotificationManagerCompat.from(context).cancel(COMPLETION_NOTIFICATION_ID)
        }
    }

    internal fun permissionNotificationId(requestId: ULong, hostId: String? = null, agentId: String? = null): Int {
        val cleanHost = hostId?.trim().orEmpty()
        val cleanAgent = agentId?.trim().orEmpty()
        val mixed = when {
            cleanHost.isEmpty() && cleanAgent.isEmpty() -> requestId.toInt()
            cleanAgent.isEmpty() -> requestId.toInt() xor (cleanHost.hashCode() * 31)
            else -> requestId.toInt() xor ("$cleanHost\u0000$cleanAgent".hashCode() * 31)
        }
        return PERMISSION_NOTIFICATION_BASE + (mixed and 0x7FFF)
    }

    internal fun waitingNotificationId(sessionId: String, hostId: String? = null, agentId: String? = null): Int {
        val cleanHost = hostId?.trim().orEmpty()
        val cleanAgent = agentId?.trim().orEmpty()
        val key = when {
            cleanHost.isEmpty() && cleanAgent.isEmpty() -> sessionId
            cleanAgent.isEmpty() -> "$cleanHost\u0000$sessionId"
            else -> "$cleanHost\u0000$cleanAgent\u0000$sessionId"
        }
        return WAITING_NOTIFICATION_BASE + (key.hashCode() and 0x7FFF)
    }
}
