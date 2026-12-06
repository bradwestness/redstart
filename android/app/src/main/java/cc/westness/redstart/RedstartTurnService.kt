package cc.westness.redstart

import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat

/**
 * Lightweight foreground service that runs ONLY while an ACP agent turn is actively streaming,
 * keeping the Rust WebSocket connection alive if the user locks their phone or switches apps
 * without exhausting Android 15/16's 6-hour rolling `dataSync` FGS quota while idle.
 */
class RedstartTurnService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        // Immediately satisfy Android 12+'s startForegroundService() contract even if stop() races ahead.
        val promoted = promoteToForeground("Redstart", "Working…", showStopAction = true)
        synchronized(stateLock) {
            if (promoted) {
                isRunning = true
                activeInstance = this
            } else {
                isRunning = false
                shouldStayRunning = false
                activeInstance = null
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val title = intent?.getStringExtra(EXTRA_TITLE)?.takeIf { it.isNotBlank() } ?: "Redstart"
        val status = intent?.getStringExtra(EXTRA_STATUS)?.takeIf { it.isNotBlank() } ?: "Thinking…"
        val showStop = intent?.getBooleanExtra(EXTRA_SHOW_STOP, true) ?: true
        val promoted = promoteToForeground(title, status, showStopAction = showStop)
        val stayRunning = synchronized(stateLock) {
            if (promoted) {
                isRunning = true
                activeInstance = this
            }
            promoted && shouldStayRunning && intent?.action != ACTION_STOP
        }

        if (!stayRunning) {
            stopForegroundAndSelf(startId)
            return START_NOT_STICKY
        }
        return START_NOT_STICKY
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        synchronized(stateLock) {
            shouldStayRunning = false
            isRunning = false
            if (activeInstance === this) activeInstance = null
        }
        runCatching { stopForeground(STOP_FOREGROUND_REMOVE) }
        cancelOngoingNotification(applicationContext)
        stopSelf(startId)
    }

    override fun onDestroy() {
        val shouldClearNotif = synchronized(stateLock) {
            if (activeInstance === this) {
                activeInstance = null
                isRunning = false
            }
            !shouldStayRunning || activeInstance == null
        }
        if (shouldClearNotif) {
            cancelOngoingNotification(applicationContext)
        }
        super.onDestroy()
    }

    private fun stopForegroundAndSelf(startId: Int?) {
        synchronized(stateLock) {
            if (activeInstance === this) {
                activeInstance = null
                isRunning = false
            }
        }
        runCatching { stopForeground(STOP_FOREGROUND_REMOVE) }
        cancelOngoingNotification(applicationContext)
        if (startId != null) stopSelf(startId) else stopSelf()
    }

    private fun promoteToForeground(title: String, status: String, showStopAction: Boolean): Boolean {
        val notification = RedstartNotifications.buildOngoingTurnNotification(
            context = this,
            sessionTitle = title,
            statusText = status,
            showStopAction = showStopAction,
        )
        return runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                startForeground(
                    RedstartNotifications.ONGOING_NOTIFICATION_ID,
                    notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
                )
            } else {
                startForeground(RedstartNotifications.ONGOING_NOTIFICATION_ID, notification)
            }
            true
        }.getOrElse {
            synchronized(stateLock) {
                shouldStayRunning = false
                isRunning = false
                if (activeInstance === this) activeInstance = null
            }
            stopSelf()
            false
        }
    }

    companion object {
        private const val ACTION_UPDATE = "cc.westness.redstart.TURN_SERVICE_UPDATE"
        private const val ACTION_STOP = "cc.westness.redstart.TURN_SERVICE_STOP"
        private const val EXTRA_TITLE = "extra_title"
        private const val EXTRA_STATUS = "extra_status"
        private const val EXTRA_SHOW_STOP = "extra_show_stop"

        private val stateLock = Any()
        private val mainHandler = Handler(Looper.getMainLooper())

        @Volatile
        private var shouldStayRunning = false

        @Volatile
        private var isRunning = false

        @Volatile
        private var activeInstance: RedstartTurnService? = null

        fun isActive(): Boolean = synchronized(stateLock) {
            isRunning || shouldStayRunning
        }

        private fun postToMain(runnable: Runnable) {
            if (Looper.myLooper() == Looper.getMainLooper()) {
                runnable.run()
            } else {
                mainHandler.post(runnable)
            }
        }

        private fun cancelOngoingNotification(appContext: Context) {
            runCatching {
                NotificationManagerCompat.from(appContext)
                    .cancel(RedstartNotifications.ONGOING_NOTIFICATION_ID)
            }
        }

        private fun postNotificationUpdateIfRunning(
            appContext: Context,
            title: String,
            status: String,
            showStopAction: Boolean,
        ) {
            postToMain(
                Runnable {
                    val stillRunning = synchronized(stateLock) {
                        shouldStayRunning && isRunning && activeInstance != null
                    }
                    if (!stillRunning) return@Runnable
                    if (!RedstartNotifications.hasNotificationPermission(appContext)) return@Runnable
                    val notification = RedstartNotifications.buildOngoingTurnNotification(
                        context = appContext,
                        sessionTitle = title,
                        statusText = status,
                        showStopAction = showStopAction,
                    )
                    // Re-check immediately before notify; both update and stop run on Main so this is atomic.
                    val stillValid = synchronized(stateLock) {
                        shouldStayRunning && isRunning && activeInstance != null
                    }
                    if (stillValid) {
                        runCatching {
                            NotificationManagerCompat.from(appContext)
                                .notify(RedstartNotifications.ONGOING_NOTIFICATION_ID, notification)
                        }
                    }
                },
            )
        }

        /**
         * Updates the ongoing foreground notification ONLY if the service is already actively running
         * and has not been asked to stop. Safe to call from background/UniFFI streaming callbacks:
         * never resurrects `shouldStayRunning` or calls `startForegroundService()`.
         */
        fun updateIfRunning(
            context: Context,
            title: String,
            status: String,
            showStopAction: Boolean = true,
        ): Boolean {
            val canUpdate = synchronized(stateLock) {
                shouldStayRunning && isRunning && activeInstance != null
            }
            if (!canUpdate) return false
            postNotificationUpdateIfRunning(context.applicationContext, title, status, showStopAction)
            return true
        }

        fun startOrUpdate(
            context: Context,
            title: String,
            status: String,
            showStopAction: Boolean = true,
        ): Boolean {
            val appContext = context.applicationContext
            val alreadyRunning = synchronized(stateLock) {
                if (isRunning && activeInstance != null) {
                    shouldStayRunning = true
                    true
                } else {
                    false
                }
            }
            if (alreadyRunning) {
                postNotificationUpdateIfRunning(appContext, title, status, showStopAction)
                return true
            }

            // Never call startForegroundService() from background state on Android 12-16.
            if (!TurnActionBridge.isAppInForeground) {
                return false
            }

            synchronized(stateLock) { shouldStayRunning = true }
            val intent = Intent(appContext, RedstartTurnService::class.java).apply {
                action = ACTION_UPDATE
                putExtra(EXTRA_TITLE, title)
                putExtra(EXTRA_STATUS, status)
                putExtra(EXTRA_SHOW_STOP, showStopAction)
            }
            return runCatching {
                ContextCompat.startForegroundService(appContext, intent)
                true
            }.getOrElse {
                synchronized(stateLock) { shouldStayRunning = false }
                false
            }
        }

        fun stop(context: Context) {
            val appContext = context.applicationContext
            val runningService = synchronized(stateLock) {
                shouldStayRunning = false
                activeInstance
            }
            if (runningService == null) {
                // If startForegroundService() was just queued, onStartCommand() will see
                // shouldStayRunning == false, promoteToForeground(), and stopSelf(startId) cleanly.
                // Also clear any lingering ongoing notification once Main drains.
                postToMain(
                    Runnable {
                        val shouldCancel = synchronized(stateLock) {
                            !shouldStayRunning && activeInstance == null
                        }
                        if (shouldCancel) cancelOngoingNotification(appContext)
                    },
                )
                return
            }
            val stopRunnable = Runnable {
                val shouldStop = synchronized(stateLock) {
                    !shouldStayRunning && activeInstance === runningService
                }
                if (shouldStop) {
                    runningService.stopForegroundAndSelf(startId = null)
                } else {
                    val shouldCancel = synchronized(stateLock) {
                        !shouldStayRunning && activeInstance == null
                    }
                    if (shouldCancel) cancelOngoingNotification(appContext)
                }
            }
            postToMain(stopRunnable)
        }
    }
}
