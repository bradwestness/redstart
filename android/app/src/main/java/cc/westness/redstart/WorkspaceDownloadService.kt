package cc.westness.redstart

import android.app.Notification
import android.app.NotificationChannel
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
        ensureDownloadChannel(this)
        promoteForeground("Downloading file…", "Starting download…", null, 0)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        stoppedCleanly = false
        lastStartId = startId
        when (intent?.action) {
            ACTION_CANCEL -> {
                val id = intent.getIntExtra(EXTRA_DOWNLOAD_ID, -1)
                if (id > 0) {
                    activeJobs.remove(id)?.cancel()
                    activeLabels.remove(id)
                    activeDedupKeys.remove(id)?.let(WorkspaceDownloadCoordinator::releaseKey)
                } else {
                    cancelAllDownloads()
                }
                refreshOrFinishOnMain()
            }
            ACTION_START -> {
                val id = intent.getIntExtra(EXTRA_DOWNLOAD_ID, -1)
                val req = pendingRequests.remove(id)
                if (req != null) {
                    launchDownload(req)
                } else {
                    if (activeJobs.isEmpty()) {
                        promoteForeground("Downloading file…", "Starting download…", null, 0)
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
        mainHandler.removeCallbacksAndMessages(null)
        cancelAllDownloads()
        if (!stoppedCleanly) {
            drainPendingRequests("Download interrupted")
        }
        runCatching { NotificationManagerCompat.from(this).cancel(FOREGROUND_NOTIFICATION_ID) }
        serviceScope.cancel()
        super.onDestroy()
    }

    private fun cancelAllDownloads() {
        activeJobs.values.forEach { it.cancel() }
        activeJobs.clear()
        activeLabels.clear()
        for (id in activeDedupKeys.keys.toList()) {
            activeDedupKeys.remove(id)?.let(WorkspaceDownloadCoordinator::releaseKey)
        }
    }

    private fun drainPendingRequests(reason: String) {
        val ids = pendingRequests.keys.toList()
        for (id in ids) {
            val req = pendingRequests.remove(id) ?: continue
            WorkspaceDownloadCoordinator.releaseKey(req.dedupKey)
            req.onFinished(Result.failure(IllegalStateException(reason)))
        }
    }

    private fun launchDownload(req: DownloadTaskRequest) {
        if (!promoteForeground("Downloading ${req.fileName}", "Starting download…", null, req.id)) {
            WorkspaceDownloadCoordinator.releaseKey(req.dedupKey)
            req.onFinished(Result.failure(IllegalStateException("Could not start download foreground service")))
            refreshOrFinishOnMain()
            return
        }
        activeLabels[req.id] = req.fileName to "Starting download…"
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
                        val text = formatDownloadProgressText(read, total)
                        val pct = computeDownloadPercent(read, total)
                        mainHandler.post {
                            if (stoppedCleanly || !activeJobs.containsKey(req.id)) return@post
                            activeLabels[req.id] = req.fileName to text
                            val multi = activeLabels.size > 1
                            val title = if (multi) {
                                "Downloading ${activeLabels.size} files (${req.fileName})"
                            } else {
                                "Downloading ${req.fileName}"
                            }
                            updateProgressNotification(title, text, pct, if (multi) -1 else req.id)
                        }
                    },
                )
                completedResult = result
                postCompletionNotification(req.id, req.fileName, result)
            } catch (ce: CancellationException) {
                completedResult = Result.failure(CancellationException("Download cancelled"))
                throw ce
            } finally {
                activeJobs.remove(req.id)
                activeLabels.remove(req.id)
                activeDedupKeys.remove(req.id)?.let(WorkspaceDownloadCoordinator::releaseKey)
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
        val cancelLabel = if (downloadId < 0) "Cancel all" else "Cancel"
        val cancelReqCode = if (downloadId < 0) FOREGROUND_NOTIFICATION_ID + 1 else FOREGROUND_NOTIFICATION_ID + downloadId
        val cancelPending = PendingIntent.getService(
            this,
            cancelReqCode,
            Intent(this, WorkspaceDownloadService::class.java).apply {
                action = ACTION_CANCEL
                putExtra(EXTRA_DOWNLOAD_ID, downloadId)
            },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        return NotificationCompat.Builder(this, CHANNEL_DOWNLOADS)
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle(title)
            .setContentText(text)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setProgress(100, percent ?: 0, percent == null)
            .setCategory(NotificationCompat.CATEGORY_PROGRESS)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .setContentIntent(openPending)
            .addAction(android.R.drawable.ic_menu_close_clear_cancel, cancelLabel, cancelPending)
            .build()
    }

    private fun postCompletionNotification(
        downloadId: Int,
        fileName: String,
        result: Result<DownloadedFileResult>,
    ) {
        if (!RedstartNotifications.hasNotificationPermission(this)) return
        ensureDownloadChannel(this)
        val notifId = COMPLETION_NOTIFICATION_BASE + (downloadId % 1000)
        val builder = NotificationCompat.Builder(this, CHANNEL_DOWNLOADS)
            .setAutoCancel(true)
            .setPriority(NotificationCompat.PRIORITY_DEFAULT)

        result.onSuccess { saved ->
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
                .setSmallIcon(android.R.drawable.stat_sys_download_done)
                .setContentTitle("Downloaded ${saved.displayName}")
                .setContentText("${formatDownloadSize(saved.sizeBytes)} · Saved to Downloads")
                .setContentIntent(openPending)
        }.onFailure { err ->
            if (err is CancellationException) return
            builder
                .setSmallIcon(android.R.drawable.stat_notify_error)
                .setContentTitle("Download failed: $fileName")
                .setContentText(err.message ?: "Could not save file")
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
            runCatching { stopForeground(STOP_FOREGROUND_REMOVE) }
            runCatching { NotificationManagerCompat.from(this).cancel(FOREGROUND_NOTIFICATION_ID) }
        }
    }

    companion object {
        const val CHANNEL_DOWNLOADS = "redstart_downloads"
        private const val FOREGROUND_NOTIFICATION_ID = 1004
        private const val COMPLETION_NOTIFICATION_BASE = 4000
        private const val ACTION_START = "cc.westness.redstart.DOWNLOAD_START"
        private const val ACTION_CANCEL = "cc.westness.redstart.DOWNLOAD_CANCEL"
        private const val EXTRA_DOWNLOAD_ID = "extra_download_id"

        private val nextId = AtomicInteger(1)
        private val pendingRequests = ConcurrentHashMap<Int, DownloadTaskRequest>()

        fun ensureDownloadChannel(context: Context) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
            val channel = NotificationChannel(
                CHANNEL_DOWNLOADS,
                "File Downloads",
                NotificationManager.IMPORTANCE_LOW,
            ).apply {
                description = "Shows progress for workspace and APK file downloads."
                setShowBadge(false)
            }
            nm.createNotificationChannel(channel)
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
