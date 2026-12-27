import Foundation
import Observation
import RedstartCore

/// `@MainActor` orchestrator driving the eyes-free Hands-Free OLED Voice Cockpit lifecycle:
/// streaming Markdown-to-speech playback, automatic anti-echo relisten, tap-to-barge-in,
/// safe voice permission/elicitation handling, and idle-timer wake lock hygiene.
@MainActor
@Observable
final class HandsFreeCockpitCoordinator {
    var isActive: Bool = false
    var isPaused: Bool = false
    #if DEBUG
    var debugPhaseOverride: HandsFreePhase?
    #endif

    @ObservationIgnored private let audio: HandsFreeAudioDriver
    @ObservationIgnored private var storeBridge: HandsFreeStoreBridge?
    @ObservationIgnored private let speechChunker = SpeechSentenceChunker()
    @ObservationIgnored private var loopGen: UInt64 = 0
    @ObservationIgnored private var relistenTask: Task<Void, Never>?
    @ObservationIgnored private var announcedInteractiveKey: String?
    @ObservationIgnored private var awaitingInteractiveAnswer = false
    @ObservationIgnored private var bargeInMutedTurn = false
    @ObservationIgnored private var relistenDelayNanos: UInt64
    @ObservationIgnored private var isInForeground = true

    init(
        audio: HandsFreeAudioDriver,
        relistenDelayNanos: UInt64 = 350_000_000
    ) {
        self.audio = audio
        self.relistenDelayNanos = relistenDelayNanos
        self.audio.onSpeechQueueDrained = { [weak self] in
            self?.handleSpeechQueueDrained()
        }
    }

    func attachStoreBridge(_ bridge: HandsFreeStoreBridge) {
        self.storeBridge = bridge
    }

    var currentPhase: HandsFreePhase {
        #if DEBUG
        if let override = debugPhaseOverride {
            return override
        }
        #endif
        let connected = storeBridge?.isConnected() ?? false
        let hasSession = storeBridge?.hasSession() ?? false
        let generating = storeBridge?.isGenerating() ?? false
        let hasPending = !(storeBridge?.pendingPermissions().isEmpty ?? true)
            || !(storeBridge?.pendingElicitations().isEmpty ?? true)
        return HandsFreePhaseResolver.resolve(
            isConnected: connected,
            hasSession: hasSession,
            isListening: audio.isListening,
            isSpeaking: audio.isSpeaking,
            isGenerating: generating,
            hasPendingInput: hasPending,
            isPaused: isPaused
        )
    }

    var audioLevel: Double { audio.audioLevel }

    private var isListeningOrPending: Bool {
        audio.isListening || audio.isCapturePending
    }

    // MARK: - Lifecycle

    func enter() {
        guard !isActive else { return }
        loopGen &+= 1
        relistenTask?.cancel()
        relistenTask = nil
        isActive = true
        isPaused = false
        isInForeground = true
        announcedInteractiveKey = nil
        awaitingInteractiveAnswer = false
        bargeInMutedTurn = false
        speechChunker.reset()
        audio.setIdleTimerDisabled(true)

        #if DEBUG
        if debugPhaseOverride != nil { return }
        #endif

        guard storeBridge?.isConnected() == true else { return }
        if let plan = latestInteractivePlan() {
            announceInteractivePlan(plan)
        } else if storeBridge?.isGenerating() != true {
            beginListening()
        }
    }

    func exit() {
        guard isActive else { return }
        loopGen &+= 1
        relistenTask?.cancel()
        relistenTask = nil
        isActive = false
        isPaused = false
        announcedInteractiveKey = nil
        awaitingInteractiveAnswer = false
        bargeInMutedTurn = false
        speechChunker.reset()
        audio.cancelListening()
        audio.stopSpeaking()
        audio.setIdleTimerDisabled(false)
    }

    func onSessionContextReset() {
        guard isActive else { return }
        loopGen &+= 1
        relistenTask?.cancel()
        relistenTask = nil
        announcedInteractiveKey = nil
        awaitingInteractiveAnswer = false
        bargeInMutedTurn = false
        speechChunker.reset()
        audio.cancelListening()
        audio.stopSpeaking()
    }

