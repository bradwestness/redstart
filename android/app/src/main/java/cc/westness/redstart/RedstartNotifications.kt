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
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat

object TurnActionBridge {
    @Volatile
    var isAppInForeground: Boolean = true

    @Volatile
    var onCancelTurn: (() -> Unit)? = null

    @Volatile
    var onPermissionDecision: ((requestId: ULong, optionId: String?) -> Unit)? = null
}

object RedstartNotifications {
    const val CHANNEL_ACTIVE_TURN = "redstart_active_turn"
    const val CHANNEL_ALERTS = "redstart_alerts"

    const val ONGOING_NOTIFICATION_ID = 1001
    private const val COMPLETION_NOTIFICATION_ID = 1002
    private const val PERMISSION_NOTIFICATION_BASE = 2000

    const val ACTION_STOP_TURN = "cc.westness.redstart.ACTION_STOP_TURN"
    const val ACTION_PERMISSION_APPROVE = "cc.westness.redstart.ACTION_PERMISSION_APPROVE"
    const val ACTION_PERMISSION_DENY = "cc.westness.redstart.ACTION_PERMISSION_DENY"
    const val EXTRA_REQUEST_ID = "extra_request_id"
    const val EXTRA_OPTION_ID = "extra_option_id"

    fun ensureChannels(context: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return

        val activeChannel = NotificationChannel(
            CHANNEL_ACTIVE_TURN,
            "Active Agent Turns",
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "Keeps your ACP connection alive while an agent is responding."
            setShowBadge(false)
        }

        val alertsChannel = NotificationChannel(
            CHANNEL_ALERTS,
            "Agent Alerts & Permissions",
            NotificationManager.IMPORTANCE_HIGH,
        ).apply {
            description = "Notifies you when an agent finishes a turn or requests tool approval."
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

    fun buildOngoingTurnNotification(
        context: Context,
        sessionTitle: String,
        statusText: String,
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

        val stopIntent = Intent(context, NotificationActionReceiver::class.java).apply {
            action = ACTION_STOP_TURN
        }
        val stopPending = PendingIntent.getBroadcast(
            context,
            1,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        return NotificationCompat.Builder(context, CHANNEL_ACTIVE_TURN)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle(sessionTitle)
            .setContentText(statusText)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(openPending)
            .addAction(android.R.drawable.ic_media_pause, "Stop", stopPending)
            .setCategory(NotificationCompat.CATEGORY_PROGRESS)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .build()
    }

    fun notifyTurnCompleted(
        context: Context,
        sessionTitle: String,
        replyPreview: String,
    ) {
        if (TurnActionBridge.isAppInForeground || !hasNotificationPermission(context)) return
        ensureChannels(context)

        val openIntent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val openPending = PendingIntent.getActivity(
            context,
            2,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val cleanSnippet = replyPreview
            .replace(Regex("""```[\s\S]*?```"""), "[code]")
            .replace(Regex("""\s+"""), " ")
            .trim()
            .ifBlank { "Response ready." }
            .take(180)

        val notification = NotificationCompat.Builder(context, CHANNEL_ALERTS)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle("$sessionTitle · Done")
            .setContentText(cleanSnippet)
            .setStyle(NotificationCompat.BigTextStyle().bigText(cleanSnippet))
            .setAutoCancel(true)
            .setContentIntent(openPending)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .build()

        runCatching {
            NotificationManagerCompat.from(context).notify(COMPLETION_NOTIFICATION_ID, notification)
        }
    }

    fun notifyPermissionRequest(
        context: Context,
        requestId: ULong,
        title: String,
        approveOptionId: String?,
        approveLabel: String,
    ) {
        if (TurnActionBridge.isAppInForeground || !hasNotificationPermission(context)) return
        ensureChannels(context)

        val notifId = permissionNotificationId(requestId)
        val openIntent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val openPending = PendingIntent.getActivity(
            context,
            notifId,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val builder = NotificationCompat.Builder(context, CHANNEL_ALERTS)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle("Permission requested")
            .setContentText(title)
            .setStyle(NotificationCompat.BigTextStyle().bigText(title))
            .setAutoCancel(true)
            .setContentIntent(openPending)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)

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
            builder.addAction(android.R.drawable.ic_input_add, approveLabel, approvePending)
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
        builder.addAction(android.R.drawable.ic_delete, "Deny", denyPending)

        runCatching {
            NotificationManagerCompat.from(context).notify(notifId, builder.build())
        }
    }

    fun dismissPermissionNotification(context: Context, requestId: ULong) {
        runCatching {
            NotificationManagerCompat.from(context).cancel(permissionNotificationId(requestId))
        }
    }

    fun clearCompletionNotification(context: Context) {
        runCatching {
            NotificationManagerCompat.from(context).cancel(COMPLETION_NOTIFICATION_ID)
        }
    }

    private fun permissionNotificationId(requestId: ULong): Int =
        PERMISSION_NOTIFICATION_BASE + (requestId.toInt() and 0x7FFF)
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
