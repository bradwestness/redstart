import Foundation
import RedstartCore
import UIKit

/// Hardware/audio adapter protocol so `HandsFreeCockpitCoordinator` can be tested
/// deterministically offline without touching real microphones, speakers, or `UIApplication`.
@MainActor
protocol HandsFreeAudioDriver: AnyObject {
    var isListening: Bool { get }
    var isCapturePending: Bool { get }
    var isSpeaking: Bool { get }
    var audioLevel: Double { get }
    var onSpeechQueueDrained: (() -> Void)? { get set }

    func startHandsFreeListening(
        onFinalUtterance: @escaping (String) -> Void,
        onError: @escaping (String) -> Void
    )
    func finishHandsFreeUtterance()
    func cancelListening()
    func enqueueSpeech(_ text: String)
    func stopSpeaking()
    func setIdleTimerDisabled(_ disabled: Bool)
}

@MainActor
final class LiveHandsFreeAudioDriver: HandsFreeAudioDriver {
    private let voiceController: VoiceDictationController
    private var savedIdleTimerDisabled: Bool?

    init(voiceController: VoiceDictationController) {
        self.voiceController = voiceController
    }

    var isListening: Bool { voiceController.state.isListening }
    var isCapturePending: Bool { voiceController.state == .requestingPermission }
    var isSpeaking: Bool { voiceController.isSpeaking }
    var audioLevel: Double { voiceController.audioLevel }

    var onSpeechQueueDrained: (() -> Void)? {
        get { voiceController.onSpeechQueueDrained }
        set { voiceController.onSpeechQueueDrained = newValue }
    }

    func startHandsFreeListening(
        onFinalUtterance: @escaping (String) -> Void,
        onError: @escaping (String) -> Void
    ) {
        voiceController.startHandsFreeListening(
            onFinalUtterance: onFinalUtterance,
            onError: onError
        )
    }

    func finishHandsFreeUtterance() {
        voiceController.finishHandsFreeUtterance()
    }

    func cancelListening() {
        voiceController.cancelDictation()
    }

    func enqueueSpeech(_ text: String) {
        voiceController.enqueueSpeech(text)
    }

    func stopSpeaking() {
        voiceController.stopSpeaking()
    }

    func setIdleTimerDisabled(_ disabled: Bool) {
        if disabled {
            if savedIdleTimerDisabled == nil {
                savedIdleTimerDisabled = UIApplication.shared.isIdleTimerDisabled
            }
            UIApplication.shared.isIdleTimerDisabled = true
        } else if let prior = savedIdleTimerDisabled {
            savedIdleTimerDisabled = nil
            UIApplication.shared.isIdleTimerDisabled = prior
        }
    }
}

/// Callbacks connecting `HandsFreeCockpitCoordinator` to the active `RedstartAppStore`.
@MainActor
struct HandsFreeStoreBridge {
    let isConnected: () -> Bool
    let hasSession: () -> Bool
    let isGenerating: () -> Bool
    let pendingPermissions: () -> [PendingPermission]
    let pendingElicitations: () -> [PendingElicitation]
    let sendVoicePrompt: (String) -> Void
    let cancelActiveTurn: () -> Void
    let respondToPermission: (PendingPermission, String?, [String: String]) -> Void
    let respondToElicitation: (PendingElicitation, String, String?) -> Void
}
