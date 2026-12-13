package cc.westness.redstart

import android.app.Activity
import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.content.pm.ShortcutManager
import android.net.Uri
import android.os.BadParcelableException
import android.os.Bundle
import android.os.Looper
import androidx.core.app.NotificationCompat
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import uniffi.redstart_core.PermissionOption
import uniffi.redstart_core.SessionInfo
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import javax.crypto.KeyGenerator

@RunWith(RobolectricTestRunner::class)
class AndroidSecurityAndLifecycleTest {

    @Test
    fun tokenCipherRoundTripsAndRejectsTampering() {
        val key = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
        val secret = "rst_super_secret_token_12345"
        val encrypted = TokenCipher.encryptWithKey(secret, key)
        assertNotNull(encrypted)
        assertTrue(TokenCipher.isEncrypted(encrypted))
        assertNotEquals(secret, encrypted)
        assertEquals(secret, TokenCipher.decryptWithKey(encrypted!!, key))

        // Tamper with ciphertext
        val tampered = encrypted.dropLast(2) + "AA"
        assertNull(TokenCipher.decryptWithKey(tampered, key))

        // Legacy plaintext passthrough
        assertEquals("legacy-token", TokenCipher.decryptWithKey("legacy-token", key))
    }

    @Test
    fun intentSecurityHelperValidatesNonceUriAndLaunchReplay() {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val stamped = IntentSecurityHelper.stampInternalIntent(ctx, Intent(MainActivity.ACTION_QUICK_VOICE))
        assertTrue(IntentSecurityHelper.hasValidInternalNonce(ctx, stamped))

        val forged = Intent(MainActivity.ACTION_QUICK_VOICE).putExtra(IntentSecurityHelper.EXTRA_INTERNAL_NONCE, "forged")
        assertFalse(IntentSecurityHelper.hasValidInternalNonce(ctx, forged))
        assertFalse(IntentSecurityHelper.hasValidInternalNonce(ctx, Intent(MainActivity.ACTION_QUICK_VOICE)))

        val pkg = ctx.packageName
        assertTrue(IntentSecurityHelper.isSafeSharedImageUri(Uri.parse("content://com.android.providers.media.documents/1"), pkg))
        assertFalse(IntentSecurityHelper.isSafeSharedImageUri(Uri.parse("file:///data/user/0/$pkg/cache/captures/x.jpg"), pkg))
        assertFalse(IntentSecurityHelper.isSafeSharedImageUri(Uri.parse("content://$pkg.fileprovider/captures/x.jpg"), pkg))
        assertFalse(IntentSecurityHelper.isSafeSharedImageUri(Uri.parse("content://0@$pkg.fileprovider/downloads/secret.png"), pkg))
        assertFalse(IntentSecurityHelper.isSafeSharedImageUri(Uri.parse("content://10@$pkg.fileprovider/captures/x.jpg"), pkg))
        assertFalse(IntentSecurityHelper.isSafeSharedImageUri(Uri.parse("content://user@com.example.provider/1"), pkg))
        assertFalse(IntentSecurityHelper.isSafeSharedImageUri(Uri.parse("content:///missing-authority"), pkg))
        assertFalse(IntentSecurityHelper.isSafeSharedImageUri(Uri.parse("content://com.android.providers.media.documents/1"), ""))

        assertTrue(IntentSecurityHelper.shouldConsumeLaunchIntent(null, Intent(Intent.ACTION_MAIN)))
        assertFalse(IntentSecurityHelper.shouldConsumeLaunchIntent(Bundle(), Intent(Intent.ACTION_MAIN)))
        val fromHistory = Intent(Intent.ACTION_MAIN).addFlags(Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY)
        assertFalse(IntentSecurityHelper.shouldConsumeLaunchIntent(null, fromHistory))
    }

