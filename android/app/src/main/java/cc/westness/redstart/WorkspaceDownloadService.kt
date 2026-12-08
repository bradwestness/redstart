package cc.westness.redstart

import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

internal data class DownloadTaskRequest(
    val id: Int,
    val dedupKey: String,
    val fileName: String,
    val wsUrl: String,
    val token: String?,
    val cwd: String,
    val path: String,
    val onFinished: (Result<DownloadedFileResult>) -> Unit,
)

internal fun computeDownloadPercent(bytesRead: Long, totalBytes: Long): Int? {
    if (totalBytes <= 0L) return null
    return ((bytesRead.coerceAtLeast(0L) * 100L) / totalBytes).toInt().coerceIn(0, 100)
}

internal fun formatDownloadProgressText(bytesRead: Long, totalBytes: Long): String {
    val pct = computeDownloadPercent(bytesRead, totalBytes)
    return if (pct != null) {
        "${formatDownloadSize(bytesRead)} / ${formatDownloadSize(totalBytes)} · $pct%"
    } else if (bytesRead > 0L) {
        "${formatDownloadSize(bytesRead)} downloaded"
    } else {
        "Starting download…"
    }
}

/**
 * Lightweight `dataSync` foreground service for workspace file downloads. Keeps large transfers
 * alive if the user switches apps and renders a live progress bar + Cancel action in the shade.
 */
