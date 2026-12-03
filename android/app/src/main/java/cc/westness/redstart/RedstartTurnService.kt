package cc.westness.redstart

import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.content.ContextCompat

/**
 * Lightweight foreground service that runs while an ACP agent turn is actively streaming,
 * keeping the Rust WebSocket connection alive if the user locks their phone or switches apps.
 */
class RedstartTurnService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
            return START_NOT_STICKY
        }

        val title = intent?.getStringExtra(EXTRA_TITLE)?.takeIf { it.isNotBlank() } ?: "Redstart"
        val status = intent?.getStringExtra(EXTRA_STATUS)?.takeIf { it.isNotBlank() } ?: "Thinking…"
        val notification = RedstartNotifications.buildOngoingTurnNotification(this, title, status)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                RedstartNotifications.ONGOING_NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
        } else {
            startForeground(RedstartNotifications.ONGOING_NOTIFICATION_ID, notification)
        }
        return START_NOT_STICKY
    }

    companion object {
        private const val ACTION_UPDATE = "cc.westness.redstart.TURN_SERVICE_UPDATE"
        private const val ACTION_STOP = "cc.westness.redstart.TURN_SERVICE_STOP"
        private const val EXTRA_TITLE = "extra_title"
        private const val EXTRA_STATUS = "extra_status"

        fun startOrUpdate(context: Context, title: String, status: String) {
            val intent = Intent(context, RedstartTurnService::class.java).apply {
                action = ACTION_UPDATE
                putExtra(EXTRA_TITLE, title)
                putExtra(EXTRA_STATUS, status)
            }
            runCatching {
                ContextCompat.startForegroundService(context, intent)
            }
        }

        fun stop(context: Context) {
            val intent = Intent(context, RedstartTurnService::class.java).apply {
                action = ACTION_STOP
            }
            runCatching {
                context.stopService(intent)
            }
        }
    }
}