    @Test
    fun dynamicShortcutsCarryInternalNonceAndSpoofedReferrerIsRejected() {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        IntentSecurityHelper.publishDynamicShortcuts(ctx)
        val shortcutManager = ctx.getSystemService(ShortcutManager::class.java)
        assertNotNull(shortcutManager)
        val published = shortcutManager!!.dynamicShortcuts.associateBy { it.id }
        val voiceShortcut = published[IntentSecurityHelper.SHORTCUT_ID_QUICK_VOICE]
        val newSessionShortcut = published[IntentSecurityHelper.SHORTCUT_ID_NEW_SESSION]
        assertNotNull(voiceShortcut)
        assertNotNull(newSessionShortcut)
        assertTrue(IntentSecurityHelper.isTrustedShortcutCaller(ctx, voiceShortcut?.intent))
        assertTrue(IntentSecurityHelper.isTrustedShortcutCaller(ctx, newSessionShortcut?.intent))

        // Spoofed EXTRA_REFERRER without internal nonce MUST be rejected
        val spoofed = Intent(MainActivity.ACTION_QUICK_VOICE).apply {
            putExtra(Intent.EXTRA_REFERRER, Uri.parse("android-app://${ctx.packageName}"))
        }
        assertFalse(IntentSecurityHelper.isTrustedShortcutCaller(ctx, spoofed))
    }

    @Test
    fun dispatchIncomingIntentCatchesBadParcelableAndScrubsActivityIntent() {
        val controller = Robolectric.buildActivity(Activity::class.java).create()
        val activity = controller.get()
        val vm = RedstartViewModel(activity.application)
        val poisonedIntent = object : Intent(MainActivity.ACTION_QUICK_VOICE) {
            override fun getStringExtra(name: String?): String? {
                throw BadParcelableException("ClassNotFoundException when unmarshalling custom parcelable")
            }
        }
        activity.intent = poisonedIntent

        // Must not throw and must scrub activity.intent in finally
        IntentSecurityHelper.dispatchIncomingIntent(activity, poisonedIntent, vm)
        assertNotEquals(MainActivity.ACTION_QUICK_VOICE, activity.intent?.action)
        assertFalse(vm.state.value.pendingQuickVoice)
    }

    @Test
    fun pendingConnectActionCoordinatorDrainsMidConnectRequestsAndClearsOnSwitch() {
        val coord = PendingConnectActionCoordinator()
        // Disconnected and no connect in flight -> atomic START_CONNECT with action preserved
        assertEquals(
            PostConnectDispatch.START_CONNECT,
            coord.deferOrRunIfConnected(canRunNow = false, PendingPostConnectAction.StartNewSession("/repo/fresh")),
        )
        coord.markConnectStarted(epoch = 1L, clearPending = false)
        assertTrue(coord.isConnectInFlight())
        assertEquals(
            PendingPostConnectAction.StartNewSession("/repo/fresh"),
            coord.takePendingBeforeSessionOpen(epoch = 1L),
        )

        // Early action before session open is consumed by takePendingBeforeSessionOpen
        assertEquals(
            PostConnectDispatch.DEFERRED_TO_CONNECT,
            coord.deferOrRunIfConnected(canRunNow = true, PendingPostConnectAction.SelectSession("sess-A")),
        )
        assertEquals(
            PendingPostConnectAction.SelectSession("sess-A"),
            coord.takePendingBeforeSessionOpen(epoch = 1L),
        )

        // ForkSession stays deferred until finishConnectAndDrain (not consumed before session open)
        val forkTarget = SessionInfo(id = "sess-A", title = "A", cwd = "/repo")
        assertEquals(
            PostConnectDispatch.DEFERRED_TO_CONNECT,
            coord.deferOrRunIfConnected(canRunNow = true, PendingPostConnectAction.ForkSession(forkTarget)),
        )
        assertNull(coord.takePendingBeforeSessionOpen(epoch = 1L))
        val drained = coord.finishConnectAndDrain(epoch = 1L)
        assertEquals(PendingPostConnectAction.ForkSession(forkTarget), drained)
        assertFalse(coord.isConnectInFlight())

        // Now connected and idle -> runs immediately
        assertEquals(
            PostConnectDispatch.RUN_NOW,
            coord.deferOrRunIfConnected(canRunNow = true, PendingPostConnectAction.SelectSession("sess-B")),
        )

        // Host/agent switch clears stale pending action; stale epochs cannot regress connectEpoch
        coord.markConnectStarted(epoch = 2L, clearPending = false)
        assertEquals(
            PostConnectDispatch.DEFERRED_TO_CONNECT,
            coord.deferOrRunIfConnected(canRunNow = false, PendingPostConnectAction.SelectSession("old-host-sess")),
        )
        coord.markConnectStarted(epoch = 3L, clearPending = true)
        coord.markConnectStarted(epoch = 2L, clearPending = false) // stale epoch ignored
        assertNull(coord.takePendingBeforeSessionOpen(epoch = 3L))
        coord.finishConnectWithoutDrain(epoch = 2L)
        assertTrue(coord.isConnectInFlight())
        coord.finishConnectWithoutDrain(epoch = 3L)
        assertFalse(coord.isConnectInFlight())
    }

