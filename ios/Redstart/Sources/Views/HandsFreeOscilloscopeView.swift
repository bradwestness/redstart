import Observation
import SwiftUI

/// Stillness-first OLED oscilloscope canvas matching Redstart Android's `HandsFreeModeOscilloscope`.
/// Remains dead-flat during quiet/paused/ready/offline states to avoid peripheral motion distraction
/// and pauses its `TimelineView` animation clock whenever no motion or shimmer is needed.
struct HandsFreeOscilloscopeView: View {
    let phase: HandsFreePhase
    let audioLevel: Double
    let agentId: String?

    @State private var clock = OscilloscopeClockState()

    private var normalizedLevel: Float {
        HandsFreeOscilloscopeMath.normalizeAudioLevel(audioLevel)
    }

    private var needsContinuousAnimation: Bool {
        HandsFreeOscilloscopeMath.phaseNeedsContinuousAnimation(
            phase: phase,
            normalizedLevel: normalizedLevel
        )
    }

    private var shouldAnimate: Bool {
        clock.shouldAnimate(needsContinuous: needsContinuousAnimation)
    }

    var body: some View {
        let colors = HandsFreeBrandTheme.colors(for: phase, agentId: agentId)
        let primaryColor = colors.primary.color
        let secondaryColor = colors.secondary.color
        let ambientColor = colors.ambient.color
        let needsContinuous = needsContinuousAnimation

        TimelineView(.animation(paused: !shouldAnimate)) { timeline in
            Canvas { context, size in
                let w = size.width
                let h = size.height
                guard w > 0, h > 0 else { return }

                let sample = clock.advance(
                    now: timeline.date,
                    phase: phase,
                    normalizedLevel: normalizedLevel
                )
                if let settleGen = clock.shouldScheduleSettleStop(needsContinuous: needsContinuous) {
                    let clockRef = clock
                    Task { @MainActor in
                        clockRef.completeSettleStop(generation: settleGen)
                    }
                }
                let centerY = h * 0.5
                let maxDeflection = min(h * 0.16, w * 0.22)

                drawAmbientGlow(
                    context: &context,
                    center: CGPoint(x: w * 0.5, y: centerY),
                    radius: min(w, h) * 0.48,
                    ambientColor: ambientColor,
                    amplitude: CGFloat(sample.amplitude)
                )

                if sample.amplitude > HandsFreeOscilloscopeMath.stillAmplitudeEpsilon {
                    drawHorizonLine(
                        context: &context,
                        width: w,
                        centerY: centerY,
                        color: primaryColor,
                        opacity: 0.08,
                        lineWidth: 1.5
                    )

                    let secondaryPath = buildWavePath(
                        width: w,
                        centerY: centerY,
                        maxDeflection: maxDeflection,
                        phase: phase,
                        amplitude: sample.amplitude,
                        timeSec: sample.timeSec,
                        harmonicIndex: 1
                    )
                    let primaryPath = buildWavePath(
                        width: w,
                        centerY: centerY,
                        maxDeflection: maxDeflection,
                        phase: phase,
                        amplitude: sample.amplitude,
                        timeSec: sample.timeSec,
                        harmonicIndex: 0
                    )

                    context.stroke(
                        secondaryPath,
                        with: horizontalFadeShading(color: secondaryColor.opacity(0.22), width: w),
                        style: StrokeStyle(lineWidth: 1.3, lineCap: .round, lineJoin: .round)
                    )
                    context.stroke(
                        primaryPath,
                        with: horizontalFadeShading(color: primaryColor.opacity(0.14), width: w),
                        style: StrokeStyle(lineWidth: 7.0, lineCap: .round, lineJoin: .round)
                    )
                    context.stroke(
                        primaryPath,
                        with: horizontalFadeShading(color: primaryColor.opacity(0.90), width: w),
                        style: StrokeStyle(lineWidth: 2.2, lineCap: .round, lineJoin: .round)
                    )
                } else {
                    drawStillHorizon(
                        context: &context,
                        width: w,
                        centerY: centerY,
                        phase: phase,
                        primaryColor: primaryColor,
                        timeSec: sample.timeSec
                    )
                }
            }
        }
        .onChange(of: needsContinuous) { _, active in
            clock.syncAnimationRequirement(needsContinuous: active)
        }
    }

