import Foundation
import SwiftUI

/// Glanceable operating phases for the eyes-free Hands-Free OLED Voice Cockpit.
enum HandsFreePhase: String, Equatable, Hashable, Sendable {
    case listening
    case thinking
    case speaking
    case needsInput
    case paused
    case ready
    case disconnected

    /// Strictly capped to 1–2 short words so state is peripherally glanceable with zero prose clutter.
    var label: String {
        switch self {
        case .listening: "Listening"
        case .thinking: "Thinking…"
        case .speaking: "Speaking"
        case .needsInput: "Needs input"
        case .paused: "Paused"
        case .ready: "Ready"
        case .disconnected: "Offline"
        }
    }

    var badgeSymbol: String {
        switch self {
        case .listening: "mic.fill"
        case .speaking: "speaker.wave.2.fill"
        case .thinking: "waveform"
        case .needsInput: "bell.badge.fill"
        case .paused: "mic.slash.fill"
        case .disconnected: "wifi.slash"
        case .ready: "car.fill"
        }
    }

    var primaryButtonSymbol: String {
        switch self {
        case .thinking: "stop.fill"
        case .disconnected: "wifi.slash"
        case .paused: "mic.slash.fill"
        case .listening, .speaking, .needsInput, .ready: "mic.fill"
        }
    }

    var primaryAccessibilityLabel: String {
        switch self {
        case .listening: "Send voice message"
        case .thinking: "Cancel response"
        case .speaking: "Interrupt and speak"
        case .needsInput: "Respond by voice"
        case .paused: "Resume hands-free listening"
        case .ready: "Start listening"
        case .disconnected: "Disconnected"
        }
    }

    var badgeAccessibilityLabel: String {
        switch self {
        case .listening: "Hands-free mode listening"
        case .speaking: "Hands-free mode speaking"
        case .thinking: "Hands-free mode thinking"
        case .needsInput: "Hands-free mode waiting for input"
        case .paused: "Hands-free mode paused"
        case .disconnected: "Hands-free mode disconnected"
        case .ready: "Hands-free mode ready"
        }
    }
}

/// Deterministic phase resolver matching Redstart Android's `resolveHandsFreePhase` priority waterfall.
enum HandsFreePhaseResolver {
    static func resolve(
        isConnected: Bool,
        hasSession: Bool,
        isListening: Bool,
        isSpeaking: Bool,
        isGenerating: Bool,
        hasPendingInput: Bool,
        isPaused: Bool
    ) -> HandsFreePhase {
        if !isConnected { return .disconnected }
        if isListening { return .listening }
        if isSpeaking { return .speaking }
        if isPaused { return .paused }
        if hasPendingInput { return .needsInput }
        if isGenerating { return .thinking }
        if hasSession { return .ready }
        return .ready
    }
}

/// Pure streaming Markdown-to-speech sentence chunker matching Android's `SpeechChunker`.
/// Strips fenced code blocks and Markdown syntax so `AVSpeechSynthesizer` speaks clean prose
/// sentence-by-sentence while chunks stream in.
final class SpeechSentenceChunker {
    static let maxUtteranceChars = 1500

    private var buffer: String = ""
    private var inCodeFence = false

    func append(_ chunk: String) -> [String] {
        guard !chunk.isEmpty else { return [] }
        buffer.append(chunk)
        return drain(flushAll: false)
    }

    func flush() -> [String] {
        let emitted = drain(flushAll: true)
        inCodeFence = false
        return emitted
    }

    func reset() {
        buffer.removeAll(keepingCapacity: false)
        inCodeFence = false
    }