    func handleScenePhaseChanged(isForeground: Bool) {
        isInForeground = isForeground
        guard isActive else { return }
        if !isForeground {
            loopGen &+= 1
            relistenTask?.cancel()
            relistenTask = nil
            bargeInMutedTurn = false
            speechChunker.reset()
            audio.cancelListening()
            audio.stopSpeaking()
            audio.setIdleTimerDisabled(false)
            announcedInteractiveKey = nil
            awaitingInteractiveAnswer = false
        } else {
            audio.setIdleTimerDisabled(true)
            resumeLoopIfIdle()
        }
    }

    func togglePause() {
        guard isActive else { return }
        if isPaused {
            isPaused = false
            guard storeBridge?.isConnected() == true else { return }
            if let plan = latestInteractivePlan() {
                if announcedInteractiveKey == plan.itemKey && !plan.isScreenOnly {
                    awaitingInteractiveAnswer = true
                    beginListening()
                } else {
                    announceInteractivePlan(plan)
                }
            } else if storeBridge?.isGenerating() != true {
                beginListening()
            }
        } else {
            isPaused = true
            bargeInMutedTurn = false
            loopGen &+= 1
            relistenTask?.cancel()
            relistenTask = nil
            audio.cancelListening()
            audio.stopSpeaking()
        }
    }

    /// Handles a tap on the full-screen oscilloscope canvas or the primary bottom button.
    func handlePrimaryAction() {
        guard isActive else { return }
        switch currentPhase {
        case .disconnected:
            return
        case .listening:
            audio.finishHandsFreeUtterance()
        case .speaking:
            // Instant barge-in: cut off TTS and open the microphone immediately.
            loopGen &+= 1
            relistenTask?.cancel()
            relistenTask = nil
            speechChunker.reset()
            audio.stopSpeaking()
            if let plan = latestInteractivePlan(), plan.isScreenOnly {
                cancelActiveOrPendingListening()
                audio.enqueueSpeech(HandsFreeVoiceElicitation.formatRetryHint(plan))
            } else {
                awaitingInteractiveAnswer = (latestInteractivePlan() != nil)
                bargeInMutedTurn = (storeBridge?.isGenerating() == true)
                beginListening()
            }
        case .thinking:
            loopGen &+= 1
            relistenTask?.cancel()
            relistenTask = nil
            bargeInMutedTurn = false
            speechChunker.reset()
            audio.stopSpeaking()
            storeBridge?.cancelActiveTurn()
        case .needsInput:
            guard let plan = latestInteractivePlan() else {
                beginListening()
                return
            }
            if plan.isScreenOnly {
                cancelActiveOrPendingListening()
                audio.stopSpeaking()
                audio.enqueueSpeech(HandsFreeVoiceElicitation.formatRetryHint(plan))
            } else {
                audio.stopSpeaking()
                announcedInteractiveKey = plan.itemKey
                awaitingInteractiveAnswer = true
                beginListening()
            }
        case .paused:
            togglePause()
        case .ready:
            beginListening()
        }
    }

    // MARK: - Store Event Hooks

    func onAssistantTextDelta(_ text: String) {
        guard isActive, !isPaused, isInForeground, !bargeInMutedTurn else { return }
        let sentences = speechChunker.append(text)
        guard !sentences.isEmpty else { return }
        cancelActiveOrPendingListening()
        relistenTask?.cancel()
        relistenTask = nil
        for sentence in sentences {
            audio.enqueueSpeech(sentence)
        }
    }

    func onTurnFinished() {
        guard isActive else { return }
        if bargeInMutedTurn {
            bargeInMutedTurn = false
            speechChunker.reset()
        } else {
            let trailing = speechChunker.flush()
            if !trailing.isEmpty, !isPaused, isInForeground {
                cancelActiveOrPendingListening()
                relistenTask?.cancel()
                relistenTask = nil
                for sentence in trailing {
                    audio.enqueueSpeech(sentence)
                }
            }
        }

        guard !isPaused, isInForeground, storeBridge?.isConnected() == true else { return }
        if let plan = latestInteractivePlan() {
            if !audio.isSpeaking && announcedInteractiveKey != plan.itemKey {
                announceInteractivePlan(plan)
            }
            return
        }
        if !audio.isSpeaking && !isListeningOrPending {
            scheduleRelisten()
        }
    }

