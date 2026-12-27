import SwiftUI
import UIKit

/// Full-screen OLED dark Hands-Free Voice Cockpit takeover built for eyes-free driving/walking.
/// Shows strictly a glanceable 1–2 word phase header, a stillness-first reactive audio oscilloscope
/// tap canvas, and a 3-button tactile action dock — zero chat transcripts or readable walls of text.
struct HandsFreeCockpitOverlay: View {
    @Environment(\.scenePhase) private var scenePhase
    @Bindable var store: RedstartAppStore

    @State private var dragOffsetY: CGFloat = 0

    private static let dismissDragThreshold: CGFloat = 110
    private static let labelColor = Color(hex: 0xE6ECF5)
    private static let mutedIconColor = Color(hex: 0xA8B3C5)

    private var coordinator: HandsFreeCockpitCoordinator { store.handsFreeCoordinator }
    private var phase: HandsFreePhase { coordinator.currentPhase }

    var body: some View {
        let colors = HandsFreeBrandTheme.colors(for: phase, agentId: store.activeAgentId)
        let bgColor = colors.background.color
        let surfaceRGB = colors.surface
        let accentRGB = colors.primary
        let accentColor = accentRGB.color

        ZStack {
            // Stationary opaque OLED backdrop blocks touches and chat bleed-through during swipe-down.
            bgColor
                .ignoresSafeArea()

            VStack(spacing: 0) {
                topStatusBar(accent: accentColor)

                HandsFreeOscilloscopeView(
                    phase: phase,
                    audioLevel: coordinator.audioLevel,
                    agentId: store.activeAgentId
                )
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .contentShape(Rectangle())
                .onTapGesture {
                    triggerLightHaptic()
                    coordinator.handlePrimaryAction()
                }
                .accessibilityAddTraits(.isButton)
                .accessibilityLabel(phase.primaryAccessibilityLabel)

                actionDock(
                    accentRGB: accentRGB,
                    surfaceRGB: surfaceRGB,
                    accentColor: accentColor
                )
            }
            .offset(y: dragOffsetY)
            .opacity(1.0 - min(max(dragOffsetY / (Self.dismissDragThreshold * 2.2), 0), 0.45))
            .gesture(
                DragGesture(minimumDistance: 12)
                    .onChanged { value in
                        if value.translation.height > 0 {
                            dragOffsetY = value.translation.height
                        }
                    }
                    .onEnded { value in
                        if value.translation.height >= Self.dismissDragThreshold {
                            triggerExitHaptic()
                            dragOffsetY = 0
                            store.exitHandsFreeMode()
                        } else {
                            withAnimation(.spring(response: 0.32, dampingFraction: 0.78)) {
                                dragOffsetY = 0
                            }
                        }
                    }
            )
        }
        .preferredColorScheme(.dark)
        .animation(.easeInOut(duration: 0.32), value: phase)
        .onChange(of: scenePhase) { _, newPhase in
            coordinator.handleScenePhaseChanged(isForeground: newPhase == .active)
        }
        .onAppear {
            UIApplication.shared.sendAction(
                #selector(UIResponder.resignFirstResponder),
                to: nil,
                from: nil,
                for: nil
            )
        }
    }

    private func topStatusBar(accent: Color) -> some View {
        VStack(spacing: 22) {
            Capsule()
                .fill(Color.white.opacity(0.16))
                .frame(width: 36, height: 4)

            HStack(spacing: 9) {
                Image(systemName: phase.badgeSymbol)
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(accent.opacity(0.88))
                    .accessibilityHidden(true)

                Text(phase.label)
                    .font(.system(size: 17, weight: .medium))
                    .tracking(0.5)
                    .foregroundStyle(Self.labelColor.opacity(0.90))
                    .lineLimit(1)
            }
            .id(phase)
            .transition(.opacity)
            .accessibilityElement(children: .combine)
            .accessibilityLabel(phase.badgeAccessibilityLabel)
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 14)
        .padding(.bottom, 12)
    }

    private func actionDock(
        accentRGB: RGBTriple,
        surfaceRGB: RGBTriple,
        accentColor: Color
    ) -> some View {
        let isPaused = coordinator.isPaused
        let secondaryFill = Color.white.opacity(0.05)
        let pauseFill = isPaused ? surfaceRGB.mixed(with: accentRGB, fraction: 0.12).color : secondaryFill
        let pauseBorder = isPaused ? accentColor.opacity(0.55) : Color.white.opacity(0.08)

        let primaryEnabled = phase != .disconnected
        let isActiveVoice = phase == .listening || phase == .speaking
        let primaryFill: Color
        if !primaryEnabled {
            primaryFill = secondaryFill
        } else if isActiveVoice {
            primaryFill = surfaceRGB.mixed(with: accentRGB, fraction: 0.18).color
        } else {
            primaryFill = surfaceRGB.mixed(with: accentRGB, fraction: 0.10).color
        }
        let primaryBorder = primaryEnabled
            ? accentColor.opacity(isActiveVoice ? 0.62 : 0.38)
            : Color.white.opacity(0.10)

        return HStack {
            Spacer()

            Button {
                triggerLightHaptic()
                coordinator.togglePause()
            } label: {
                Image(systemName: isPaused ? "play.fill" : "pause.fill")
                    .font(.system(size: 22, weight: .semibold))
                    .foregroundStyle(isPaused ? accentColor : Self.mutedIconColor.opacity(0.82))
                    .frame(width: 62, height: 62)
                    .background(pauseFill, in: Circle())
                    .overlay(Circle().stroke(pauseBorder, lineWidth: 1))
            }
            .buttonStyle(.plain)
            .accessibilityLabel(isPaused ? "Resume hands-free listening" : "Pause hands-free listening")

            Spacer()

            Button {
                triggerLightHaptic()
                coordinator.handlePrimaryAction()
            } label: {
                Image(systemName: phase.primaryButtonSymbol)
                    .font(.system(size: 28, weight: .semibold))
                    .foregroundStyle(primaryEnabled ? accentColor : accentColor.opacity(0.65))
                    .frame(width: 76, height: 76)
                    .background(primaryFill, in: Circle())
                    .overlay(Circle().stroke(primaryBorder, lineWidth: 1.5))
            }
            .buttonStyle(.plain)
            .disabled(!primaryEnabled)
            .accessibilityLabel(phase.primaryAccessibilityLabel)

            Spacer()

            Button {
                triggerExitHaptic()
                store.exitHandsFreeMode()
            } label: {
                Image(systemName: "chevron.down")
                    .font(.system(size: 24, weight: .semibold))
                    .foregroundStyle(Self.mutedIconColor.opacity(0.82))
                    .frame(width: 62, height: 62)
                    .background(secondaryFill, in: Circle())
                    .overlay(Circle().stroke(Color.white.opacity(0.08), lineWidth: 1))
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Exit hands-free mode")

            Spacer()
        }
        .padding(.horizontal, 24)
        .padding(.vertical, 32)
    }

    private func triggerLightHaptic() {
        let gen = UIImpactFeedbackGenerator(style: .light)
        gen.impactOccurred()
    }

    private func triggerExitHaptic() {
        let gen = UIImpactFeedbackGenerator(style: .medium)
        gen.impactOccurred()
    }
}