    private func drain(flushAll: Bool) -> [String] {
        var emitted: [String] = []
        while true {
            if let fenceRange = buffer.range(of: "```") {
                let before = String(buffer[..<fenceRange.lowerBound])
                buffer.removeSubrange(..<fenceRange.upperBound)
                if !inCodeFence {
                    let cleaned = Self.cleanMarkdownForSpeech(before)
                    if !cleaned.isEmpty {
                        emitSplitChunks(cleaned, into: &emitted)
                    }
                    inCodeFence = true
                } else {
                    inCodeFence = false
                }
                continue
            }

            if inCodeFence {
                if buffer.count > 2 {
                    let keepStart = buffer.index(buffer.endIndex, offsetBy: -2)
                    buffer.removeSubrange(..<keepStart)
                }
                return emitted
            }

            if let splitIdx = Self.findSentenceBoundary(in: buffer) {
                let segment = String(buffer[..<splitIdx])
                buffer.removeSubrange(..<splitIdx)
                emitSplitChunks(Self.cleanMarkdownForSpeech(segment), into: &emitted)
                continue
            }

            if buffer.count >= Self.maxUtteranceChars {
                let hardEnd = buffer.index(buffer.startIndex, offsetBy: Self.maxUtteranceChars)
                let halfPoint = buffer.index(buffer.startIndex, offsetBy: Self.maxUtteranceChars / 2)
                let cutIdx: String.Index
                if let lastSpace = buffer[..<hardEnd].lastIndex(of: " "), lastSpace > halfPoint {
                    cutIdx = buffer.index(after: lastSpace)
                } else {
                    cutIdx = hardEnd
                }
                let segment = String(buffer[..<cutIdx])
                buffer.removeSubrange(..<cutIdx)
                emitSplitChunks(Self.cleanMarkdownForSpeech(segment), into: &emitted)
                continue
            }

            if flushAll && !buffer.isEmpty {
                let remaining = buffer
                buffer.removeAll(keepingCapacity: false)
                emitSplitChunks(Self.cleanMarkdownForSpeech(remaining), into: &emitted)
            }
            return emitted
        }
    }

    private func emitSplitChunks(_ cleaned: String, into out: inout [String]) {
        guard !cleaned.isEmpty else { return }
        if cleaned.count <= Self.maxUtteranceChars {
            out.append(cleaned)
            return
        }
        var start = cleaned.startIndex
        while start < cleaned.endIndex {
            let remaining = cleaned.distance(from: start, to: cleaned.endIndex)
            let take = min(Self.maxUtteranceChars, remaining)
            let hardEnd = cleaned.index(start, offsetBy: take)
            let end: String.Index
            if hardEnd < cleaned.endIndex {
                let half = cleaned.index(start, offsetBy: Self.maxUtteranceChars / 2)
                if let space = cleaned[start..<hardEnd].lastIndex(of: " "), space > half {
                    end = space
                } else {
                    end = hardEnd
                }
            } else {
                end = hardEnd
            }
            let piece = cleaned[start..<end].trimmingCharacters(in: .whitespacesAndNewlines)
            if !piece.isEmpty {
                out.append(piece)
            }
            start = (end < cleaned.endIndex && cleaned[end] == " ") ? cleaned.index(after: end) : end
        }
    }

    static func findSentenceBoundary(in text: String) -> String.Index? {
        guard text.count >= 2 else { return nil }
        var idx = text.startIndex
        let beforeLast = text.index(before: text.endIndex)
        while idx < beforeLast {
            let next = text.index(after: idx)
            let ch = text[idx]
            let nextCh = text[next]
            if (ch == "." || ch == "!" || ch == "?") && (nextCh == " " || nextCh == "\n") {
                return text.index(after: next)
            }
            if ch == "\n" && nextCh == "\n" {
                return text.index(after: next)
            }
            idx = next
        }
        return nil
    }