    @Test
    fun replayBufferCoordinatorAppliesBufferedInteractiveResolutionsToSnapshotCards() {
        val coordinator = ReplayBufferCoordinator()
        val state = MutableStateFlow(RedstartUiState(sessionId = "sess-A", isLoadingSession = true))

        coordinator.begin("sess-A")
        val syntheticPermHandle = 0x4000_0000_0000_0001uL
        // Resolution arrives over WebSocket while openSession() is still in-flight (cards not in replay items yet)
        coordinator.recordInteractiveResolved(state, "sess-A", "permission", "42")
        coordinator.recordInteractiveResolved(state, "sess-A", "permission", "\"perm-str\"", requestId = syntheticPermHandle)
        coordinator.recordInteractiveResolved(state, "sess-A", "elicitation", "\"el-7\"")
        coordinator.recordInteractiveResolved(state, "sess-A", "elicitation", "", elicitationId = "elic-by-id")
        coordinator.recordElicitationCompleted(state, "sess-A", "elic-url-9")

        val snap = SessionSnapshotUi(
            sessionId = "sess-A",
            loadedFromAgent = true,
            shortCircuited = false,
            replaySeq = 10L,
            items = listOf(
                TimelineItem.Permission("p-42", 42uL, "Run tests?", emptyList(), resolvedLabel = null),
                TimelineItem.Permission("p-str", syntheticPermHandle, "Run shell?", emptyList(), resolvedLabel = null),
                TimelineItem.Elicitation("el-7", "\"el-7\"", "form", "Pick option", resolvedLabel = null),
                TimelineItem.Elicitation("el-8", "\"el-8\"", "form", "Confirm", elicitationId = "elic-by-id", resolvedLabel = null),
                TimelineItem.Elicitation("el-9", "\"el-9\"", "url", "Sign in", elicitationId = "elic-url-9", resolvedLabel = null),
            ),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = null,
        )

        assertTrue(coordinator.commitSnapshot(state, "sess-A", snap) { true })
        val items = state.value.items
        assertEquals(5, items.size)
        assertEquals("Answered", (items[0] as TimelineItem.Permission).resolvedLabel)
        assertEquals("Answered", (items[1] as TimelineItem.Permission).resolvedLabel)
        assertEquals("Answered", (items[2] as TimelineItem.Elicitation).resolvedLabel)
        assertEquals("Answered", (items[3] as TimelineItem.Elicitation).resolvedLabel)
        assertEquals("Completed", (items[4] as TimelineItem.Elicitation).resolvedLabel)
    }

    @Test
    fun lanDiscoveryReleaseIsIdempotentAndSafeAfterStop() {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val discovery = LanDiscovery(ctx)
        discovery.start()
        discovery.stop()
        discovery.release()
        // Calling start/stop/release again after release must be safe no-ops
        discovery.start()
        discovery.stop()
        discovery.release()
        assertEquals(emptyList<DiscoveredLanHost>(), discovery.hosts.value)
    }