class WorkspaceDownloadService : Service() {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val activeJobs = ConcurrentHashMap<Int, Job>()
    private val activeLabels = ConcurrentHashMap<Int, Pair<String, String>>()
    private val activeDedupKeys = ConcurrentHashMap<Int, String>()
    private var lastStartId: Int = 0
    private var stoppedCleanly: Boolean = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        activeInstance = this
        ensureDownloadChannel(this)
        promoteForeground("Downloading file…", "Starting download…", null, -1)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        stoppedCleanly = false
        lastStartId = startId
        when (intent?.action) {
            ACTION_CANCEL -> {
                if (IntentSecurityHelper.isActionBlockedByLockscreen(this)) return START_NOT_STICKY
                cancelDownloadOnMain(intent.getIntExtra(EXTRA_DOWNLOAD_ID, -1))
            }
            ACTION_START -> {
                val id = intent.getIntExtra(EXTRA_DOWNLOAD_ID, -1)
                val req = pendingRequests.remove(id)
                if (req != null) {
                    launchDownload(req)
                } else {
                    if (activeJobs.isEmpty()) {
                        promoteForeground("Downloading file…", "Starting download…", null, -1)
                    }
                    refreshOrFinishOnMain()
                }
            }
            else -> refreshOrFinishOnMain()
        }
        return START_NOT_STICKY
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        cancelAllDownloads()
        drainPendingRequests("Download timed out")
        finishService(0)
    }

    override fun onDestroy() {
        if (activeInstance === this) activeInstance = null
        mainHandler.removeCallbacksAndMessages(null)
        cancelAllDownloads()
        if (!stoppedCleanly) {
            drainPendingRequests("Download interrupted")
        }
        runCatching { NotificationManagerCompat.from(this).cancel(FOREGROUND_NOTIFICATION_ID) }
        serviceScope.cancel()
        super.onDestroy()
    }

    private fun cancelInProcess(downloadId: Int) {
        val action = Runnable { cancelDownloadOnMain(downloadId) }
        if (Looper.myLooper() == Looper.getMainLooper()) {
            action.run()
        } else {
            mainHandler.post(action)
        }
    }

    private fun cancelDownloadOnMain(downloadId: Int) {
        cancelPendingRequests(downloadId)
        if (downloadId > 0) {
            activeJobs.remove(downloadId)?.cancel()
            activeLabels.remove(downloadId)
            activeDedupKeys.remove(downloadId)?.let(WorkspaceDownloadCoordinator::releaseKey)
            ActiveDownloadTracker.onFinished(downloadId)
        } else {
            cancelAllDownloads()
        }
        refreshOrFinishOnMain()
    }

    private fun cancelAllDownloads() {
        activeJobs.values.forEach { it.cancel() }
        activeJobs.clear()
        activeLabels.clear()
        for (id in activeDedupKeys.keys.toList()) {
            activeDedupKeys.remove(id)?.let(WorkspaceDownloadCoordinator::releaseKey)
            ActiveDownloadTracker.onFinished(id)
        }
    }

    private fun drainPendingRequests(reason: String) {
        val ids = pendingRequests.keys.toList()
        for (id in ids) {
            val req = pendingRequests.remove(id) ?: continue
            WorkspaceDownloadCoordinator.releaseKey(req.dedupKey)
            ActiveDownloadTracker.onFinished(req.id)
            req.onFinished(Result.failure(IllegalStateException(reason)))
        }
    }

    private fun launchDownload(req: DownloadTaskRequest) {
        val safeName = IntentSecurityHelper.sanitizeSingleLineDisplay(req.fileName).ifBlank { "file" }
        if (!promoteForeground("Downloading $safeName", "Starting download…", null, req.id)) {
            WorkspaceDownloadCoordinator.releaseKey(req.dedupKey)
            ActiveDownloadTracker.onFinished(req.id)
            req.onFinished(Result.failure(IllegalStateException("Could not start download foreground service")))
            refreshOrFinishOnMain()
            return
        }
        ActiveDownloadTracker.onStarted(req.id, safeName)
        activeLabels[req.id] = safeName to "Starting download…"
        activeDedupKeys[req.id] = req.dedupKey
        val job = serviceScope.launch(start = CoroutineStart.LAZY) {
            var completedResult: Result<DownloadedFileResult>? = null
            try {
                val result = WorkspaceDownloader.downloadToDevice(
                    context = applicationContext,
                    wsUrl = req.wsUrl,
                    token = req.token,
                    cwd = req.cwd,
                    path = req.path,
                    onProgress = { read, total ->
                        if (!isActive || !activeJobs.containsKey(req.id)) return@downloadToDevice
                        ActiveDownloadTracker.onProgress(req.id, safeName, read, total)
                        val text = formatDownloadProgressText(read, total)
                        val pct = computeDownloadPercent(read, total)
                        mainHandler.post {
                            if (stoppedCleanly || !activeJobs.containsKey(req.id)) return@post
                            activeLabels[req.id] = safeName to text
                            val multi = activeLabels.size > 1
                            val title = if (multi) {
                                "Downloading ${activeLabels.size} files ($safeName)"
                            } else {
                                "Downloading $safeName"
                            }
                            updateProgressNotification(title, text, pct, if (multi) -1 else req.id)
                        }
                    },
                )
                completedResult = result
                postCompletionNotification(req.id, safeName, result)
            } catch (ce: CancellationException) {
                completedResult = Result.failure(CancellationException("Download cancelled"))
                throw ce
            } finally {
                activeJobs.remove(req.id)
                activeLabels.remove(req.id)
                activeDedupKeys.remove(req.id)?.let(WorkspaceDownloadCoordinator::releaseKey)
                ActiveDownloadTracker.onFinished(req.id)
                completedResult?.let(req.onFinished)
                mainHandler.post { refreshOrFinishOnMain() }
            }
        }
        activeJobs[req.id] = job
        job.start()
    }

    private fun refreshOrFinishOnMain() {
        if (activeJobs.isEmpty() && pendingRequests.isEmpty()) {
            finishService(lastStartId)
            return
        }
        val remaining = activeLabels.entries.firstOrNull() ?: return
        val multi = activeLabels.size > 1
        val (remName, remText) = remaining.value
        val title = if (multi) "Downloading ${activeLabels.size} files ($remName)" else "Downloading $remName"
        updateProgressNotification(title, remText, null, if (multi) -1 else remaining.key)
    }

    private fun promoteForeground(title: String, text: String, percent: Int?, downloadId: Int): Boolean {
        val notification = buildProgressNotification(title, text, percent, downloadId)
        return runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                startForeground(
                    FOREGROUND_NOTIFICATION_ID,
                    notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
                )
            } else {
                startForeground(FOREGROUND_NOTIFICATION_ID, notification)
            }
            true
        }.getOrDefault(false)
    }

    private fun updateProgressNotification(title: String, text: String, percent: Int?, downloadId: Int) {
        if (!RedstartNotifications.hasNotificationPermission(this)) return
        runCatching {
            NotificationManagerCompat.from(this)
                .notify(FOREGROUND_NOTIFICATION_ID, buildProgressNotification(title, text, percent, downloadId))
        }
    }

    private fun buildProgressNotification(
        title: String,
        text: String,
        percent: Int?,
        downloadId: Int,
    ): Notification {
        ensureDownloadChannel(this)
        val openPending = PendingIntent.getActivity(
            this,
            FOREGROUND_NOTIFICATION_ID,
            Intent(this, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val cancelLabel = if (downloadId <= 0) "Cancel all" else "Cancel"
        val cancelReqCode = cancelRequestCode(downloadId)
        val cancelPending = PendingIntent.getService(
            this,
            cancelReqCode,
            Intent(this, WorkspaceDownloadService::class.java).apply {
                action = ACTION_CANCEL
                putExtra(EXTRA_DOWNLOAD_ID, downloadId)
            },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        return NotificationLiveUpdates.buildOngoingDownloadNotification(
            context = this,
            spec = OngoingDownloadNotificationSpec(
                channelId = CHANNEL_DOWNLOADS,
                title = title,
                text = text,
                percent = percent,
                openPending = openPending,
                cancelLabel = cancelLabel,
                cancelPending = cancelPending,
                publicVersion = RedstartNotifications.buildPublicAlert(
                    this,
                    CHANNEL_DOWNLOADS,
                    "Redstart",
                    "Downloading file",
                    RedstartStatusBarState.ACTIVE_DOWNLOAD,
                ),
            ),
        )
    }

    private fun postCompletionNotification(
        downloadId: Int,
        fileName: String,
        result: Result<DownloadedFileResult>,
    ) {
        if (!RedstartNotifications.hasNotificationPermission(this)) return
        ensureDownloadChannel(this)
        val notifId = completionNotificationId(downloadId)
        val builder = NotificationCompat.Builder(this, CHANNEL_DOWNLOADS)
            .setAutoCancel(true)
            .setSilent(true)
            .setPriority(NotificationCompat.PRIORITY_DEFAULT)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)

        result.onSuccess { saved ->
            val safeDisplay = IntentSecurityHelper.sanitizeSingleLineDisplay(saved.displayName).ifBlank { "file" }
            val viewIntent = Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(saved.uri, saved.mimeType)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            val openPending = PendingIntent.getActivity(
                this,
                notifId,
                viewIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            builder
                .setSmallIcon(NotificationLiveUpdates.statusBarIconRes(RedstartStatusBarState.DOWNLOAD_DONE))
                .setContentTitle("Downloaded $safeDisplay")
                .setContentText("${formatDownloadSize(saved.sizeBytes)} · Saved to Downloads")
                .setContentIntent(openPending)
        }.onFailure { err ->
            if (err is CancellationException) return
            val safeName = IntentSecurityHelper.sanitizeSingleLineDisplay(fileName).ifBlank { "file" }
            val safeErr = IntentSecurityHelper.sanitizeSingleLineDisplay(err.message.orEmpty())
                .ifBlank { "Could not save file" }
            builder
                .setSmallIcon(NotificationLiveUpdates.statusBarIconRes(RedstartStatusBarState.AWAITING_INPUT))
                .setContentTitle("Download failed: $safeName")
                .setContentText(safeErr)
        }

        runCatching {
            NotificationManagerCompat.from(this).notify(notifId, builder.build())
        }
    }

    private fun finishService(startId: Int) {
        val stopped = if (startId > 0) {
            stopSelfResult(startId)
        } else {
            stopSelf()
            true
        }
        if (stopped) {
            stoppedCleanly = true
            if (activeInstance === this) activeInstance = null
            runCatching { stopForeground(STOP_FOREGROUND_REMOVE) }
            runCatching { NotificationManagerCompat.from(this).cancel(FOREGROUND_NOTIFICATION_ID) }
        }
    }

    companion object {
        private const val LEGACY_CHANNEL_DOWNLOADS = "redstart_downloads"
        const val CHANNEL_DOWNLOADS = "redstart_downloads_v2"
        private const val FOREGROUND_NOTIFICATION_ID = 1004
        private const val COMPLETION_NOTIFICATION_BASE = 300_000
        private const val ACTION_START = "cc.westness.redstart.DOWNLOAD_START"
        private const val ACTION_CANCEL = "cc.westness.redstart.DOWNLOAD_CANCEL"
        private const val EXTRA_DOWNLOAD_ID = "extra_download_id"

        private val nextId = AtomicInteger(1)
        private val pendingRequests = ConcurrentHashMap<Int, DownloadTaskRequest>()

        @Volatile
        private var activeInstance: WorkspaceDownloadService? = null

        internal fun cancelRequestCode(downloadId: Int): Int =
            if (downloadId <= 0) {
                FOREGROUND_NOTIFICATION_ID + 1
            } else {
                FOREGROUND_NOTIFICATION_ID + 2 + ((downloadId - 1) and 0x7FFF)
            }

        internal fun completionNotificationId(downloadId: Int): Int =
            COMPLETION_NOTIFICATION_BASE + ((downloadId and 0x7FFFFFFF) % 1000)

        fun ensureDownloadChannel(context: Context) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
            NotificationLiveUpdates.createSilentOngoingChannel(
                nm = nm,
                channelId = CHANNEL_DOWNLOADS,
                name = "File Downloads",
                description = "Shows progress for workspace and APK file downloads without sound or vibration.",
                legacyChannelIds = listOf(LEGACY_CHANNEL_DOWNLOADS),
            )
        }

        private fun finishCancelledPending(req: DownloadTaskRequest) {
            WorkspaceDownloadCoordinator.releaseKey(req.dedupKey)
            ActiveDownloadTracker.onFinished(req.id)
            req.onFinished(Result.failure(CancellationException("Download cancelled")))
        }

        private fun cancelPendingRequests(downloadId: Int) {
            if (downloadId > 0) {
                pendingRequests.remove(downloadId)?.let(::finishCancelledPending)
            } else {
                for (id in pendingRequests.keys.toList()) {
                    pendingRequests.remove(id)?.let(::finishCancelledPending)
                }
            }
        }

        internal fun cancel(context: Context, downloadId: Int?) {
            val targetId = downloadId ?: -1
            cancelPendingRequests(targetId)
            val running = activeInstance
            if (running != null) {
                running.cancelInProcess(targetId)
            } else if (pendingRequests.isEmpty()) {
                runCatching { NotificationManagerCompat.from(context).cancel(FOREGROUND_NOTIFICATION_ID) }
            }
        }

        internal fun start(context: Context, request: DownloadTaskRequest): Boolean {
            pendingRequests[request.id] = request
            val intent = Intent(context, WorkspaceDownloadService::class.java).apply {
                action = ACTION_START
                putExtra(EXTRA_DOWNLOAD_ID, request.id)
            }
            return runCatching {
                ContextCompat.startForegroundService(context, intent)
                true
            }.getOrElse {
                pendingRequests.remove(request.id)
                false
            }
        }

        fun allocateId(): Int = nextId.getAndIncrement()
    }
}