    private func horizontalFadeShading(color: Color, width: CGFloat) -> GraphicsContext.Shading {
        .linearGradient(
            Gradient(stops: [
                .init(color: .clear, location: 0.0),
                .init(color: color, location: 0.16),
                .init(color: color, location: 0.84),
                .init(color: .clear, location: 1.0),
            ]),
            startPoint: .zero,
            endPoint: CGPoint(x: max(width, 1), y: 0)
        )
    }

    private func drawAmbientGlow(
        context: inout GraphicsContext,
        center: CGPoint,
        radius: CGFloat,
        ambientColor: Color,
        amplitude: CGFloat
    ) {
        let glowOpacity = min(max(0.10 + 0.14 * amplitude, 0), 0.24)
        let r = max(radius, 1)
        let rect = CGRect(x: center.x - r, y: center.y - r, width: r * 2, height: r * 2)
        context.fill(
            Path(ellipseIn: rect),
            with: .radialGradient(
                Gradient(colors: [ambientColor.opacity(glowOpacity), .clear]),
                center: center,
                startRadius: 0,
                endRadius: r
            )
        )
    }

    private func drawHorizonLine(
        context: inout GraphicsContext,
        width: CGFloat,
        centerY: CGFloat,
        color: Color,
        opacity: Double,
        lineWidth: CGFloat,
        dash: [CGFloat] = []
    ) {
        var path = Path()
        path.move(to: CGPoint(x: 0, y: centerY))
        path.addLine(to: CGPoint(x: width, y: centerY))
        context.stroke(
            path,
            with: horizontalFadeShading(color: color.opacity(opacity), width: width),
            style: StrokeStyle(lineWidth: lineWidth, lineCap: .round, dash: dash)
        )
    }

    private func drawStillHorizon(
        context: inout GraphicsContext,
        width: CGFloat,
        centerY: CGFloat,
        phase: HandsFreePhase,
        primaryColor: Color,
        timeSec: Float
    ) {
        let coreOpacity = HandsFreeOscilloscopeMath.stillHorizonCoreOpacity(for: phase)
        switch phase {
        case .disconnected:
            drawHorizonLine(
                context: &context,
                width: width,
                centerY: centerY,
                color: primaryColor,
                opacity: coreOpacity,
                lineWidth: 1.8,
                dash: [10, 10]
            )
        case .paused:
            drawHorizonLine(
                context: &context,
                width: width,
                centerY: centerY,
                color: primaryColor,
                opacity: coreOpacity,
                lineWidth: 1.6
            )
        case .ready, .speaking:
            drawHorizonLine(
                context: &context,
                width: width,
                centerY: centerY,
                color: primaryColor,
                opacity: coreOpacity,
                lineWidth: 1.8
            )
        case .listening:
            drawHorizonLine(
                context: &context,
                width: width,
                centerY: centerY,
                color: primaryColor,
                opacity: 0.14,
                lineWidth: 6.0
            )
            drawHorizonLine(
                context: &context,
                width: width,
                centerY: centerY,
                color: primaryColor,
                opacity: coreOpacity,
                lineWidth: 2.0
            )
        case .thinking:
            drawHorizonLine(
                context: &context,
                width: width,
                centerY: centerY,
                color: primaryColor,
                opacity: 0.24,
                lineWidth: 1.5
            )
            let centerNorm = Double(0.5 + 0.32 * sin(timeSec * 1.65))
            let startStop = min(max(centerNorm - 0.16, 0.0), 1.0)
            let midStop = min(max(centerNorm, 0.0), 1.0)
            let endStop = min(max(centerNorm + 0.16, 0.0), 1.0)
            var pulsePath = Path()
            pulsePath.move(to: CGPoint(x: 0, y: centerY))
            pulsePath.addLine(to: CGPoint(x: width, y: centerY))
            context.stroke(
                pulsePath,
                with: .linearGradient(
                    Gradient(stops: [
                        .init(color: .clear, location: 0.0),
                        .init(color: .clear, location: startStop),
                        .init(color: primaryColor.opacity(coreOpacity), location: midStop),
                        .init(color: .clear, location: endStop),
                        .init(color: .clear, location: 1.0),
                    ]),
                    startPoint: .zero,
                    endPoint: CGPoint(x: max(width, 1), y: 0)
                ),
                style: StrokeStyle(lineWidth: 2.4, lineCap: .round)
            )
        case .needsInput:
            let breath = Double(0.5 + 0.5 * sin(timeSec * 1.85))
            drawHorizonLine(
                context: &context,
                width: width,
                centerY: centerY,
                color: primaryColor,
                opacity: 0.16 + 0.14 * breath,
                lineWidth: 6.0
            )
            drawHorizonLine(
                context: &context,
                width: width,
                centerY: centerY,
                color: primaryColor,
                opacity: coreOpacity + 0.38 * breath,
                lineWidth: 2.0
            )
        }
    }