    @Test
    fun connectErrorReducerClearsGeneratingAndMarksDisconnected() {
        val cur = RedstartUiState(
            isConnected = true,
            isLoadingSession = true,
            isGenerating = true,
            activityLabel = "Thinking…",
        )
        val savedHostErr = SessionLifecycleReducers.applyConnectError(
            current = cur,
            vpnActive = true,
            missingTailscale = false,
            isAutoReconnect = false,
            errorText = "bad cwd",
        )
        assertFalse(savedHostErr.isConnected)
        assertFalse(savedHostErr.isLoadingSession)
        assertFalse(savedHostErr.isGenerating)
        assertNull(savedHostErr.activityLabel)
        assertEquals("Connection failed", savedHostErr.connectionState)
        assertEquals("bad cwd", savedHostErr.errorDialogMessage)
        assertFalse(savedHostErr.showConnectionEditor)

        val quietStartupErr = SessionLifecycleReducers.applyConnectError(
            current = cur.copy(errorDialogMessage = "stale async connect error"),
            vpnActive = true,
            missingTailscale = false,
            isAutoReconnect = false,
            errorText = "network waking up",
            quietFailure = true,
        )
        assertEquals("Disconnected", quietStartupErr.connectionState)
        assertNull(quietStartupErr.errorDialogMessage)
        assertFalse(quietStartupErr.showConnectionEditor)

        val settingsSubmitErr = SessionLifecycleReducers.applyConnectError(
            current = cur,
            vpnActive = true,
            missingTailscale = false,
            isAutoReconnect = false,
            errorText = "bad url",
            openEditorOnFailure = true,
        )
        assertEquals("Connection failed", settingsSubmitErr.connectionState)
        assertEquals("bad url", settingsSubmitErr.errorDialogMessage)
        assertTrue(settingsSubmitErr.showConnectionEditor)
    }

    @Test
    fun quickApprovePrefersAllowOnceAndOmitsWhenNoAllowOption() {
        val allowAlways = PermissionOption("opt-always", "Allow always", "allow_always")
        val allowOnce = PermissionOption("opt-once", "Allow once", "allow_once")
        val deny = PermissionOption("opt-deny", "Deny", "reject_once")

        assertEquals(
            "opt-once",
            ElicitationStateReducers.selectQuickApproveOption(listOf(allowAlways, allowOnce, deny))?.optionId,
        )
        assertNull(ElicitationStateReducers.selectQuickApproveOption(listOf(deny)))
        assertNull(ElicitationStateReducers.selectQuickApproveOption(emptyList()))
    }

    @Test
    fun upsertPermissionAndElicitationDeduplicateAndPreserveResolvedLabel() {
        val list = mutableListOf<TimelineItem>(
            TimelineItem.Permission("p-42", 42uL, "Run cmd", emptyList(), resolvedLabel = "Allow once"),
            TimelineItem.Elicitation("el-7", "7", "form", "Q", resolvedLabel = "Submitted"),
        )
        ElicitationStateReducers.upsertPermissionItem(
            list,
            TimelineItem.Permission("p-42-new", 42uL, "Run cmd updated", emptyList(), resolvedLabel = null),
        )
        ElicitationStateReducers.upsertElicitationItem(
            list,
            TimelineItem.Elicitation("el-7-new", "7", "form", "Q updated", resolvedLabel = null),
        )
        assertEquals(2, list.size)
        val perm = list[0] as TimelineItem.Permission
        assertEquals("p-42", perm.id)
        assertEquals("Allow once", perm.resolvedLabel)
        val elicit = list[1] as TimelineItem.Elicitation
        assertEquals("el-7", elicit.id)
        assertEquals("Submitted", elicit.resolvedLabel)
    }

