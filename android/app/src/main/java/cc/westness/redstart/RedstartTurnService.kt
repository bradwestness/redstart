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
    internal data class NotificationState(
        val title: String,
        val status: String,
        val showStopAction: Boolean = true,
        val hostId: String? = null,
    )

    private var lastStartId: Int = 0

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        // Immediately satisfy Android 12+'s startForegroundService() contract even if stop() races ahead.
        val initial = synchronized(stateLock) { pendingNotification }
        val promoted = promoteToForeground(
            title = initial?.title?.takeIf { it.isNotBlank() } ?: "Redstart",
            status = initial?.status?.takeIf { it.isNotBlank() } ?: "Working…",
            showStopAction = initial?.showStopAction ?: true,
            hostId = initial?.hostId,
        )
        synchronized(stateLock) {
            if (promoted) {
                isRunning = true
                activeInstance = this
            } else {
                isRunning = false
                shouldStayRunning = false
                pendingNotification = null
                activeInstance = null
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        lastStartId = startId
        val requested = synchronized(stateLock) { pendingNotification }
        val effective = resolveStartSpec(intent, requested)
        val promoted = promoteToForeground(
            title = effective.title,
            status = effective.status,
            showStopAction = effective.showStopAction,
            hostId = effective.hostId,
        )
        var needsRefresh = false
        val stayRunning = synchronized(stateLock) {
            val keep = promoted && shouldStayRunning && intent?.action != ACTION_STOP
            if (keep) {
                isRunning = true
                activeInstance = this
                val currentPending = pendingNotification
                needsRefresh = currentPending != null && currentPending != requested
                if (currentPending == null) pendingNotification = effective
            } else {
                if (activeInstance === this) {
                    activeInstance = null
                    isRunning = false
                }
                if (!shouldStayRunning) pendingNotification = null
            }
            keep
        }

        if (!stayRunning) {
            finishStopForegroundAndSelf(startId)
            return START_NOT_STICKY
        }
        if (needsRefresh) {
            postNotificationUpdateIfRunning(applicationContext)
        }
        return START_NOT_STICKY
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        synchronized(stateLock) {
            shouldStayRunning = false
            isRunning = false
            pendingNotification = null
            if (activeInstance === this) activeInstance = null
        }
        runCatching { stopForeground(STOP_FOREGROUND_REMOVE) }
        cancelOngoingNotification(applicationContext)
        stopSelf()
    }

    override fun onDestroy() {
        val shouldClearNotif = synchronized(stateLock) {
            if (activeInstance === this) {
                activeInstance = null
                isRunning = false
            }
            if (!shouldStayRunning) pendingNotification = null
            !shouldStayRunning || activeInstance == null
        }
        if (shouldClearNotif) {
            cancelOngoingNotification(applicationContext)
        }
        super.onDestroy()
    }

    private fun finishStopForegroundAndSelf(startId: Int?) {
        runCatching { stopForeground(STOP_FOREGROUND_REMOVE) }
        cancelOngoingNotification(applicationContext)
        if (startId != null && startId > 0) stopSelf(startId) else stopSelf()
    }

    private fun promoteToForeground(
        title: String,
        status: String,
        showStopAction: Boolean,
        hostId: String? = null,
    ): Boolean {
        val notification = RedstartNotifications.buildOngoingTurnNotification(
            context = this,
            sessionTitle = title,
            statusText = status,
            showStopAction = showStopAction,
            hostId = hostId,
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
                pendingNotification = null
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
        private const val EXTRA_HOST_ID = "extra_host_id"

        private val stateLock = Any()
        private val mainHandler = Handler(Looper.getMainLooper())

        @Volatile
        private var shouldStayRunning = false

        @Volatile
        private var isRunning = false

        @Volatile
        private var activeInstance: RedstartTurnService? = null

        private var pendingNotification: NotificationState? = null

        private fun resolveStartSpec(intent: Intent?, requested: NotificationState?): NotificationState =
            NotificationState(
                title = requested?.title?.takeIf { it.isNotBlank() }
                    ?: intent?.getStringExtra(EXTRA_TITLE)?.takeIf { it.isNotBlank() }
                    ?: "Redstart",
                status = requested?.status?.takeIf { it.isNotBlank() }
                    ?: intent?.getStringExtra(EXTRA_STATUS)?.takeIf { it.isNotBlank() }
                    ?: "Thinking…",
                showStopAction = requested?.showStopAction ?: intent?.getBooleanExtra(EXTRA_SHOW_STOP, true) ?: true,
                hostId = requested?.hostId ?: intent?.getStringExtra(EXTRA_HOST_ID),
            )

        fun isActive(): Boolean = synchronized(stateLock) {
            isRunning || shouldStayRunning
        }

        internal fun isWanted(): Boolean = synchronized(stateLock) {
            shouldStayRunning
        }

        private enum class StartDecision {
            ALREADY_WANTED,
            UPDATE_RUNNING,
            BLOCKED,
            START_NEW,
        }

        private fun startForegroundServiceIntent(
            appContext: Context,
            title: String,
            status: String,
            showStopAction: Boolean,
            hostId: String? = null,
        ): Boolean {
            val intent = Intent(appContext, RedstartTurnService::class.java).apply {
                action = ACTION_UPDATE
                putExtra(EXTRA_TITLE, title)
                putExtra(EXTRA_STATUS, status)
                putExtra(EXTRA_SHOW_STOP, showStopAction)
                if (!hostId.isNullOrBlank()) putExtra(EXTRA_HOST_ID, hostId)
            }
            return runCatching {
                ContextCompat.startForegroundService(appContext, intent)
                true
            }.getOrElse {
                synchronized(stateLock) {
                    if (!isRunning && activeInstance == null) {
                        shouldStayRunning = false
                        pendingNotification = null
                    }
                }
                false
            }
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

        private fun postNotificationUpdateIfRunning(appContext: Context) {
            postToMain(
                Runnable {
                    val spec = synchronized(stateLock) {
                        if (shouldStayRunning && isRunning && activeInstance != null) pendingNotification else null
                    } ?: return@Runnable
                    if (!RedstartNotifications.hasNotificationPermission(appContext)) return@Runnable
                    val notification = RedstartNotifications.buildOngoingTurnNotification(
                        context = appContext,
                        sessionTitle = spec.title,
                        statusText = spec.status,
                        showStopAction = spec.showStopAction,
                        hostId = spec.hostId,
                    )
                    // Re-check immediately before notify; both update and stop run on Main so this is atomic.
                    val stillValid = synchronized(stateLock) {
                        shouldStayRunning && isRunning && activeInstance != null && pendingNotification == spec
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
         * Updates the ongoing foreground notification ONLY if the service is actively wanted
         * (running or starting up) and has not been asked to stop. Safe to call from
         * background/UniFFI streaming callbacks: never resurrects `shouldStayRunning` or calls
         * `startForegroundService()`.
         */
        fun updateIfRunning(
            context: Context,
            title: String,
            status: String,
            showStopAction: Boolean = true,
            hostId: String? = null,
        ): Boolean = updateIfRunning(context) {
            NotificationState(title, status, showStopAction, hostId)
        }

        /**
         * Atomically resolves the latest notification state under [stateLock] and updates the
         * ongoing foreground notification ONLY if the service is actively wanted (running or
         * starting up) and the effective state changed.
         */
        internal fun updateIfRunning(
            context: Context,
            resolveState: () -> NotificationState?,
        ): Boolean {
            var shouldPost = false
            val accepted = synchronized(stateLock) {
                if (!shouldStayRunning) return@synchronized false
                val next = resolveState() ?: return@synchronized false
                val changed = pendingNotification != next
                pendingNotification = next
                shouldPost = changed && isRunning && activeInstance != null
                true
            }
            if (!accepted) return false
            if (shouldPost) {
                postNotificationUpdateIfRunning(context.applicationContext)
            }
            return true
        }

        fun startOrUpdate(
            context: Context,
            title: String,
            status: String,
            showStopAction: Boolean = true,
            allowFromNotificationAction: Boolean = false,
            hostId: String? = null,
        ): Boolean {
            val appContext = context.applicationContext
            val decision = synchronized(stateLock) {
                when {
                    isRunning && activeInstance != null -> {
                        shouldStayRunning = true
                        pendingNotification = NotificationState(title, status, showStopAction, hostId)
                        StartDecision.UPDATE_RUNNING
                    }
                    shouldStayRunning -> {
                        pendingNotification = NotificationState(title, status, showStopAction, hostId)
                        StartDecision.ALREADY_WANTED
                    }
                    !TurnActionBridge.isAppInForeground && !allowFromNotificationAction -> {
                        StartDecision.BLOCKED
                    }
                    else -> {
                        shouldStayRunning = true
                        pendingNotification = NotificationState(title, status, showStopAction, hostId)
                        StartDecision.START_NEW
                    }
                }
            }
            return when (decision) {
                StartDecision.ALREADY_WANTED -> true
                StartDecision.UPDATE_RUNNING -> {
                    postNotificationUpdateIfRunning(appContext)
                    true
                }
                StartDecision.BLOCKED -> false
                StartDecision.START_NEW -> startForegroundServiceIntent(appContext, title, status, showStopAction, hostId)
            }
        }

        fun ensureStartedIfNotWanted(
            context: Context,
            title: String,
            status: String,
            showStopAction: Boolean = true,
            allowFromNotificationAction: Boolean = false,
            hostId: String? = null,
        ): Boolean {
            val appContext = context.applicationContext
            val decision = synchronized(stateLock) {
                when {
                    shouldStayRunning -> StartDecision.ALREADY_WANTED
                    isRunning && activeInstance != null -> {
                        shouldStayRunning = true
                        pendingNotification = NotificationState(title, status, showStopAction, hostId)
                        StartDecision.UPDATE_RUNNING
                    }
                    !TurnActionBridge.isAppInForeground && !allowFromNotificationAction -> {
                        StartDecision.BLOCKED
                    }
                    else -> {
                        shouldStayRunning = true
                        pendingNotification = NotificationState(title, status, showStopAction, hostId)
                        StartDecision.START_NEW
                    }
                }
            }
            return when (decision) {
                StartDecision.ALREADY_WANTED -> true
                StartDecision.UPDATE_RUNNING -> {
                    postNotificationUpdateIfRunning(appContext)
                    true
                }
                StartDecision.BLOCKED -> false
                StartDecision.START_NEW -> startForegroundServiceIntent(appContext, title, status, showStopAction, hostId)
            }
        }

        fun stop(context: Context) {
            stopIf(context) { true }
        }

        /**
         * Atomically evaluates [shouldStop] under [stateLock] and, when true, clears
         * `shouldStayRunning` and schedules service teardown on Main. Returns `true` if a stop
         * was initiated, or `false` if [shouldStop] returned `false`.
         */
        fun stopIf(context: Context, shouldStop: () -> Boolean): Boolean {
            val appContext = context.applicationContext
            val runningService = synchronized(stateLock) {
                if (!shouldStop()) return false
                shouldStayRunning = false
                pendingNotification = null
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
                return true
            }
            val stopRunnable = Runnable {
                var shouldActuallyStop = false
                var shouldCancel = false
                synchronized(stateLock) {
                    if (!shouldStayRunning && activeInstance === runningService) {
                        activeInstance = null
                        isRunning = false
                        shouldActuallyStop = true
                    } else if (!shouldStayRunning && activeInstance == null) {
                        shouldCancel = true
                    }
                }
                if (shouldActuallyStop) {
                    runningService.finishStopForegroundAndSelf(startId = runningService.lastStartId.takeIf { it > 0 })
                } else if (shouldCancel) {
                    cancelOngoingNotification(appContext)
                }
            }
            postToMain(stopRunnable)
            return true
        }
    }
}
