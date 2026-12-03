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

    override fun onCreate() {
        super.onCreate()
        // Immediately satisfy Android 12+'s startForegroundService() contract even if stop() races ahead.
        promoteToForeground("Redstart", "Listening for agent replies…", showStopAction = false)
        isRunning = true
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val title = intent?.getStringExtra(EXTRA_TITLE)?.takeIf { it.isNotBlank() } ?: "Redstart"
        val status = intent?.getStringExtra(EXTRA_STATUS)?.takeIf { it.isNotBlank() } ?: "Thinking…"
        val showStop = intent?.getBooleanExtra(EXTRA_SHOW_STOP, true) ?: true
        promoteToForeground(title, status, showStopAction = showStop)

        if (intent?.action == ACTION_STOP || !shouldStayRunning) {
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf(startId)
            return START_NOT_STICKY
        }
        return START_NOT_STICKY
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        shouldStayRunning = false
        runCatching { stopForeground(STOP_FOREGROUND_REMOVE) }
        stopSelf(startId)
    }

    override fun onDestroy() {
        isRunning = false
        super.onDestroy()
    }

    private fun promoteToForeground(title: String, status: String, showStopAction: Boolean) {
        val notification = RedstartNotifications.buildOngoingTurnNotification(
            context = this,
            sessionTitle = title,
            statusText = status,
            showStopAction = showStopAction,
        )
        runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                startForeground(
                    RedstartNotifications.ONGOING_NOTIFICATION_ID,
                    notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
                )
            } else {
                startForeground(RedstartNotifications.ONGOING_NOTIFICATION_ID, notification)
            }
        }.onFailure {
            shouldStayRunning = false
            stopSelf()
        }
    }

    companion object {
        private const val ACTION_UPDATE = "cc.westness.redstart.TURN_SERVICE_UPDATE"
        private const val ACTION_STOP = "cc.westness.redstart.TURN_SERVICE_STOP"
        private const val EXTRA_TITLE = "extra_title"
        private const val EXTRA_STATUS = "extra_status"
        private const val EXTRA_SHOW_STOP = "extra_show_stop"

        @Volatile
        private var shouldStayRunning = false

        @Volatile
        private var isRunning = false

        fun startOrUpdate(
            context: Context,
            title: String,
            status: String,
            showStopAction: Boolean = true,
        ) {
            shouldStayRunning = true
            val intent = Intent(context, RedstartTurnService::class.java).apply {
                action = ACTION_UPDATE
                putExtra(EXTRA_TITLE, title)
                putExtra(EXTRA_STATUS, status)
                putExtra(EXTRA_SHOW_STOP, showStopAction)
            }
            runCatching {
                ContextCompat.startForegroundService(context, intent)
            }
        }

        fun stop(context: Context) {
            shouldStayRunning = false
            if (!isRunning) {
                // If startForegroundService() was just queued, onStartCommand() will see
                // shouldStayRunning == false, promoteToForeground(), and stopSelf() cleanly.
                return
            }
            val intent = Intent(context, RedstartTurnService::class.java).apply {
                action = ACTION_STOP
            }
            runCatching {
                context.stopService(intent)
            }
        }
    }
}