    @Test
    fun ongoingNotificationIsPrivateAndRequiresAuthForStopAction() {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val notif = RedstartNotifications.buildOngoingTurnNotification(ctx, "My Repo", "Thinking…", showStopAction = true)
        assertEquals(Notification.VISIBILITY_PRIVATE, notif.visibility)
        assertNotNull(notif.publicVersion)
        val action = NotificationCompat.getAction(notif, 0)
        assertNotNull(action)
        assertTrue(action?.isAuthenticationRequired == true)
    }

    @Test
    fun lanDiscoveryRejectsCleartextUserinfoAndControlChars() {
        val valid = LanDiscovery.parseDiscoveredHost(
            rawUrl = "wss://box.tail12345.ts.net:8444/acp",
            rawName = "My Box",
            fallbackServiceName = "fallback",
            rawCwd = "/home/user/repo",
        )
        assertEquals("wss://box.tail12345.ts.net:8444/acp", valid?.url)
        assertEquals("My Box", valid?.name)
        assertEquals("/home/user/repo", valid?.cwd)

        assertNull(LanDiscovery.parseDiscoveredHost("ws://127.0.0.1:9123/acp", "Local", null, null))
        assertNull(LanDiscovery.parseDiscoveredHost("wss://user:pass@box.ts.net/acp", "Bad", null, null))
        assertNull(LanDiscovery.parseDiscoveredHost("wss://box.ts.net/\u202Eacp", "Bad", null, null))

        val sanitized = LanDiscovery.parseDiscoveredHost(
            rawUrl = "wss://box.ts.net/acp",
            rawName = "Safe\u202EName",
            fallbackServiceName = null,
            rawCwd = "/bad\u0000cwd",
        )
        assertEquals("SafeName", sanitized?.name)
        assertNull(sanitized?.cwd)
    }

    @Test
    fun ttsUtteranceTrackerIgnoresStaleOnStopAfterStopSpeaking() {
        val tracker = TtsUtteranceTracker()
        tracker.register("u-1")
        // stopSpeaking clears old utterances before enqueueing new message
        tracker.clear()
        tracker.register("u-2")
        tracker.register("u-3")

        // Delayed onStop for u-1 must NOT decrement/empty tracker
        assertFalse(tracker.complete("u-1"))
        assertFalse(tracker.isEmpty())
        assertFalse(tracker.complete("u-2"))
        assertFalse(tracker.isEmpty())
        assertTrue(tracker.complete("u-3"))
        assertTrue(tracker.isEmpty())
    }

    @Test
    fun replayBufferCoordinatorAtomicallyCommitsAndRejectsStaleOrCrossSessionWrites() {
        val coordinator = ReplayBufferCoordinator()
        val state = MutableStateFlow(RedstartUiState(sessionId = "sess-A", isLoadingSession = true))

        coordinator.begin("sess-A")
        coordinator.mutateTimeline(
            state = state,
            eventSessionId = "sess-A",
            mutator = { it.add(TimelineItem.Chat("a-live", "Agent", "live delta")) },
        )
        val snapA = SessionSnapshotUi(
            sessionId = "sess-A",
            loadedFromAgent = true,
            shortCircuited = false,
            replaySeq = 1L,
            items = listOf(TimelineItem.Chat("u-1", "You", "hi")),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = null,
        )
        // Stale generation cannot commit or steal buffer
        assertFalse(coordinator.commitSnapshot(state, "sess-A", snapA) { false })
        assertTrue(coordinator.isBuffering)

        // Current generation commits snapshot + buffered live delta atomically
        assertTrue(coordinator.commitSnapshot(state, "sess-A", snapA) { true })
        assertFalse(coordinator.isBuffering)
        assertEquals(2, state.value.items.size)

        // Cross-session event after replay ends is rejected
        coordinator.mutateTimeline(
            state = state,
            eventSessionId = "sess-B",
            mutator = { it.add(TimelineItem.Chat("b-1", "Agent", "wrong session")) },
        )
        assertEquals(2, state.value.items.size)
    }

