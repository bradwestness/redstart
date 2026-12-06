package cc.westness.redstart

import android.os.SystemClock
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import uniffi.redstart_core.PermissionOption

private const val BARGE_IN_EARCON_SUPPRESS_MS = 350L
private const val SCREEN_ONLY_PULL_OVER_PROMPT = "Handle this on screen when it's safe to pull over."

internal data class DrivingModeV2Callbacks(
    val isAppInForeground: () -> Boolean,
    val hasRecordAudioPermission: () -> Boolean,
    val hasActiveSpeech: () -> Boolean,
    val isSpeechCancelPending: () -> Boolean = { false },
    val onStartListening: () -> Unit,
    val onCancelListening: () -> Unit,
    val onStopSpeaking: () -> Unit,
    val onStopElicitationSpeech: () -> Unit = onStopSpeaking,
    val onSpeakElicitation: (String) -> Unit,
    val onCancelTurn: () -> Unit,
    val onResolvePermission: (ULong, PermissionOption?, Map<String, String>) -> Unit,
    val onResolveElicitation: (String, String, String?) -> Unit,
    val onScheduleRelistenForElicitation: () -> Unit,
)

/**
 * Orchestrates Driving Mode v2 capabilities:
 * - Subtle audio earcons for listening, sent, thinking, interrupted, and needs-input states
 * - Acoustic-echo-cancelled voice barge-in during agent speech/generation
 * - Hands-free spoken permissions & single-choice elicitations with safe screen-only fallback
 */