    func onInteractiveStateChanged() {
        guard isActive, isInForeground else { return }
        guard let plan = latestInteractivePlan() else {
            announcedInteractiveKey = nil
            awaitingInteractiveAnswer = false
            resumeLoopIfIdle()
            return
        }
        if announcedInteractiveKey == plan.itemKey { return }
        guard !isPaused, storeBridge?.isConnected() == true else { return }
        announceInteractivePlan(plan)
    }

    func onInteractiveRollback() {
        guard isActive, isInForeground else { return }
        announcedInteractiveKey = nil
        awaitingInteractiveAnswer = false
        guard !isPaused, storeBridge?.isConnected() == true, let plan = latestInteractivePlan() else { return }
        announceInteractivePlan(plan, prefixCue: "Could not send response.")
    }

    func onVoicePromptFailed() {
        guard isActive, !isPaused, isInForeground, storeBridge?.isConnected() == true else { return }
        bargeInMutedTurn = false
        speechChunker.reset()
        if latestInteractivePlan() != nil {
            resumeLoopIfIdle()
            return
        }
        guard !isListeningOrPending else { return }
        relistenTask?.cancel()
        relistenTask = nil
        audio.enqueueSpeech("Could not send message.")
        if !audio.isSpeaking && storeBridge?.isGenerating() != true {
            scheduleRelisten()
        }
    }

    func onPhoneBridgeSpeak(_ text: String) {
        guard isActive, !isPaused, isInForeground, !bargeInMutedTurn, storeBridge?.isConnected() == true else { return }
        guard latestInteractivePlan() == nil, !isListeningOrPending else { return }
        let chunker = SpeechSentenceChunker()
        let chunks = chunker.append(text) + chunker.flush()
        guard !chunks.isEmpty else { return }
        relistenTask?.cancel()
        relistenTask = nil
        for chunk in chunks {
            audio.enqueueSpeech(chunk)
        }
    }

    func onSessionHydrated() {
        guard isActive, isInForeground else { return }
        if let plan = latestInteractivePlan() {
            if announcedInteractiveKey != plan.itemKey, !isPaused, storeBridge?.isConnected() == true {
                announceInteractivePlan(plan)
            }
            return
        }
        announcedInteractiveKey = nil
        awaitingInteractiveAnswer = false
        resumeLoopIfIdle()
    }

    func onConnectionChanged() {
        guard isActive else { return }
        if storeBridge?.isConnected() != true {
            loopGen &+= 1
            relistenTask?.cancel()
            relistenTask = nil
            announcedInteractiveKey = nil
            awaitingInteractiveAnswer = false
            bargeInMutedTurn = false
            speechChunker.reset()
            audio.cancelListening()
            audio.stopSpeaking()
        } else {
            resumeLoopIfIdle()
        }
    }

    // MARK: - Internal Voice Loop

    private func latestInteractivePlan() -> HandsFreeInteractivePlan? {
        guard let bridge = storeBridge else { return nil }
        return HandsFreeVoiceElicitation.latestPlan(
            permissions: bridge.pendingPermissions(),
            elicitations: bridge.pendingElicitations()
        )
    }

    private func cancelActiveOrPendingListening() {
        if isListeningOrPending {
            loopGen &+= 1
            audio.cancelListening()
        }
    }

    private func resumeLoopIfIdle() {
        guard isActive, !isPaused, isInForeground, storeBridge?.isConnected() == true else { return }
        if let plan = latestInteractivePlan() {
            if announcedInteractiveKey != plan.itemKey {
                announceInteractivePlan(plan)
            } else if !plan.isScreenOnly && !audio.isSpeaking && !isListeningOrPending {
                awaitingInteractiveAnswer = true
                scheduleRelisten()
            }
            return
        }
        guard storeBridge?.isGenerating() != true else { return }
        if !audio.isSpeaking && !isListeningOrPending {
            scheduleRelisten()
        }
    }