    @Test
    fun sessionSearchIndexHandlesPostCloseCallsSafely() {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val idx = SessionSearchIndex(ctx)
        idx.indexSessionMessages("s-1", listOf("You" to "hello world"))
        idx.close()
        // Must not throw IllegalStateException when IO work finishes after onCleared()
        idx.indexSessionMessages("s-2", listOf("You" to "after close"))
        assertEquals(emptyMap<String, String>(), idx.search("hello"))
        assertEquals(emptySet<String>(), idx.getIndexedSessionIds())
    }

    @Test
    fun turnServiceRefusesBackgroundColdStartWhenNotInForeground() {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val prevFg = TurnActionBridge.isAppInForeground
        try {
            RedstartTurnService.stop(ctx)
            assertFalse(RedstartTurnService.isActive())
            TurnActionBridge.isAppInForeground = false
            assertFalse(RedstartTurnService.startOrUpdate(ctx, "Repo", "Thinking…", showStopAction = true))
            assertFalse(RedstartTurnService.isActive())
        } finally {
            TurnActionBridge.isAppInForeground = prevFg
        }
    }

    @Test
    fun replayBufferBeginIfCurrentRefusesStaleConnectOverwriteAndPreservesNewSession() {
        val coordinator = ReplayBufferCoordinator()
        val state = MutableStateFlow(
            RedstartUiState(
                sessionId = "sess-B",
                isLoadingSession = false,
                items = listOf(TimelineItem.Chat("b-1", "Agent", "Session B message")),
            ),
        )
        coordinator.begin("sess-B")
        coordinator.mutateTimeline(state, "sess-B", mutator = { it.add(TimelineItem.Chat("b-2", "Agent", "buffered B")) })

        // Stale connect() must NOT overwrite Session B's replay buffer or _state
        val began = coordinator.beginIfCurrent(
            targetSessionId = "sess-A",
            state = state,
            isStillCurrent = { false },
        ) { cur ->
            cur.copy(sessionId = "sess-A", isLoadingSession = true, items = emptyList())
        }
        assertFalse(began)
        assertEquals("sess-B", state.value.sessionId)
        assertFalse(state.value.isLoadingSession)
        assertEquals(1, state.value.items.size)
        assertTrue(coordinator.isBuffering)

        // Session B's buffered delta is still intact and commits cleanly
        val snapB = SessionSnapshotUi(
            sessionId = "sess-B",
            loadedFromAgent = true,
            shortCircuited = false,
            replaySeq = 2L,
            items = listOf(TimelineItem.Chat("b-1", "Agent", "Session B message")),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = null,
        )
        assertTrue(coordinator.commitSnapshot(state, "sess-B", snapB) { true })
        assertEquals("sess-B", state.value.sessionId)
        assertEquals(1, state.value.items.size)
        assertTrue((state.value.items[0] as TimelineItem.Chat).body.contains("buffered B"))
    }