internal class DrivingModeV2Engine(
    private val state: MutableStateFlow<RedstartUiState>,
    private val earcons: DrivingEarconSink,
    private val bargeIn: DrivingBargeInController,
    private val callbacks: DrivingModeV2Callbacks,
) {
    // Lock ordering invariant: announceLock -> bargeInLock -> tracker's internal lock.
    private val announceLock = Any()
    private val bargeInLock = Any()
    private val tracker = DrivingInteractiveStateTracker()
    private var wasSpeaking: Boolean = false
    @Volatile private var lastBargeInAtMs: Long = 0L
    private val handoffDepth = AtomicInteger(0)
    private val announcingPromptDepth = AtomicInteger(0)

    fun onEnterDrivingMode() {
        val cur = state.value
        tracker.resetForSession(cur.sessionId)
        if (hasUnresolvedInteractiveItem(cur.items)) {
            onInteractiveItemsChanged(cur.items, cur.sessionId)
        } else {
            syncBargeInState()
        }
    }

    fun onExitDrivingMode() {
        stopBargeInLocked()
        tracker.resetForSession(null)
    }

    fun onSessionContextReset() {
        stopBargeInLocked()
        tracker.resetForSession(null)
    }

    fun clearAnnouncedInteractiveItem() = tracker.clearAnnouncement()

    fun onPauseChanged(paused: Boolean) {
        if (paused) {
            stopBargeInLocked()
            tracker.markPaused()
            return
        }
        val cur = state.value
        when {
            !cur.isDrivingMode -> syncBargeInState()
            tracker.tryResumeAwaitingAnswerOnUnpause(cur) -> {
                syncBargeInState()
                callbacks.onScheduleRelistenForElicitation()
            }
            hasUnresolvedInteractiveItem(cur.items) -> onInteractiveItemsChanged(cur.items, cur.sessionId)
            else -> syncBargeInState()
        }
    }

    fun onAppLifecycleChanged(paused: Boolean) {
        if (paused) {
            stopBargeInLocked()
            if (tracker.clearAnnouncementForLifecyclePause()) {
                callbacks.onStopElicitationSpeech()
            }
            return
        }
        val cur = state.value
        if (cur.isDrivingMode) {
            onInteractiveItemsChanged(cur.items, cur.sessionId)
        }
    }

    /**
     * Suppresses barge-in re-arming during multi-step transitions into [android.speech.SpeechRecognizer]
     * (such as barge-in or tap-to-interrupt TTS) so intermediate stopSpeaking() calls never re-spawn AudioRecord.
     */
    fun runListeningHandoff(block: () -> Unit) {
        handoffDepth.incrementAndGet()
        stopBargeInLocked()
        try {
            block()
        } finally {
            if (handoffDepth.decrementAndGet() == 0 && !state.value.isListening && !state.value.isRecordingAudioClip) {
                syncBargeInState()
            }
        }
    }

    /**
     * Synchronously stops any active barge-in [android.media.AudioRecord] BEFORE [android.speech.SpeechRecognizer]
     * claims the microphone, binds listening to the current elicitation generation, and plays the listening earcon.
     */
    fun prepareForListening() {
        stopBargeInLocked()
        val cur = state.value
        tracker.onPrepareForListening(cur, callbacks.isAppInForeground())
        val now = SystemClock.uptimeMillis()
        val recentBargeIn = lastBargeInAtMs > 0L && (now - lastBargeInAtMs) < BARGE_IN_EARCON_SUPPRESS_MS
        if (cur.isDrivingMode && !recentBargeIn) {
            earcons.play(DrivingEarcon.LISTENING)
        }
    }

    fun onSpeechPlaybackStarted() {
        synchronized(bargeInLock) {
            if (bargeIn.isMonitoring) bargeIn.rearmOnsetGrace()
        }
    }

    fun announceUnannouncedInteractiveIfNeeded(): Boolean {
        val cur = state.value
        if (!cur.isDrivingMode || !callbacks.isAppInForeground() || !cur.isConnected ||
            cur.sessionId == null || cur.isHardIncompatibleHost()
        ) {
            return false
        }
        if (cur.isListening || cur.isRecordingAudioClip || cur.isSpeaking) return false
        if (!hasUnresolvedInteractiveItem(cur.items)) return false
        if (tracker.hasAnnouncedActivePlanForLatest(cur.items, cur.sessionId)) return false
        if (cur.drivingModePaused) {
            state.update { if (it.isDrivingMode && it.drivingModePaused) it.copy(drivingModePaused = false) else it }
        }
        onInteractiveItemsChanged(state.value.items, state.value.sessionId)
        return true
    }

    fun onPromptDispatched() {
        if (state.value.isDrivingMode) earcons.play(DrivingEarcon.SENT)
    }

    fun onTurnStarted() {
        if (state.value.isDrivingMode) earcons.play(DrivingEarcon.THINKING)
        syncBargeInState()
    }

    fun onSpeechDrained(): Boolean {
        val shouldRelisten = tracker.onSpeechDrained(state.value)
        syncBargeInState()
        return shouldRelisten
    }

    fun shouldAutoRelistenForVoiceElicitation(items: List<TimelineItem>): Boolean =
        tracker.shouldAutoRelisten(state.value, items)

    fun isScreenOnlyItemBlocking(
        items: List<TimelineItem>,
        sessionId: String? = state.value.sessionId,
    ): Boolean = tracker.isScreenOnlyBlocking(items, sessionId)

    fun blockIfScreenOnly(
        items: List<TimelineItem>,
        sessionId: String? = state.value.sessionId,
    ): Boolean {
        if (!state.value.isDrivingMode || !tracker.isScreenOnlyBlocking(items, sessionId)) return false
        stopBargeInLocked()
        if (callbacks.isAppInForeground()) {
            synchronized(announceLock) {
                if (state.value.isDrivingMode && callbacks.isAppInForeground() &&
                    tracker.isScreenOnlyBlocking(state.value.items, state.value.sessionId)
                ) {
                    earcons.play(DrivingEarcon.SCREEN_ONLY)
                    callbacks.onSpeakElicitation(SCREEN_ONLY_PULL_OVER_PROMPT)
                }
            }
        }
        return true
    }

    fun onInteractiveItemsChanged(items: List<TimelineItem>, sessionId: String?) {
        val cur = state.value
        if (!cur.isDrivingMode) {
            tracker.clearAnnouncement()
            return
        }
        when (val action = tracker.computeInteractiveChange(cur, items, sessionId, callbacks.isAppInForeground())) {
            InteractiveChangeAction.NoOp -> syncBargeInState()
            is InteractiveChangeAction.Cleared -> {
                if (action.wasSpeakingPrompt) callbacks.onStopElicitationSpeech()
                if (action.wasActiveElicitation && cur.isListening && cur.partialTranscript.isBlank()) {
                    callbacks.onCancelListening()
                }
                syncBargeInState()
            }
            is InteractiveChangeAction.Announce -> announceInteractivePlan(action.plan, action.planGen)
        }
    }

    /**
     * Intercepts a finalized voice transcript when Driving Mode is awaiting a spoken answer for
     * an unresolved permission or single-choice elicitation (or blocking a ScreenOnly item).
     * Returns `true` if consumed so it never falls through to chat prompt dispatch.
     */
    fun tryConsumeSpokenAnswer(transcript: String, items: List<TimelineItem>): Boolean {
        val cur = state.value
        if (!cur.isDrivingMode) return false
        if (tracker.isScreenOnlyBlocking(items, cur.sessionId)) {
            blockIfScreenOnly(items, cur.sessionId)
            return true
        }
        val ready = when (val lookup = tracker.lookupPlanForSpokenAnswer(cur, items)) {
            SpokenAnswerLookup.NotApplicable -> return false
            SpokenAnswerLookup.UnannouncedPending -> {
                onInteractiveItemsChanged(items, cur.sessionId)
                return true
            }
            SpokenAnswerLookup.DropStale -> return true
            is SpokenAnswerLookup.Ready -> lookup
        }
        val parsed = DrivingVoiceElicitation.parseVoiceAnswer(ready.plan, transcript)
        return applyParsedVoiceAnswer(ready.plan, ready.planGen, parsed)
    }

    fun syncBargeInState() {
        val handoffActive = handoffDepth.get() > 0
        val announcingPrompt = announcingPromptDepth.get() > 0
        val shouldRecover = tracker.recoverDroppedSpeechIfNeeded(
            cur = state.value,
            hasActiveSpeech = callbacks.hasActiveSpeech(),
            handoffInProgress = handoffActive,
            announcingPrompt = announcingPrompt,
        )
        if (shouldRecover) {
            callbacks.onScheduleRelistenForElicitation()
        }
        synchronized(bargeInLock) {
            val cur = state.value
            val shouldMonitor = shouldMonitorBargeIn(cur, handoffActive, announcingPrompt)
            val speakingNow = cur.isSpeaking
            val speakingStarted = speakingNow && !wasSpeaking
            wasSpeaking = speakingNow
            if (shouldMonitor) {
                if (!bargeIn.isMonitoring) {
                    bargeIn.start(::handleBargeInDetected)
                } else if (speakingStarted) {
                    bargeIn.rearmOnsetGrace()
                }
            } else if (bargeIn.isMonitoring) {
                bargeIn.stop()
            }
        }
    }

    private fun shouldMonitorBargeIn(
        cur: RedstartUiState,
        handoffActive: Boolean,
        announcingPrompt: Boolean,
    ): Boolean = !handoffActive &&
        !announcingPrompt &&
        isDrivingSessionReady(cur) &&
        callbacks.hasRecordAudioPermission() &&
        isMicFreeForBargeIn(cur) &&
        (cur.isSpeaking || cur.isGenerating) &&
        !tracker.isAwaitingVoiceAnswerSilently(cur) &&
        !tracker.isScreenOnlyBlocking(cur.items, cur.sessionId)

    fun handleBargeInDetected() {
        val cur = state.value
        if (!isDrivingSessionReady(cur) || !isMicFreeForBargeIn(cur)) return
        if (tracker.isScreenOnlyBlocking(cur.items, cur.sessionId)) return
        lastBargeInAtMs = SystemClock.uptimeMillis()
        val interruptingElicitation = tracker.markBargeInIfInterruptingElicitation(cur)
        runListeningHandoff {
            callbacks.onStopSpeaking()
            if (!interruptingElicitation && cur.isGenerating) {
                callbacks.onCancelTurn()
            }
            earcons.play(DrivingEarcon.INTERRUPTED)
            state.update { if (it.isDrivingMode && it.drivingModePaused) it.copy(drivingModePaused = false) else it }
            callbacks.onStartListening()
        }
    }

    fun release() {
        synchronized(bargeInLock) {
            wasSpeaking = false
            bargeIn.release()
        }
        earcons.release()
        tracker.resetForSession(null)
    }

    private fun announceInteractivePlan(plan: DrivingInteractivePlan, planGen: Long) {
        val relistenIfSilent = plan !is DrivingInteractivePlan.ScreenOnly
        val emitted = synchronized(announceLock) {
            if (!tracker.isPlanCurrentForAnnouncement(state.value, planGen, callbacks.isAppInForeground())) {
                return@synchronized false
            }
            announcingPromptDepth.incrementAndGet()
            try {
                stopBargeInLocked()
                callbacks.onCancelListening()
                if (!tracker.isPlanCurrentForAnnouncement(state.value, planGen, callbacks.isAppInForeground())) {
                    return@synchronized false
                }
                val earcon = if (plan is DrivingInteractivePlan.ScreenOnly) {
                    DrivingEarcon.SCREEN_ONLY
                } else {
                    DrivingEarcon.NEEDS_INPUT
                }
                earcons.play(earcon)
                callbacks.onSpeakElicitation(DrivingVoiceElicitation.formatSpokenPrompt(plan))
                if (!tracker.isPlanCurrentForAnnouncement(state.value, planGen, callbacks.isAppInForeground())) {
                    callbacks.onStopElicitationSpeech()
                    return@synchronized false
                }
                true
            } finally {
                announcingPromptDepth.decrementAndGet()
            }
        }
        if (emitted) {
            finishElicitationSpeechStart(planGen, relistenIfSilent)
        } else {
            tracker.clearPlanIfGen(planGen)
            syncBargeInState()
        }
    }

    private fun applyParsedVoiceAnswer(
        plan: DrivingInteractivePlan,
        planGen: Long,
        parsed: DrivingVoiceAnswer,
    ): Boolean {
        val cur = state.value
        when (parsed) {
            is DrivingVoiceAnswer.ResolvePermission -> {
                if (!tracker.markPlanResolved(plan.itemKey, planGen, cur)) {
                    onInteractiveItemsChanged(state.value.items, state.value.sessionId)
                    return true
                }
                earcons.play(DrivingEarcon.CONFIRMED)
                callbacks.onResolvePermission(parsed.requestId, parsed.option, parsed.answers)
                onInteractiveItemsChanged(state.value.items, state.value.sessionId)
            }
            is DrivingVoiceAnswer.ResolveElicitation -> {
                if (!tracker.markPlanResolved(plan.itemKey, planGen, cur)) {
                    onInteractiveItemsChanged(state.value.items, state.value.sessionId)
                    return true
                }
                earcons.play(DrivingEarcon.CONFIRMED)
                callbacks.onResolveElicitation(parsed.requestIdJson, parsed.action, parsed.contentJson)
                onInteractiveItemsChanged(state.value.items, state.value.sessionId)
            }
            DrivingVoiceAnswer.RepeatPrompt -> {
                val repeatGen = tracker.markRepeatPrompt(plan.itemKey, planGen, cur)
                if (repeatGen == null) {
                    onInteractiveItemsChanged(state.value.items, state.value.sessionId)
                    return true
                }
                speakElicitationAndSync(repeatGen, DrivingVoiceElicitation.formatSpokenPrompt(plan), relistenIfSilent = true)
            }
            DrivingVoiceAnswer.Unrecognized -> handleUnrecognizedVoiceAnswer(plan, planGen)
        }
        return true
    }

    private fun handleUnrecognizedVoiceAnswer(plan: DrivingInteractivePlan, planGen: Long) {
        val outcome = tracker.recordUnrecognizedAnswer(plan.itemKey, planGen, state.value)
        if (outcome == null) {
            onInteractiveItemsChanged(state.value.items, state.value.sessionId)
            return
        }
        if (outcome.demotedToScreenOnly) {
            synchronized(announceLock) {
                if (!tracker.isPlanCurrentForAnnouncement(state.value, outcome.planGen, callbacks.isAppInForeground())) {
                    return@synchronized
                }
                stopBargeInLocked()
                if (!tracker.isPlanCurrentForAnnouncement(state.value, outcome.planGen, callbacks.isAppInForeground())) {
                    return@synchronized
                }
                earcons.play(DrivingEarcon.SCREEN_ONLY)
                callbacks.onSpeakElicitation(SCREEN_ONLY_PULL_OVER_PROMPT)
                if (!tracker.isPlanCurrentForAnnouncement(state.value, outcome.planGen, callbacks.isAppInForeground())) {
                    callbacks.onStopElicitationSpeech()
                }
            }
            syncBargeInState()
            return
        }
        speakElicitationAndSync(outcome.planGen, DrivingVoiceElicitation.formatRetryHint(plan), relistenIfSilent = true)
    }

    private fun speakElicitationAndSync(planGen: Long, text: String, relistenIfSilent: Boolean) {
        val emitted = synchronized(announceLock) {
            if (!tracker.isPlanCurrentForAnnouncement(state.value, planGen, callbacks.isAppInForeground())) {
                return@synchronized false
            }
            announcingPromptDepth.incrementAndGet()
            try {
                callbacks.onSpeakElicitation(text)
                if (!tracker.isPlanCurrentForAnnouncement(state.value, planGen, callbacks.isAppInForeground())) {
                    callbacks.onStopElicitationSpeech()
                    return@synchronized false
                }
                true
            } finally {
                announcingPromptDepth.decrementAndGet()
            }
        }
        if (emitted) {
            finishElicitationSpeechStart(planGen, relistenIfSilent)
        } else {
            tracker.clearPlanIfGen(planGen)
            syncBargeInState()
        }
    }

    private fun finishElicitationSpeechStart(planGen: Long, relistenIfSilent: Boolean) {
        val cur = state.value
        val hasSpeech = callbacks.hasActiveSpeech()
        val stillCurrent = if (relistenIfSilent) {
            tracker.setSpeakingPrompt(planGen, cur, callbacks.isAppInForeground(), hasSpeech)
        } else {
            tracker.isPlanCurrentForAnnouncement(cur, planGen, callbacks.isAppInForeground())
        }
        if (!stillCurrent) {
            tracker.clearPlanIfGen(planGen)
            syncBargeInState()
            return
        }
        if (relistenIfSilent && !hasSpeech) {
            callbacks.onScheduleRelistenForElicitation()
        } else {
            synchronized(bargeInLock) {
                if (bargeIn.isMonitoring) bargeIn.rearmOnsetGrace()
            }
            syncBargeInState()
        }
    }

    private fun stopBargeInLocked() {
        synchronized(bargeInLock) {
            wasSpeaking = false
            bargeIn.stop()
        }
    }

    private fun isDrivingSessionReady(cur: RedstartUiState): Boolean =
        cur.isDrivingMode &&
            !cur.drivingModePaused &&
            callbacks.isAppInForeground() &&
            cur.isConnected &&
            cur.sessionId != null &&
            !cur.isHardIncompatibleHost()

    private fun isMicFreeForBargeIn(cur: RedstartUiState): Boolean =
        !cur.isListening && !cur.isRecordingAudioClip && !callbacks.isSpeechCancelPending()
}
