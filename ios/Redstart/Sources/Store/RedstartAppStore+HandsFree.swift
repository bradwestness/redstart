import Foundation
import RedstartCore

extension RedstartAppStore {
    var isHandsFreeMode: Bool {
        handsFreeCoordinator.isActive
    }

    func enterHandsFreeMode() {
        voiceController.finishDictation()
        handsFreeCoordinator.enter()
    }

    func exitHandsFreeMode() {
        handsFreeCoordinator.exit()
        promoteQueuedPairingIfReady()
    }

    func attachHandsFreeBridge() {
        handsFreeCoordinator.attachStoreBridge(
            HandsFreeStoreBridge(
                isConnected: { [weak self] in self?.isConnected ?? false },
                hasSession: { [weak self] in !(self?.activeSessionId?.isEmpty ?? true) },
                isGenerating: { [weak self] in self?.isGenerating ?? false },
                pendingPermissions: { [weak self] in self?.pendingPermissions ?? [] },
                pendingElicitations: { [weak self] in self?.pendingElicitations ?? [] },
                sendVoicePrompt: { [weak self] text in self?.sendVoicePrompt(text) },
                cancelActiveTurn: { [weak self] in self?.cancelActiveTurn() },
                respondToPermission: { [weak self] perm, optionId, answers in
                    self?.respondToPermission(perm, optionId: optionId, answers: answers)
                },
                respondToElicitation: { [weak self] elic, action, contentJson in
                    self?.respondToElicitation(elic, action: action, contentJson: contentJson)
                }
            )
        )
    }

    /// Dispatches a hands-free spoken prompt directly to the active ACP session without
    /// modifying any pre-existing typed `composerText` draft or queued attachments.
    func sendVoicePrompt(_ rawText: String) {
        let text = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        guard let activeClient = client else {
            handsFreeCoordinator.onVoicePromptFailed()
            return
        }

        let needsNewSession = (activeSessionId?.isEmpty ?? true)
        if needsNewSession {
            guard !isCreatingSession else {
                handsFreeCoordinator.onVoicePromptFailed()
                return
            }
            isCreatingSession = true
            sessionSelectGen &+= 1
        }

        let myEpoch = connectionEpoch
        let mySelectGen = sessionSelectGen
        let cwdSnapshot = activeCwd
        let initialSessionId = activeSessionId
        timelineMutationGen &+= 1
        errorNotice = nil

        Task { [weak self] in
            guard let self else { return }
            defer {
                if needsNewSession && self.connectionEpoch == myEpoch {
                    self.isCreatingSession = false
                }
            }
            var targetSessionId: String? = initialSessionId
            var wasSteer = false
            do {
                if let existing = initialSessionId, !existing.isEmpty {
                    targetSessionId = existing
                } else {
                    let created = try await activeClient.newSession(cwd: cwdSnapshot)
                    guard self.connectionEpoch == myEpoch, self.sessionSelectGen == mySelectGen else {
                        return
                    }
                    self.activeSessionId = created
                    self.activeSessionTitle = "New Session"
                    self.persistActiveSessionLease(sessionId: created)
                    targetSessionId = created
                }

                guard let sid = targetSessionId,
                      self.connectionEpoch == myEpoch,
                      self.activeSessionId == sid
                else {
                    return
                }

                let queueMode: String? = self.isGenerating ? "steer" : nil
                wasSteer = (queueMode != nil)
                if queueMode == nil {
                    TimelineMutationReducer.appendUserDelta(&self.timeline, text: text)
                    self.isGenerating = true
                    self.timelineMutationGen &+= 1
                }

                _ = try await activeClient.sendPromptWithQueueModeAndCwd(
                    sessionId: sid,
                    prompt: text,
                    images: [],
                    audio: [],
                    resources: [],
                    queueMode: queueMode,
                    cwd: cwdSnapshot
                )
            } catch {
                self.handleVoicePromptFailure(
                    targetSessionId: targetSessionId,
                    wasSteer: wasSteer,
                    epoch: myEpoch,
                    selectGen: mySelectGen,
                    errorMessage: RedstartErrorFormatter.describe(error)
                )
            }
        }
    }

    func handleVoicePromptFailure(
        targetSessionId: String?,
        wasSteer: Bool,
        epoch: UInt64,
        selectGen: UInt64,
        errorMessage: String
    ) {
        guard connectionEpoch == epoch else { return }
        let stillSameSession = (targetSessionId == nil && sessionSelectGen == selectGen)
            || (targetSessionId != nil && activeSessionId == targetSessionId)
        guard stillSameSession else { return }
        if !wasSteer {
            isGenerating = false
        }
        errorNotice = errorMessage
        if !wasSteer || !isGenerating {
            handsFreeCoordinator.onVoicePromptFailed()
        }
    }
}
