import AVFoundation
import Foundation

final class TrackedSpeechUtterance: AVSpeechUtterance {
    let generation: UInt64
    let utteranceId: UInt64

    init(string: String, generation: UInt64, utteranceId: UInt64) {
        self.generation = generation
        self.utteranceId = utteranceId
        super.init(string: string)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }
}

final class SpeechSynthesizerDelegateProxy: NSObject, AVSpeechSynthesizerDelegate {
    var onUtteranceFinished: ((UInt64, UInt64) -> Void)?

    func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didFinish utterance: AVSpeechUtterance) {
        if let tracked = utterance as? TrackedSpeechUtterance {
            onUtteranceFinished?(tracked.generation, tracked.utteranceId)
        }
    }

    func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didCancel utterance: AVSpeechUtterance) {
        if let tracked = utterance as? TrackedSpeechUtterance {
            onUtteranceFinished?(tracked.generation, tracked.utteranceId)
        }
    }
}

extension AVAudioSession.CategoryOptions {
    static var handsFreeBluetoothHfp: AVAudioSession.CategoryOptions {
        #if compiler(>=6.2)
        return .allowBluetoothHFP
        #else
        return .allowBluetooth
        #endif
    }
}
