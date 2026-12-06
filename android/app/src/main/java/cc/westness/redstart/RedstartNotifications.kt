package cc.westness.redstart

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import java.util.concurrent.ConcurrentHashMap

/**
 * Tactile system haptics for agent attention events (works both in-app and when backgrounded).
 */
object RedstartHaptics {
    private val ATTENTION_TIMINGS = longArrayOf(0L, 28L, 70L, 40L)
    private val ATTENTION_AMPLITUDES = intArrayOf(0, 185, 0, 230)

    fun vibrateAttention(context: Context) {
        vibrateWaveform(context, ATTENTION_TIMINGS, ATTENTION_AMPLITUDES, fallbackDurationMs = 45L)
    }

    fun vibrateSoftComplete(context: Context) {
        vibrateOneShot(context, durationMs = 24L, amplitude = 140)
    }

    private fun resolveVibrator(context: Context): Vibrator? = runCatching {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val vm = context.getSystemService(Context.VIBRATOR_MANAGER_SERVICE) as? VibratorManager
            vm?.defaultVibrator
        } else {
            @Suppress("DEPRECATION")
            context.getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator
        }
    }.getOrNull()

    private fun vibrateWaveform(
        context: Context,
        timings: LongArray,
        amplitudes: IntArray,
        fallbackDurationMs: Long,
    ) {
        runCatching {
            val vibrator = resolveVibrator(context) ?: return
            if (!vibrator.hasVibrator()) return
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                val effect = if (vibrator.hasAmplitudeControl()) {
                    VibrationEffect.createWaveform(timings, amplitudes, -1)
                } else {
                    VibrationEffect.createWaveform(timings, -1)
                }
                vibrator.vibrate(effect)
            } else {
                @Suppress("DEPRECATION")
                vibrator.vibrate(fallbackDurationMs)
            }
        }
    }

    private fun vibrateOneShot(context: Context, durationMs: Long, amplitude: Int) {
        runCatching {
            val vibrator = resolveVibrator(context) ?: return
            if (!vibrator.hasVibrator()) return
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                val effect = if (vibrator.hasAmplitudeControl()) {
                    VibrationEffect.createOneShot(durationMs, amplitude)
                } else {
                    VibrationEffect.createOneShot(durationMs, VibrationEffect.DEFAULT_AMPLITUDE)
                }
                vibrator.vibrate(effect)
            } else {
                @Suppress("DEPRECATION")
                vibrator.vibrate(durationMs)
            }
        }
    }
}

object RedstartNotifications {
    const val CHANNEL_ACTIVE_TURN = "redstart_active_turn"
    const val CHANNEL_ALERTS = "redstart_alerts"

    const val ONGOING_NOTIFICATION_ID = 1001
    private const val COMPLETION_NOTIFICATION_ID = 1002
    private const val PERMISSION_NOTIFICATION_BASE = 2000
    private const val WAITING_NOTIFICATION_BASE = 3000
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

        val activeChannel = NotificationChannel(
            CHANNEL_ACTIVE_TURN,
            "Active Agent Turns",
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "Keeps your ACP connection alive in the background for live alerts."
            setShowBadge(false)
        }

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

        nm.createNotificationChannel(activeChannel)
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

        val builder = NotificationCompat.Builder(context, CHANNEL_ACTIVE_TURN)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle(sessionTitle)
            .setContentText(statusText)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(openPending)
            .setCategory(if (showStopAction) NotificationCompat.CATEGORY_PROGRESS else NotificationCompat.CATEGORY_SERVICE)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(buildPublicAlert(context, CHANNEL_ACTIVE_TURN, "Redstart", "Active agent turn"))

        if (showStopAction) {
            val stopIntent = Intent(context, NotificationActionReceiver::class.java).apply {
                action = ACTION_STOP_TURN
            }
            val stopPending = PendingIntent.getBroadcast(
                context,
                1,
                stopIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            builder.addAction(buildSecureAction(android.R.drawable.ic_media_pause, "Stop", stopPending))
        }

        return builder.build()
    }

    private fun buildPublicAlert(context: Context, channelId: String, title: String, text: String): Notification =
        NotificationCompat.Builder(context, channelId)
            .setSmallIcon(R.mipmap.ic_launcher)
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