    static func cleanMarkdownForSpeech(_ raw: String) -> String {
        var text = raw
        text = text.replacingOccurrences(
            of: #"\[([^\]]+)\]\([^)]+\)"#,
            with: "$1",
            options: .regularExpression
        )
        text = text.replacingOccurrences(of: "`", with: "")
        text = text.replacingOccurrences(
            of: #"[*_~]{1,3}"#,
            with: "",
            options: .regularExpression
        )
        text = text.replacingOccurrences(
            of: #"(?m)^\s{0,3}(?:#{1,6}\s+|[-*+]\s+|\d+\.\s+|>\s+)"#,
            with: "",
            options: .regularExpression
        )
        text = text.replacingOccurrences(
            of: #"\s+"#,
            with: " ",
            options: .regularExpression
        )
        return text.trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

/// Pure stillness-first OLED oscilloscope waveform math matching Android's `HandsFreeOscilloscopeMath`.
enum HandsFreeOscilloscopeMath {
    static let silenceGate: Float = 0.08
    static let attackRate: Float = 10.0
    static let releaseRate: Float = 3.8
    static let maxFrameDtSec: Float = 0.05
    static let stillAmplitudeEpsilon: Float = 0.0015

    static func normalizeAudioLevel(_ level: Double) -> Float {
        guard level.isFinite, level > 0 else { return 0 }
        let clamped = min(max(Float(level), 0), 1)
        return pow(clamped, 0.85)
    }

    static func smoothAmplitude(current: Float, target: Float, dtSeconds: Float) -> Float {
        let safeCur = current.isFinite ? min(max(current, 0), 1) : 0
        let safeTarget = target.isFinite ? min(max(target, 0), 1) : 0
        guard dtSeconds.isFinite, dtSeconds > 0 else { return safeCur }
        let dt = min(dtSeconds, maxFrameDtSec)
        let rate = safeTarget > safeCur ? attackRate : releaseRate
        let factor = 1.0 - exp(-rate * dt)
        let next = min(max(safeCur + (safeTarget - safeCur) * factor, 0), 1)
        return (safeTarget == 0 && next < stillAmplitudeEpsilon) ? 0 : next
    }

    static func targetEnvelope(phase: HandsFreePhase, normalizedLevel: Float, timeSec: Float) -> Float {
        let t = timeSec.isFinite ? timeSec : 0
        let rms = normalizedLevel.isFinite ? min(max(normalizedLevel, 0), 1) : 0
        let raw: Float
        switch phase {
        case .listening:
            if rms <= silenceGate {
                raw = 0
            } else {
                raw = min(max((rms - silenceGate) / (1.0 - silenceGate), 0), 1) * 0.85
            }
        case .speaking:
            let cadence = abs(sin(t * 2.4)) * 0.18 + abs(sin(t * 5.1 + 0.6)) * 0.09
            let swell = 0.04 * sin(t * 1.1)
            raw = 0.16 + cadence + swell
        case .thinking, .needsInput, .ready, .paused, .disconnected:
            raw = 0
        }
        return raw.isFinite ? min(max(raw, 0), 1) : 0
    }

    static func sampleWaveY(
        xNorm: Float,
        phase: HandsFreePhase,
        amplitude: Float,
        timeSec: Float,
        harmonicIndex: Int = 0
    ) -> Float {
        guard xNorm.isFinite, amplitude.isFinite, timeSec.isFinite else { return 0 }
        let amp = min(max(amplitude, 0), 1)
        guard amp > 0 else { return 0 }
        let x = min(max(xNorm, 0), 1)
        let window = pow(max(sin(Float.pi * x), 0), 1.75)
        let shift = Float(harmonicIndex) * 1.35
        let speedScale: Float
        switch phase {
        case .listening: speedScale = 0.72
        case .speaking: speedScale = 0.78
        default: speedScale = 0.35
        }
        let t = timeSec * speedScale
        let twoPi = Float.pi * 2.0
        let primary = sin(twoPi * (1.25 + Float(harmonicIndex) * 0.35) * x - t * 2.5 + shift)
        let secondary = sin(twoPi * (2.35 + Float(harmonicIndex) * 0.45) * x + t * 1.7 - shift * 0.5)
        let mix = 0.74 * primary + 0.26 * secondary
        let scale: Float = harmonicIndex == 0 ? 1.0 : 0.48
        let result = mix * window * amp * scale
        return result.isFinite ? min(max(result, -1), 1) : 0
    }

    static func phaseNeedsContinuousAnimation(phase: HandsFreePhase, normalizedLevel: Float) -> Bool {
        switch phase {
        case .speaking, .thinking, .needsInput:
            true
        case .listening:
            normalizedLevel > silenceGate
        case .ready, .paused, .disconnected:
            false
        }
    }

    static func stillHorizonCoreOpacity(for phase: HandsFreePhase) -> Double {
        switch phase {
        case .disconnected: 0.74
        case .paused: 0.72
        case .ready: 0.80
        case .listening: 0.78
        case .thinking: 0.90
        case .needsInput: 0.52
        case .speaking: 0.70
        }
    }
}

/// RGB triple helper for smooth OLED color interpolation without UIKit round-trips.
struct RGBTriple: Equatable, Sendable {
    let r: Double
    let g: Double
    let b: Double

    init(hex: UInt32) {
        self.r = Double((hex >> 16) & 0xFF) / 255.0
        self.g = Double((hex >> 8) & 0xFF) / 255.0
        self.b = Double(hex & 0xFF) / 255.0
    }

    init(r: Double, g: Double, b: Double) {
        self.r = r
        self.g = g
        self.b = b
    }

    func mixed(with other: RGBTriple, fraction: Double) -> RGBTriple {
        let t = min(max(fraction, 0), 1)
        return RGBTriple(
            r: r + (other.r - r) * t,
            g: g + (other.g - g) * t,
            b: b + (other.b - b) * t
        )
    }

    var color: Color {
        Color(.sRGB, red: r, green: g, blue: b, opacity: 1.0)
    }
}

struct HandsFreePhaseColors: Equatable, Sendable {
    let primary: RGBTriple
    let secondary: RGBTriple
    let ambient: RGBTriple
    let background: RGBTriple
    let surface: RGBTriple
}

/// Agent-aware OLED dark surface & phase palette matching Android's `paletteForHandsFreePhase`.
enum HandsFreeBrandTheme {
    private struct AgentBrand {
        let primary: RGBTriple
        let secondary: RGBTriple
        let container: RGBTriple
    }

    private static func brand(for agentId: String?) -> AgentBrand {
        let norm = (agentId ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if norm.contains("claude") {
            return AgentBrand(primary: RGBTriple(hex: 0xD97757), secondary: RGBTriple(hex: 0xF2A687), container: RGBTriple(hex: 0x2A1812))
        }
        if norm.contains("codex") || norm.contains("openai") {
            return AgentBrand(primary: RGBTriple(hex: 0x10A37F), secondary: RGBTriple(hex: 0x5EEAD4), container: RGBTriple(hex: 0x0B241E))
        }
        if norm.contains("gemini") {
            return AgentBrand(primary: RGBTriple(hex: 0x4285F4), secondary: RGBTriple(hex: 0x93C5FD), container: RGBTriple(hex: 0x0F1C36))
        }
        if norm.contains("qwen") {
            return AgentBrand(primary: RGBTriple(hex: 0x8B5CF6), secondary: RGBTriple(hex: 0xC4B5FD), container: RGBTriple(hex: 0x1E1535))
        }
        if norm.contains("opencode") {
            return AgentBrand(primary: RGBTriple(hex: 0x38BDF8), secondary: RGBTriple(hex: 0x7DD3FC), container: RGBTriple(hex: 0x0E2233))
        }
        if norm.contains("goose") {
            return AgentBrand(primary: RGBTriple(hex: 0xF59E0B), secondary: RGBTriple(hex: 0xFDE68A), container: RGBTriple(hex: 0x291E0B))
        }
        // Default Redstart Ember / Antigravity brand
        return AgentBrand(primary: RGBTriple(hex: 0xF05A28), secondary: RGBTriple(hex: 0x38BDF8), container: RGBTriple(hex: 0x2A1610))
    }

    static func colors(for phase: HandsFreePhase, agentId: String?) -> HandsFreePhaseColors {
        let b = brand(for: agentId)
        let bg = RGBTriple(hex: 0x040508).mixed(with: b.container, fraction: 0.08)
        let surface = RGBTriple(hex: 0x0C0F16).mixed(with: b.container, fraction: 0.14)

        switch phase {
        case .listening:
            return HandsFreePhaseColors(primary: b.primary, secondary: b.secondary, ambient: b.container, background: bg, surface: surface)
        case .speaking:
            return HandsFreePhaseColors(
                primary: b.secondary,
                secondary: b.primary,
                ambient: b.container.mixed(with: b.primary, fraction: 0.16),
                background: bg,
                surface: surface
            )
        case .thinking:
            return HandsFreePhaseColors(
                primary: b.primary.mixed(with: RGBTriple(hex: 0xFFD166), fraction: 0.28),
                secondary: b.secondary,
                ambient: b.container.mixed(with: RGBTriple(hex: 0x2B1C09), fraction: 0.24),
                background: bg,
                surface: surface
            )
        case .needsInput:
            return HandsFreePhaseColors(
                primary: RGBTriple(hex: 0xFFA952),
                secondary: b.primary,
                ambient: RGBTriple(hex: 0x2E180A),
                background: bg,
                surface: surface
            )
        case .ready:
            return HandsFreePhaseColors(
                primary: b.primary.mixed(with: RGBTriple(hex: 0x64748B), fraction: 0.56),
                secondary: b.secondary.mixed(with: RGBTriple(hex: 0x475569), fraction: 0.62),
                ambient: b.container.mixed(with: RGBTriple(hex: 0x090C14), fraction: 0.65),
                background: bg,
                surface: surface
            )
        case .paused:
            return HandsFreePhaseColors(
                primary: b.primary.mixed(with: RGBTriple(hex: 0x7A8CA3), fraction: 0.70),
                secondary: RGBTriple(hex: 0x53657D),
                ambient: b.container.mixed(with: RGBTriple(hex: 0x080B12), fraction: 0.78),
                background: bg,
                surface: surface
            )
        case .disconnected:
            return HandsFreePhaseColors(
                primary: RGBTriple(hex: 0xE05263),
                secondary: RGBTriple(hex: 0x9C3444),
                ambient: RGBTriple(hex: 0x260E14),
                background: bg,
                surface: surface
            )
        }
    }
}
