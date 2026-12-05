package cc.westness.redstart

import android.content.Intent
import android.content.pm.ServiceInfo
import java.net.ServerSocket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows

@RunWith(RobolectricTestRunner::class)
class WorkspaceDownloadServiceTest {

    @Test
    fun onDestroyDrainsOrphanedPendingRequestsAndInvokesFailureCallback() {
        val context = RuntimeEnvironment.getApplication()
        val id = WorkspaceDownloadService.allocateId()
        val outcome = AtomicReference<Result<DownloadedFileResult>?>(null)
        val req = DownloadTaskRequest(
            id = id,
            dedupKey = "/tmp\u0000orphan.apk",
            fileName = "orphan.apk",
            wsUrl = "ws://127.0.0.1:9123/ws",
            token = null,
            cwd = "/tmp",
            path = "orphan.apk",
            onFinished = { outcome.set(it) },
        )
        assertTrue(WorkspaceDownloadService.start(context, req))

        val controller = Robolectric.buildService(WorkspaceDownloadService::class.java).create()
        // Destroy before onStartCommand consumes the pending request.
        controller.destroy()

        val result = outcome.get()
        assertTrue("Expected orphaned pending request to fail on destroy", result?.isFailure == true)
    }

    @Test
    fun cancellingStalledHttpDownloadUnblocksPromptly() = runBlocking {
        val context = RuntimeEnvironment.getApplication()
        val accepted = CountDownLatch(1)
        val server = ServerSocket(0)
        val acceptThread = Thread {
            runCatching {
                server.accept().use { socket ->
                    val reader = socket.getInputStream().bufferedReader()
                    while (true) {
                        val line = reader.readLine() ?: break
                        if (line.isEmpty()) break
                    }
                    val out = socket.getOutputStream()
                    out.write(
                        ("HTTP/1.1 200 OK\r\nContent-Length: 1048576\r\n" +
                            "Content-Disposition: attachment; filename=\"stalled.bin\"\r\n\r\n")
                            .toByteArray(),
                    )
                    out.write(ByteArray(64) { 1 })
                    out.flush()
                    accepted.countDown()
                    // Hold the socket open mid-body to simulate a stalled transfer.
                    Thread.sleep(15_000)
                }
            }
        }.apply { isDaemon = true; start() }

        try {
            val port = server.localPort
            var caughtCancellation = false
            val startedAt = System.nanoTime()
            val job = launch(Dispatchers.IO) {
                try {
                    WorkspaceDownloader.downloadToDevice(
                        context = context,
                        wsUrl = "ws://127.0.0.1:$port/ws",
                        token = null,
                        cwd = "/tmp",
                        path = "stalled.bin",
                    )
                } catch (_: CancellationException) {
                    caughtCancellation = true
                }
            }
            assertTrue("Server should accept download connection", accepted.await(3, TimeUnit.SECONDS))
            delay(50)
            job.cancel()
            job.join()
            val elapsedMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - startedAt)
            assertTrue("Expected CancellationException on stalled download", caughtCancellation)
            assertTrue("Expected cancel to unblock well before 120s read timeout (was ${elapsedMs}ms)", elapsedMs < 3_000)
        } finally {
            runCatching { server.close() }
            acceptThread.interrupt()
        }
    }

    @Test
    fun onStartCommandWithMissingRequestStopsCleanly() {
        val controller = Robolectric.buildService(
            WorkspaceDownloadService::class.java,
            Intent(RuntimeEnvironment.getApplication(), WorkspaceDownloadService::class.java).apply {
                action = "cc.westness.redstart.DOWNLOAD_START"
                putExtra("extra_download_id", 999_999)
            },
        )
        controller.create().startCommand(0, 1).destroy()
    }

    @Test
    fun onTimeoutWithStaleStartIdUnconditionallyStopsService() {
        val app = RuntimeEnvironment.getApplication()
        val controller = Robolectric.buildService(
            WorkspaceDownloadService::class.java,
            Intent(app, WorkspaceDownloadService::class.java),
        ).create()
        val service = controller.get()
        // Advance latest startId to 2 before Android invokes onTimeout for stale startId 1.
        service.onStartCommand(Intent(app, WorkspaceDownloadService::class.java), 0, 1)
        service.onStartCommand(Intent(app, WorkspaceDownloadService::class.java), 0, 2)
        service.onTimeout(1, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)

        val shadow = Shadows.shadowOf(service)
        assertTrue("onTimeout must unconditionally stop service even for stale startId", shadow.isStoppedBySelf)
        assertTrue("onTimeout must exit foreground state", shadow.isForegroundStopped)
        controller.destroy()
    }

    @Test
    fun onDestroyAfterCleanSelfStopPreservesNewlyQueuedPendingRequest() {
        val context = RuntimeEnvironment.getApplication()
        val controller = Robolectric.buildService(
            WorkspaceDownloadService::class.java,
            Intent(context, WorkspaceDownloadService::class.java).apply {
                action = "cc.westness.redstart.DOWNLOAD_START"
                putExtra("extra_download_id", 999_998)
            },
        ).create().startCommand(0, 1)

        // Enqueue a brand-new download after instance #1 stopped cleanly, before its onDestroy runs.
        val nextId = WorkspaceDownloadService.allocateId()
        val nextOutcome = AtomicReference<Result<DownloadedFileResult>?>(null)
        val nextReq = DownloadTaskRequest(
            id = nextId,
            dedupKey = "/tmp\u0000next.apk",
            fileName = "next.apk",
            wsUrl = "ws://127.0.0.1:9123/ws",
            token = null,
            cwd = "/tmp",
            path = "next.apk",
            onFinished = { nextOutcome.set(it) },
        )
        assertTrue(WorkspaceDownloadService.start(context, nextReq))

        // Dying instance #1 destroys — must NOT steal nextReq from global pendingRequests.
        controller.destroy()
        assertNull("Cleanly stopped instance must not abort newly queued requests", nextOutcome.get())

        // Clean up nextReq via an unexpected destroy on a fresh instance.
        val cleanup = Robolectric.buildService(WorkspaceDownloadService::class.java).create()
        cleanup.destroy()
        assertFalse(nextOutcome.get() == null)
    }

    @Test
    fun openJdkDownloadSurvivesMidBodyPauseLongerThanSliceTimeout() = runBlocking {
        val context = RuntimeEnvironment.getApplication()
        val prevSlice = WorkspaceDownloader.openJdkReadSliceMs
        WorkspaceDownloader.openJdkReadSliceMs = 200
        val server = ServerSocket(0)
        val acceptThread = Thread {
            runCatching {
                server.accept().use { socket ->
                    val reader = socket.getInputStream().bufferedReader()
                    while (true) {
                        val line = reader.readLine() ?: break
                        if (line.isEmpty()) break
                    }
                    val out = socket.getOutputStream()
                    out.write(
                        ("HTTP/1.1 200 OK\r\nContent-Length: 128\r\n" +
                            "Content-Disposition: attachment; filename=\"paused.bin\"\r\n\r\n")
                            .toByteArray(),
                    )
                    out.write(ByteArray(64) { 2 })
                    out.flush()
                    Thread.sleep(450)
                    out.write(ByteArray(64) { 3 })
                    out.flush()
                }
            }
        }.apply { isDaemon = true; start() }

        try {
            val res = WorkspaceDownloader.downloadToDevice(
                context = context,
                wsUrl = "ws://127.0.0.1:${server.localPort}/ws",
                token = null,
                cwd = "/tmp",
                path = "paused.bin",
            )
            assertTrue("Expected download to survive mid-body slice timeout, got $res", res.isSuccess)
            assertTrue("Expected full 128 bytes", res.getOrNull()?.sizeBytes == 128L)
        } finally {
            WorkspaceDownloader.openJdkReadSliceMs = prevSlice
            runCatching { server.close() }
            acceptThread.interrupt()
        }
    }
}