        val cleanSnippet = replyPreview
            .replace(Regex("""```[\s\S]*?```"""), "[code]")
            .replace(Regex("""\s+"""), " ")
            .trim()
            .ifBlank { "Waiting for your response." }
            .take(180)

        val notification = NotificationCompat.Builder(context, CHANNEL_ALERTS)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle("$sessionTitle · Ready")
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
            .setPublicVersion(buildPublicAlert(context, CHANNEL_ALERTS, "Redstart", "Agent reply ready"))
            .apply {
                if (!sessionId.isNullOrBlank()) {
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
    ) {
        RedstartHaptics.vibrateAttention(context)
        val shouldNotify = !TurnActionBridge.isAppInForeground || !isActiveSession
        if (!shouldNotify || !hasNotificationPermission(context)) return
        ensureChannels(context)

        val notifId = waitingNotificationId(sessionId)
        val openPending = openSessionPendingIntent(context, notifId, sessionId)

        val titleSuffix = if (isQuestion) "Needs your answer" else "Waiting for response"
        val cleanPreview = messagePreview
            .replace(Regex("""\s+"""), " ")
            .trim()
            .ifBlank { if (isQuestion) "Agent asked a question." else "Agent is ready for your reply." }
            .take(180)

        val notification = NotificationCompat.Builder(context, CHANNEL_ALERTS)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle("$sessionTitle · $titleSuffix")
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
            .setPublicVersion(buildPublicAlert(context, CHANNEL_ALERTS, "Redstart", "Agent is waiting for input"))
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

        val notifTitle = if (!sessionTitle.isNullOrBlank()) {
            "$sessionTitle · Permission requested"
        } else {
            "Permission requested"
        }
        val builder = NotificationCompat.Builder(context, CHANNEL_ALERTS)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle(notifTitle)
            .setContentText(title)
            .setStyle(NotificationCompat.BigTextStyle().bigText(title))
            .setAutoCancel(true)
            .setNumber(badgeCount.coerceAtLeast(1))
            .setBadgeIconType(NotificationCompat.BADGE_ICON_SMALL)
            .setContentIntent(openPending)
            .setDefaults(NotificationCompat.DEFAULT_ALL)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(buildPublicAlert(context, CHANNEL_ALERTS, "Redstart", "Permission requested"))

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
            builder.addAction(buildSecureAction(android.R.drawable.ic_input_add, approveLabel, approvePending))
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

    private fun permissionNotificationId(requestId: ULong): Int =
        PERMISSION_NOTIFICATION_BASE + (requestId.toInt() and 0x7FFF)

    private fun waitingNotificationId(sessionId: String): Int =
        WAITING_NOTIFICATION_BASE + (sessionId.hashCode() and 0x7FFF)
}

class NotificationActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            RedstartNotifications.ACTION_STOP_TURN -> {
                TurnActionBridge.onCancelTurn?.invoke()
                RedstartTurnService.stop(context)
            }
            RedstartNotifications.ACTION_PERMISSION_APPROVE -> {
                if (intent.hasExtra(RedstartNotifications.EXTRA_REQUEST_ID)) {
                    val uId = intent.getLongExtra(RedstartNotifications.EXTRA_REQUEST_ID, 0L).toULong()
                    val optionId = intent.getStringExtra(RedstartNotifications.EXTRA_OPTION_ID)
                    val handler = TurnActionBridge.onPermissionDecision
                    if (handler != null) {
                        RedstartNotifications.dismissPermissionNotification(context, uId)
                        handler.invoke(uId, optionId)
                    }
                }
            }
            RedstartNotifications.ACTION_PERMISSION_DENY -> {
                if (intent.hasExtra(RedstartNotifications.EXTRA_REQUEST_ID)) {
                    val uId = intent.getLongExtra(RedstartNotifications.EXTRA_REQUEST_ID, 0L).toULong()
                    val handler = TurnActionBridge.onPermissionDecision
                    if (handler != null) {
                        RedstartNotifications.dismissPermissionNotification(context, uId)
                        handler.invoke(uId, null)
                    }
                }
            }
        }
    }
}
