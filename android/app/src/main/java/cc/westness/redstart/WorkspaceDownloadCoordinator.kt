package cc.westness.redstart

import android.app.Application
import android.content.Context
import androidx.lifecycle.viewModelScope
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private const val MAX_CONCURRENT_DOWNLOADS = 3

internal object WorkspaceDownloadCoordinator {
    private val lock = Any()
    private val inFlightKeys = LinkedHashSet<String>()
    private val fallbackJobs = ConcurrentHashMap<Int, Job>()

    fun releaseKey(key: String) {
        synchronized(lock) { inFlightKeys.remove(key) }
    }

    internal fun hasInFlightKeyForTest(key: String): Boolean = synchronized(lock) { key in inFlightKeys }

    internal fun reserveKeyForTest(key: String): Boolean = synchronized(lock) { inFlightKeys.add(key) }

    internal fun launchFallbackJob(
        scope: CoroutineScope,
        downloadId: Int,
        key: String,
        block: suspend CoroutineScope.() -> Unit,
    ): Job {
        val job = scope.launch(Dispatchers.IO, start = CoroutineStart.LAZY, block = block)
        fallbackJobs[downloadId] = job
        job.invokeOnCompletion {
            fallbackJobs.remove(downloadId, job)
            ActiveDownloadTracker.onFinished(downloadId)
            releaseKey(key)
        }
        job.start()
        return job
    }

    fun cancelDownload(context: Context, downloadId: Int?) {
        if (downloadId != null) {
            fallbackJobs.remove(downloadId)?.cancel()
            ActiveDownloadTracker.onFinished(downloadId)
        } else {
            fallbackJobs.values.forEach { it.cancel() }
            fallbackJobs.clear()
            ActiveDownloadTracker.clearAll()
        }
        WorkspaceDownloadService.cancel(context.applicationContext, downloadId)
    }

    fun enqueue(vm: RedstartViewModel, targetPath: String, overrideCwd: String? = null) {
        val snapshot = vm.state.value
        val effectiveCwd = overrideCwd?.takeIf { it.isNotBlank() } ?: snapshot.cwd
        val hostScope = snapshot.activeHostId.ifBlank { ServerUrlResolver.canonicalHostBaseUrl(snapshot.url) }
        val key = "$hostScope\u0000$effectiveCwd\u0000$targetPath"
        val fileName = sanitizeAndroidFileName(targetPath.substringAfterLast('/').substringAfterLast('\\'))
        synchronized(lock) {
            if (key in inFlightKeys) {
                vm.showBannerNotice("Already downloading $fileName…")
                return
            }
            if (inFlightKeys.size >= MAX_CONCURRENT_DOWNLOADS) {
                vm.showBannerNotice("Too many downloads in progress; wait for one to finish")
                return
            }
            inFlightKeys.add(key)
        }
        val appContext = vm.getApplication<Application>().applicationContext
        val hasNotif = RedstartNotifications.hasNotificationPermission(appContext)
        val downloadId = WorkspaceDownloadService.allocateId()
        ActiveDownloadTracker.onStarted(downloadId, fileName)
        if (!hasNotif) vm.showBannerNotice("Downloading $fileName…")
        val req = DownloadTaskRequest(
            id = downloadId,
            dedupKey = key,
            fileName = fileName,
            wsUrl = snapshot.url,
            token = snapshot.token,
            cwd = effectiveCwd,
            path = targetPath,
            onFinished = { res ->
                vm.viewModelScope.launch(Dispatchers.Main) {
                    res.onSuccess { saved ->
                        if (!hasNotif) {
                            vm.showBannerNotice(
                                "Saved ${saved.displayName} (${formatDownloadSize(saved.sizeBytes)}) to Downloads",
                            )
                        }
                    }.onFailure { err ->
                        if (err !is CancellationException) {
                            vm.showBannerNotice("Download failed: ${err.message ?: "unknown error"}")
                        }
                    }
                }
            },
        )
        if (WorkspaceDownloadService.start(appContext, req)) return
        // Fallback in-process download if the OS rejects starting a foreground service.
        launchFallbackJob(vm.viewModelScope, downloadId, key) {
            val res = WorkspaceDownloader.downloadToDevice(
                context = appContext,
                wsUrl = snapshot.url,
                token = snapshot.token,
                cwd = effectiveCwd,
                path = targetPath,
                onProgress = { read, total ->
                    if (!isActive || !fallbackJobs.containsKey(downloadId)) return@downloadToDevice
                    ActiveDownloadTracker.onProgress(downloadId, fileName, read, total)
                },
            )
            withContext(Dispatchers.Main) {
                res.onSuccess { saved ->
                    vm.showBannerNotice("Saved ${saved.displayName} (${formatDownloadSize(saved.sizeBytes)}) to Downloads")
                }.onFailure { err ->
                    if (err !is CancellationException) {
                        vm.showBannerNotice("Download failed: ${err.message ?: "unknown error"}")
                    }
                }
            }
        }
    }
}