    @Test
    fun replayBufferAppliesBufferedTurnFinishedOverStaleActiveTurnSnapshotAndClearsOnNewDelta() {
        val coordinator = ReplayBufferCoordinator()
        val activeTurn = ActiveTurnUi("agy", "sess-A", "Thinking…", 1L)
        val state = MutableStateFlow(
            RedstartUiState(
                sessionId = "sess-A",
                isLoadingSession = true,
                activeTurns = mapOf("sess-A" to activeTurn),
            ),
        )

        coordinator.begin("sess-A")
        assertTrue(coordinator.recordTurnFinishedIfBuffering("sess-A", "end_turn"))

        val staleActiveSnap = SessionSnapshotUi(
            sessionId = "sess-A",
            loadedFromAgent = true,
            shortCircuited = false,
            replaySeq = 5L,
            items = listOf(TimelineItem.Chat("a-1", "Agent", "Done")),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = activeTurn,
        )
        assertTrue(coordinator.commitSnapshot(state, "sess-A", staleActiveSnap) { true })
        assertFalse(state.value.isLoadingSession)
        assertFalse(state.value.isGenerating)
        assertNull(state.value.activityLabel)
        assertFalse(state.value.activeTurns.containsKey("sess-A"))

        // If a new turn starts (live delta arrives) after TurnFinished while still buffering, keep generating
        state.value = RedstartUiState(sessionId = "sess-A", isLoadingSession = true)
        coordinator.begin("sess-A")
        assertTrue(coordinator.recordTurnFinishedIfBuffering("sess-A", "end_turn"))
        coordinator.mutateTimeline(
            state = state,
            eventSessionId = "sess-A",
            clearsBufferedTurnFinished = true,
            mutator = { it.add(TimelineItem.Chat("a-2", "Agent", "New turn text")) },
        )
        assertTrue(coordinator.commitSnapshot(state, "sess-A", staleActiveSnap) { true })
        assertTrue(state.value.isGenerating)
    }

    @Test
    fun clientConnectionHolderEpochLiveTracksDisconnectEpochChangeAndClear() {
        val holder = ClientConnectionHolder()
        val epoch = AtomicLong(10L)

        assertTrue(holder.isEpochLive(10L, epoch::get))
        holder.markEpochDisconnected(10L)
        assertFalse(holder.isEpochLive(10L, epoch::get))
        holder.clearEpochDisconnected(10L)
        assertTrue(holder.isEpochLive(10L, epoch::get))

        epoch.set(11L)
        assertFalse(holder.isEpochLive(10L, epoch::get))
        assertTrue(holder.isEpochLive(11L, epoch::get))

        holder.markCleared()
        assertFalse(holder.isEpochLive(11L, epoch::get))
    }

    @Test
    fun autoReconnectCoordinatorDeduplicatesConcurrentSchedulesAndHonorsCancelAndRelease() {
        val dispatcher = StandardTestDispatcher()
        val scope = CoroutineScope(SupervisorJob() + dispatcher)
        val coordinator = AutoReconnectCoordinator(dispatcher = dispatcher)
        try {
            val scheduledCount = AtomicInteger(0)
            val startGate = CountDownLatch(1)
            val threads = (1..8).map {
                Thread {
                    startGate.await(2, TimeUnit.SECONDS)
                    if (coordinator.schedule(scope, canSchedule = { true }, canFire = { true }, onTrigger = {})) {
                        scheduledCount.incrementAndGet()
                    }
                }
            }
            threads.forEach { it.start() }
            startGate.countDown()
            threads.forEach { it.join() }

            assertEquals(1, scheduledCount.get())
            assertEquals(1, coordinator.currentAttemptForTest())
            assertTrue(coordinator.isScheduled())

            coordinator.cancel(resetAttempts = true)
            assertFalse(coordinator.isScheduled())
            assertEquals(0, coordinator.currentAttemptForTest())

            coordinator.release()
            assertFalse(coordinator.schedule(scope, canSchedule = { true }, canFire = { true }, onTrigger = {}))
        } finally {
            coordinator.release()
            scope.cancel()
        }
    }