    private func announceInteractivePlan(_ plan: HandsFreeInteractivePlan, prefixCue: String? = nil) {
        announcedInteractiveKey = plan.itemKey
        awaitingInteractiveAnswer = !plan.isScreenOnly
        relistenTask?.cancel()
        relistenTask = nil
        cancelActiveOrPendingListening()
        audio.stopSpeaking()
        if let prefixCue, !prefixCue.isEmpty {
            audio.enqueueSpeech(prefixCue)
        }
        audio.enqueueSpeech(HandsFreeVoiceElicitation.formatSpokenPrompt(plan))
    }

    private func beginListening() {
        guard isActive, !isPaused, isInForeground, storeBridge?.isConnected() == true else { return }
        loopGen &+= 1
        let myGen = loopGen
        relistenTask?.cancel()
        relistenTask = nil
        audio.stopSpeaking()
        audio.startHandsFreeListening(
            onFinalUtterance: { [weak self] transcript in
                guard let self, self.isActive, self.loopGen == myGen else { return }
                self.handleFinalUtterance(transcript)
            },
            onError: { [weak self] _ in
                guard let self, self.isActive, self.loopGen == myGen else { return }
                // Pause cleanly on permission/mic failure rather than tight-looping errors.
                self.isPaused = true
            }
        )
    }

    private func handleSpeechQueueDrained() {
        guard isActive, !isPaused, isInForeground, storeBridge?.isConnected() == true else { return }
        if let plan = latestInteractivePlan() {
            if plan.isScreenOnly {
                awaitingInteractiveAnswer = false
                return
            }
            if announcedInteractiveKey != plan.itemKey {
                announceInteractivePlan(plan)
                return
            }
            awaitingInteractiveAnswer = true
            scheduleRelisten()
            return
        }
        if storeBridge?.isGenerating() != true {
            scheduleRelisten()
        }
    }

    private func scheduleRelisten() {
        guard isActive, !isPaused, isInForeground, storeBridge?.isConnected() == true else { return }
        relistenTask?.cancel()
        let myGen = loopGen
        let delay = relistenDelayNanos
        relistenTask = Task { [weak self] in
            if delay > 0 {
                try? await Task.sleep(nanoseconds: delay)
            }
            guard !Task.isCancelled, let self, self.isActive, !self.isPaused, self.loopGen == myGen else {
                return
            }
            guard !self.audio.isSpeaking, !self.isListeningOrPending else { return }
            self.beginListening()
        }
    }

    private func handleFinalUtterance(_ rawTranscript: String) {
        let trimmed = rawTranscript.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            scheduleRelisten()
            return
        }

        if let plan = latestInteractivePlan() {
            if plan.isScreenOnly {
                audio.enqueueSpeech(HandsFreeVoiceElicitation.formatRetryHint(plan))
                return
            }
            let parsed = HandsFreeVoiceElicitation.parseVoiceAnswer(plan: plan, rawTranscript: trimmed)
            switch parsed {
            case .resolvePermission(let perm, let optionId, let answers, let confirmation):
                announcedInteractiveKey = nil
                awaitingInteractiveAnswer = false
                bargeInMutedTurn = false
                storeBridge?.respondToPermission(perm, optionId, answers)
                audio.enqueueSpeech(confirmation)
            case .resolveElicitation(let elic, let action, let contentJson, let confirmation):
                announcedInteractiveKey = nil
                awaitingInteractiveAnswer = false
                bargeInMutedTurn = false
                storeBridge?.respondToElicitation(elic, action, contentJson)
                audio.enqueueSpeech(confirmation)
            case .repeatPrompt:
                audio.enqueueSpeech(HandsFreeVoiceElicitation.formatSpokenPrompt(plan))
            case .unrecognized:
                // Never leak an unrecognized answer to an interactive prompt into chat dispatch.
                audio.enqueueSpeech(HandsFreeVoiceElicitation.formatRetryHint(plan))
            }
            return
        }

        bargeInMutedTurn = false
        speechChunker.reset()
        storeBridge?.sendVoicePrompt(trimmed)
    }
}