    private func buildWavePath(
        width: CGFloat,
        centerY: CGFloat,
        maxDeflection: CGFloat,
        phase: HandsFreePhase,
        amplitude: Float,
        timeSec: Float,
        harmonicIndex: Int
    ) -> Path {
        let segments = 100
        var path = Path()
        for i in 0...segments {
            let xNorm = Float(i) / Float(segments)
            let x = CGFloat(xNorm) * width
            let ySample = HandsFreeOscilloscopeMath.sampleWaveY(
                xNorm: xNorm,
                phase: phase,
                amplitude: amplitude,
                timeSec: timeSec,
                harmonicIndex: harmonicIndex
            )
            let y = centerY - CGFloat(ySample) * maxDeflection
            if i == 0 {
                path.move(to: CGPoint(x: x, y: y))
            } else {
                path.addLine(to: CGPoint(x: x, y: y))
            }
        }
        return path
    }
}

/// Mutable per-frame smoother stored outside SwiftUI view structs so `Canvas` draws smoothly at 60/120Hz.
/// Exposes only a single observable `isSettling` flag so `TimelineView` pauses once amplitude decays to zero
/// without triggering per-frame SwiftUI body invalidations.
@MainActor
@Observable
final class OscilloscopeClockState {
    private(set) var isSettling: Bool = false

    @ObservationIgnored private var lastDate: Date?
    @ObservationIgnored private(set) var timeSec: Float = 0
    @ObservationIgnored private(set) var amplitude: Float = 0
    @ObservationIgnored private var settleStopPending = false
    @ObservationIgnored private var settleGen: UInt64 = 0

    func shouldAnimate(needsContinuous: Bool) -> Bool {
        needsContinuous || isSettling
    }

    func syncAnimationRequirement(needsContinuous: Bool) {
        settleGen &+= 1
        settleStopPending = false
        if !needsContinuous && amplitude > 0 {
            if !isSettling {
                isSettling = true
            }
        } else if needsContinuous && isSettling {
            isSettling = false
        }
    }

    func advance(
        now: Date,
        phase: HandsFreePhase,
        normalizedLevel: Float
    ) -> (amplitude: Float, timeSec: Float) {
        let dt: Float
        if let prev = lastDate {
            dt = Float(min(max(now.timeIntervalSince(prev), 0), Double(HandsFreeOscilloscopeMath.maxFrameDtSec)))
        } else {
            dt = 1.0 / 60.0
        }
        lastDate = now
        timeSec = (timeSec + dt).truncatingRemainder(dividingBy: 3600)
        let target = HandsFreeOscilloscopeMath.targetEnvelope(
            phase: phase,
            normalizedLevel: normalizedLevel,
            timeSec: timeSec
        )
        amplitude = HandsFreeOscilloscopeMath.smoothAmplitude(
            current: amplitude,
            target: target,
            dtSeconds: dt
        )
        return (amplitude, timeSec)
    }

    func shouldScheduleSettleStop(needsContinuous: Bool) -> UInt64? {
        guard isSettling, !needsContinuous, amplitude == 0, !settleStopPending else {
            return nil
        }
        settleStopPending = true
        settleGen &+= 1
        return settleGen
    }

    func completeSettleStop(generation: UInt64) {
        guard generation == settleGen else { return }
        settleStopPending = false
        if amplitude == 0 && isSettling {
            isSettling = false
        }
    }
}