    @Test
    fun turnServiceUpdateIfRunningNeverResurrectsAfterStopAndClearsNotification() {
        val ctx = ApplicationProvider.getApplicationContext<Context>()
        val prevFg = TurnActionBridge.isAppInForeground
        val controller = Robolectric.buildService(RedstartTurnService::class.java)
        try {
            TurnActionBridge.isAppInForeground = true
            RedstartNotifications.ensureChannels(ctx)
            val startIntent = Intent(ctx, RedstartTurnService::class.java).apply {
                putExtra("extra_title", "Repo")
                putExtra("extra_status", "Thinking…")
            }
            // Start service through startOrUpdate -> onCreate -> onStartCommand
            RedstartTurnService.startOrUpdate(ctx, "Repo", "Thinking…", showStopAction = true)
            controller.create().startCommand(0, 1)
            // Ensure service stays running via onStartCommand with intent
            controller.get().onStartCommand(startIntent, 0, 2)
            assertTrue(RedstartTurnService.isActive())
            assertTrue(RedstartTurnService.updateIfRunning(ctx, "Repo", "Responding…"))

            // Stop from a background thread so stopRunnable is queued on mainHandler
            val stoppedOnBg = CountDownLatch(1)
            Thread {
                RedstartTurnService.stop(ctx)
                stoppedOnBg.countDown()
            }.start()
            assertTrue(stoppedOnBg.await(2, TimeUnit.SECONDS))

            // Late streaming callback racing BEFORE mainHandler executes stopRunnable must NOT resurrect FGS
            assertFalse(RedstartTurnService.updateIfRunning(ctx, "Repo", "Late delta…"))

            // Drain main looper: stopRunnable stops the service and clears ONGOING_NOTIFICATION_ID
            Shadows.shadowOf(Looper.getMainLooper()).idle()
            assertFalse(RedstartTurnService.isActive())
            val nm = ctx.getSystemService(NotificationManager::class.java)
            val shadowNm = Shadows.shadowOf(nm)
            assertNull(shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID))

            // Post-stop passive update must not post a zombie ongoing notification
            assertFalse(RedstartTurnService.updateIfRunning(ctx, "Repo", "Zombie…"))
            Shadows.shadowOf(Looper.getMainLooper()).idle()
            assertNull(shadowNm.getNotification(RedstartNotifications.ONGOING_NOTIFICATION_ID))
        } finally {
            controller.destroy()
            RedstartTurnService.stop(ctx)
            Shadows.shadowOf(Looper.getMainLooper()).idle()
            TurnActionBridge.isAppInForeground = prevFg
        }
    }

    @Test
    fun revertPermissionResolutionUnlocksCardAndPreventsSilentSnapshotSuppression() {
        val perm1 = TimelineItem.Permission("p-1", 1uL, "Run build?", emptyList(), resolvedLabel = "Allow once")
        val perm2 = TimelineItem.Permission("p-2", 2uL, "Other", emptyList(), resolvedLabel = "Approved")
        val resolvedState = RedstartUiState(
            sessionId = "sess-A",
            items = listOf(perm1, perm2),
            isGenerating = true,
            activityLabel = "Working…",
        )

        val reverted = ElicitationStateReducers.revertPermissionResolution(
            current = resolvedState,
            requestId = 1uL,
            errorBanner = "Failed sending permission response: Not connected to server",
        )
        assertNull((reverted.items[0] as TimelineItem.Permission).resolvedLabel)
        assertEquals("Approved", (reverted.items[1] as TimelineItem.Permission).resolvedLabel)
        assertEquals("Waiting for input…", reverted.activityLabel)
        assertEquals("Failed sending permission response: Not connected to server", reverted.bannerMessage)

        // Subsequent silent snapshot refresh keeps perm1 unresolved so the user can retry
        val snap = SessionSnapshotUi(
            sessionId = "sess-A",
            loadedFromAgent = true,
            shortCircuited = false,
            replaySeq = 3L,
            items = listOf(
                TimelineItem.Permission("p-1", 1uL, "Run build?", emptyList(), resolvedLabel = null),
                TimelineItem.Permission("p-2", 2uL, "Other", emptyList(), resolvedLabel = null),
            ),
            plan = emptyList(),
            configOptions = emptyList(),
            activeTurn = ActiveTurnUi("agy", "sess-A", "Waiting…", 1L),
        )
        val afterRefresh = SessionForegroundSync.applySilentSnapshot(reverted, snap, hasLocalPrompt = false)
        assertNull((afterRefresh.items[0] as TimelineItem.Permission).resolvedLabel)
        assertEquals("Approved", (afterRefresh.items[1] as TimelineItem.Permission).resolvedLabel)
    }
}
