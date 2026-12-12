package cc.westness.redstart

import android.os.SystemClock
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update

private const val BARGE_IN_EARCON_SUPPRESS_MS = 350L
private const val SCREEN_ONLY_PULL_OVER_PROMPT = "Handle this on screen when it's safe to pull over."

/**
 * Orchestrates Hands-Free Mode v2 capabilities:
 * - Subtle audio earcons for listening, sent, thinking, interrupted, and needs-input states
 * - Acoustic-echo-cancelled voice barge-in during agent speech/generation
 * - Hands-free spoken permissions & single-choice elicitations with safe screen-only fallback
 */
internal class HandsFreeModeV2Engine(
    private val state: MutableStateFlow<RedstartUiState>,
    private val earcons: HandsFreeEarconSink,
    private val bargeIn: HandsFreeBargeInController,
    private val callbacks: HandsFreeModeV2Callbacks,
) {
    // Lock ordering invariant: announceLock -> bargeInLock -> earcons/tracker internal locks.
    private val announceLock = Any()
    private val bargeInLock = Any()
    private val tracker = HandsFreeInteractiveStateTracker()
    private var wasSpeaking: Boolean = false
    private var released: Boolean = false
    private val phaseEarcons = HandsFreePhaseEarconTracker()
    private val earconGrace = HandsFreeEarconGraceTracker()
    @Volatile private var lastBargeInAtMs: Long = 0L
    private val handoffDepth = AtomicInteger(0)
    private val announcingPromptDepth = AtomicInteger(0)

    init { earcons.setOnBeforePlay(::onEarconPlaybackStarting) }

    fun onEnterHandsFreeMode() {
        val cur = state.value
        synchronized(bargeInLock) {
            phaseEarcons.reset()
            earconGrace.reset()
        }
        tracker.resetForSession(cur.sessionId)
        if (hasUnresolvedInteractiveItem(cur.items)) onInteractiveItemsChanged(cur.items, cur.sessionId) else syncBargeInState()
    }

    fun onExitHandsFreeMode() = resetEngineState()

    fun onSessionContextReset() = resetEngineState()

    private fun resetEngineState() {
        synchronized(bargeInLock) {
            wasSpeaking = false
            earcons.setThinkingPulseActive(false)
            bargeIn.stop()
            phaseEarcons.reset()
            earconGrace.reset()
        }
        tracker.resetForSession(null)
    }

    fun clearAnnouncedInteractiveItem() = tracker.clearAnnouncement()

    fun onPauseChanged(paused: Boolean) {
        if (paused) {
            stopBargeInLocked()
            tracker.markPaused()
            syncBargeInState()
            return
        }
        val cur = state.value
        when {
            !cur.isHandsFreeMode -> syncBargeInState()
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
            if (tracker.clearAnnouncementForLifecyclePause()) callbacks.onStopElicitationSpeech()
            return
        }
        val cur = state.value
        if (cur.isHandsFreeMode) onInteractiveItemsChanged(cur.items, cur.sessionId)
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
        if (cur.isHandsFreeMode && !recentBargeIn) playEarcon(HandsFreeEarcon.LISTENING)
    }

    fun onSpeechPlaybackStarted() {
        synchronized(bargeInLock) { if (bargeIn.isMonitoring) bargeIn.rearmOnsetGrace() }
    }

    fun announceUnannouncedInteractiveIfNeeded(): Boolean {
        val cur = state.value
        if (!cur.isHandsFreeMode || !callbacks.isAppInForeground() || !cur.isConnected ||
            cur.sessionId == null || cur.isHardIncompatibleHost()
        ) {
            return false
        }
        if (cur.isListening || cur.isRecordingAudioClip || cur.isSpeaking) return false
        if (!hasUnresolvedInteractiveItem(cur.items)) return false
        if (tracker.hasAnnouncedActivePlanForLatest(cur.items, cur.sessionId)) return false
        if (cur.handsFreeModePaused) {
            state.update { if (it.isHandsFreeMode && it.handsFreeModePaused) it.copy(handsFreeModePaused = false) else it }
        }
        onInteractiveItemsChanged(state.value.items, state.value.sessionId)
        return true
    }

    fun onPromptDispatched() {
        if (state.value.isHandsFreeMode) playEarcon(HandsFreeEarcon.SENT)
    }

    fun onTurnStarted() {
        if (state.value.isHandsFreeMode && callbacks.isAppInForeground()) {
            synchronized(bargeInLock) {
                val now = SystemClock.uptimeMillis()
                phaseEarcons.onTurnStarted(now)?.let { playEarconLocked(it, now) }
            }
        }
        syncBargeInState()
    }

    fun onSpeechDrained(): Boolean {
        val shouldRelisten = tracker.onSpeechDrained(state.value)
        syncBargeInState()
        return shouldRelisten
    }

    fun shouldAutoRelistenForVoiceElicitation(items: List<TimelineItem>): Boolean =
        tracker.shouldAutoRelisten(state.value, items)

    fun isScreenOnlyItemBlocking(items: List<TimelineItem>, sessionId: String? = state.value.sessionId): Boolean =
        tracker.isScreenOnlyBlocking(items, sessionId)

    fun blockIfScreenOnly(
        items: List<TimelineItem>,
        sessionId: String? = state.value.sessionId,
    ): Boolean {
        if (!state.value.isHandsFreeMode || !tracker.isScreenOnlyBlocking(items, sessionId)) return false
        stopBargeInLocked()
        if (callbacks.isAppInForeground()) {
            synchronized(announceLock) {
                if (state.value.isHandsFreeMode && callbacks.isAppInForeground() &&
                    tracker.isScreenOnlyBlocking(state.value.items, state.value.sessionId)
                ) {
                    playEarcon(HandsFreeEarcon.SCREEN_ONLY)
                    callbacks.onSpeakElicitation(SCREEN_ONLY_PULL_OVER_PROMPT)
                }
            }
        }
        return true
    }

    fun onInteractiveItemsChanged(items: List<TimelineItem>, sessionId: String?) {
        val cur = state.value
        if (!cur.isHandsFreeMode) {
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
     * Intercepts a finalized voice transcript when Hands-Free Mode is awaiting a spoken answer for
     * an unresolved permission or single-choice elicitation (or blocking a ScreenOnly item).
     * Returns `true` if consumed so it never falls through to chat prompt dispatch.
     */
    fun tryConsumeSpokenAnswer(transcript: String, items: List<TimelineItem>): Boolean {
        val cur = state.value
        if (!cur.isHandsFreeMode) return false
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
        val parsed = HandsFreeVoiceElicitation.parseVoiceAnswer(ready.plan, transcript)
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
            if (released) return
            val cur = state.value
            val now = SystemClock.uptimeMillis()
            val shouldMonitor = shouldMonitorBargeIn(cur, handoffActive, announcingPrompt)
            val speakingNow = cur.isSpeaking
            val speakingStarted = speakingNow && !wasSpeaking
            wasSpeaking = speakingNow
            val (phase, cue) = phaseEarcons.onStateSynced(cur, callbacks.isAppInForeground(), now)
            val shouldPulseThinking = phase == HandsFreePhase.THINKING && shouldMonitor && cur.isGenerating
            if (cue != null) playEarconLocked(cue, now)
            if (shouldMonitor) {
                if (!bargeIn.isMonitoring) {
                    bargeIn.startWithOnsetGrace(earconGrace.remainingGraceMs(now), ::handleBargeInDetected)
                } else if (speakingStarted) {
                    bargeIn.rearmOnsetGrace()
                }
            } else if (bargeIn.isMonitoring) {
                bargeIn.stop()
            }
            earcons.setThinkingPulseActive(shouldPulseThinking) {
                onEarconPlaybackStarting(HandsFreeEarcon.THINKING_PULSE)
            }
        }
    }

    private fun shouldMonitorBargeIn(
        cur: RedstartUiState,
        handoffActive: Boolean,
        announcingPrompt: Boolean,
    ): Boolean = !handoffActive &&
        !announcingPrompt &&
        isHandsFreeSessionReady(cur, callbacks.isAppInForeground()) &&
        callbacks.hasRecordAudioPermission() &&
        isMicFreeForBargeIn(cur, callbacks.isSpeechCancelPending()) &&
        (cur.isSpeaking || cur.isGenerating) &&
        !tracker.isAwaitingVoiceAnswerSilently(cur) &&
        !tracker.isScreenOnlyBlocking(cur.items, cur.sessionId)

    fun handleBargeInDetected() {
        val cur = state.value
        if (!isHandsFreeSessionReady(cur, callbacks.isAppInForeground()) ||
            !isMicFreeForBargeIn(cur, callbacks.isSpeechCancelPending())
        ) {
            return
        }
        if (tracker.isScreenOnlyBlocking(cur.items, cur.sessionId)) return
        lastBargeInAtMs = SystemClock.uptimeMillis()
        val interruptingElicitation = tracker.markBargeInIfInterruptingElicitation(cur)
        runListeningHandoff {
            callbacks.onStopSpeaking()
            if (!interruptingElicitation && cur.isGenerating) {
                callbacks.onCancelTurn()
            }
            playEarcon(HandsFreeEarcon.INTERRUPTED)
            state.update { if (it.isHandsFreeMode && it.handsFreeModePaused) it.copy(handsFreeModePaused = false) else it }
            callbacks.onStartListening()
        }
    }

    fun release() {
        synchronized(bargeInLock) {
            released = true
            wasSpeaking = false
            earconGrace.reset()
            earcons.setThinkingPulseActive(false)
            earcons.setOnBeforePlay(null)
            bargeIn.release()
        }
        earcons.release()
        tracker.resetForSession(null)
    }

    private fun announceInteractivePlan(plan: HandsFreeInteractivePlan, planGen: Long) {
        val isScreenOnly = plan is HandsFreeInteractivePlan.ScreenOnly
        speakElicitationAndSync(
            planGen = planGen,
            text = HandsFreeVoiceElicitation.formatSpokenPrompt(plan),
            relistenIfSilent = !isScreenOnly,
            earcon = if (isScreenOnly) HandsFreeEarcon.SCREEN_ONLY else HandsFreeEarcon.NEEDS_INPUT,
            cancelExistingAudio = true,
        )
    }

    private fun applyParsedVoiceAnswer(
        plan: HandsFreeInteractivePlan,
        planGen: Long,
        parsed: HandsFreeVoiceAnswer,
    ): Boolean {
        val cur = state.value
        when (parsed) {
            is HandsFreeVoiceAnswer.ResolvePermission -> resolveConfirmedPlan(plan.itemKey, planGen, cur) {
                callbacks.onResolvePermission(parsed.requestId, parsed.option, parsed.answers)
            }
            is HandsFreeVoiceAnswer.ResolveElicitation -> resolveConfirmedPlan(plan.itemKey, planGen, cur) {
                callbacks.onResolveElicitation(parsed.requestIdJson, parsed.action, parsed.contentJson)
            }
            HandsFreeVoiceAnswer.RepeatPrompt -> {
                val repeatGen = tracker.markRepeatPrompt(plan.itemKey, planGen, cur)
                if (repeatGen == null) {
                    onInteractiveItemsChanged(state.value.items, state.value.sessionId)
                    return true
                }
                speakElicitationAndSync(repeatGen, HandsFreeVoiceElicitation.formatSpokenPrompt(plan), relistenIfSilent = true)
            }
            HandsFreeVoiceAnswer.Unrecognized -> handleUnrecognizedVoiceAnswer(plan, planGen)
        }
        return true
    }

    private fun resolveConfirmedPlan(
        itemKey: String,
        planGen: Long,
        cur: RedstartUiState,
        dispatchResolution: () -> Unit,
    ) {
        if (tracker.markPlanResolved(itemKey, planGen, cur)) {
            playEarcon(HandsFreeEarcon.CONFIRMED)
            dispatchResolution()
        }
        onInteractiveItemsChanged(state.value.items, state.value.sessionId)
    }

    private fun announceDemotedScreenOnly(planGen: Long) {
        synchronized(announceLock) {
            if (!tracker.isPlanCurrentForAnnouncement(state.value, planGen, callbacks.isAppInForeground())) return
            stopBargeInLocked()
            if (!tracker.isPlanCurrentForAnnouncement(state.value, planGen, callbacks.isAppInForeground())) return
            playEarcon(HandsFreeEarcon.SCREEN_ONLY)
            callbacks.onSpeakElicitation(SCREEN_ONLY_PULL_OVER_PROMPT)
            if (!tracker.isPlanCurrentForAnnouncement(state.value, planGen, callbacks.isAppInForeground())) {
                callbacks.onStopElicitationSpeech()
            }
        }
        syncBargeInState()
    }

    private fun handleUnrecognizedVoiceAnswer(plan: HandsFreeInteractivePlan, planGen: Long) {
        val outcome = tracker.recordUnrecognizedAnswer(plan.itemKey, planGen, state.value)
        if (outcome == null) {
            onInteractiveItemsChanged(state.value.items, state.value.sessionId)
            return
        }
        if (outcome.demotedToScreenOnly) {
            announceDemotedScreenOnly(outcome.planGen)
            return
        }
        speakElicitationAndSync(outcome.planGen, HandsFreeVoiceElicitation.formatRetryHint(plan), relistenIfSilent = true)
    }

    private fun speakElicitationAndSync(
        planGen: Long,
        text: String,
        relistenIfSilent: Boolean,
        earcon: HandsFreeEarcon? = null,
        cancelExistingAudio: Boolean = false,
    ) {
        val emitted = synchronized(announceLock) {
            emitElicitationSpeechLocked(planGen, text, earcon, cancelExistingAudio)
        }
        if (emitted) {
            finishElicitationSpeechStart(planGen, relistenIfSilent)
        } else {
            tracker.clearPlanIfGen(planGen)
            syncBargeInState()
        }
    }

    private fun emitElicitationSpeechLocked(
        planGen: Long,
        text: String,
        earcon: HandsFreeEarcon?,
        cancelExistingAudio: Boolean,
    ): Boolean {
        if (!tracker.isPlanCurrentForAnnouncement(state.value, planGen, callbacks.isAppInForeground())) return false
        announcingPromptDepth.incrementAndGet()
        return try {
            if (cancelExistingAudio) {
                stopBargeInLocked()
                callbacks.onCancelListening()
                if (!tracker.isPlanCurrentForAnnouncement(state.value, planGen, callbacks.isAppInForeground())) return false
            }
            earcon?.let(::playEarcon)
            callbacks.onSpeakElicitation(text)
            if (!tracker.isPlanCurrentForAnnouncement(state.value, planGen, callbacks.isAppInForeground())) {
                callbacks.onStopElicitationSpeech()
                false
            } else {
                true
            }
        } finally {
            announcingPromptDepth.decrementAndGet()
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

    private fun playEarcon(earcon: HandsFreeEarcon) {
        synchronized(bargeInLock) { playEarconLocked(earcon, SystemClock.uptimeMillis()) }
    }

    private fun playEarconLocked(earcon: HandsFreeEarcon, nowMs: Long) {
        if (released) return
        val graceMs = earconGrace.recordScheduled(earcon, nowMs)
        if (bargeIn.isMonitoring) bargeIn.rearmOnsetGrace(graceMs)
        earcons.play(earcon)
    }

    private fun onEarconPlaybackStarting(earcon: HandsFreeEarcon) {
        synchronized(bargeInLock) {
            if (released) return
            val graceMs = earconGrace.recordPlaybackStarting(earcon, SystemClock.uptimeMillis())
            if (bargeIn.isMonitoring) bargeIn.rearmOnsetGrace(graceMs)
        }
    }

    private fun stopBargeInLocked() {
        synchronized(bargeInLock) {
            wasSpeaking = false
            earcons.setThinkingPulseActive(false)
            bargeIn.stop()
        }
    }
}
