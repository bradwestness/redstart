import RedstartCore
import SwiftUI

/// Sandboxed E2EE Virtual Browser sheet backed by `RedstartVirtualDisplayClient`.
struct VirtualDisplaySheet: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dismiss) private var dismiss

    @Bindable var store: RedstartAppStore
    @State private var controller = VirtualDisplayController()
    @State private var urlDraft: String = ""
    @State private var typeDraft: String = ""
    @State private var showKeyboardControls: Bool = false
    @State private var showCloseConfirm: Bool = false

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                statusHeaderBar
                if let err = controller.errorMessage, !err.isEmpty {
                    errorBanner(err)
                }
                if let reason = controller.activeSummary?.takeoverReason, !reason.isEmpty {
                    takeoverBanner(reason)
                }
                if controller.activeSummary != nil {
                    urlNavigationBar
                    Divider().overlay(palette.hairline)
                    viewportCanvas
                    Divider().overlay(palette.hairline)
                    controlArbitrationBar
                    if showKeyboardControls && controller.isHumanControl {
                        Divider().overlay(palette.hairline)
                        humanInputBar
                    }
                } else {
                    emptyBrowserState
                }
            }
            .background(palette.canvas)
            .navigationTitle("Virtual Browser")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    sessionsMenu
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .task(id: "\(store.connectionEpoch):\(store.activeHost?.id ?? ""):\(store.activeHost?.baseUrl ?? ""):\(store.activeToken ?? "")") {
            guard let host = store.activeHost else { return }
            await controller.bootstrap(baseUrl: host.baseUrl, token: store.activeToken)
            if let url = controller.activeSummary?.url {
                urlDraft = url
            }
        }
        .onChange(of: controller.activeSummary?.url) { _, newUrl in
            if let newUrl, !newUrl.isEmpty {
                urlDraft = newUrl
            }
        }
        .onDisappear {
            controller.dismissCleanup()
        }
        .alert("Destroy Virtual Browser?", isPresented: $showCloseConfirm) {
            Button("Destroy", role: .destructive) {
                Task { await controller.closeActiveSession() }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Close this sandboxed headless browser session and discard its temporary profile?")
        }
    }

    private var sessionsMenu: some View {
        Menu {
            Button {
                Task { await controller.createAndConnect() }
            } label: {
                Label("New Virtual Browser", systemImage: "plus.square")
            }
            .disabled(!controller.browserAvailable || controller.isLoading)

            Button {
                Task { await controller.refreshSessions(autoAttach: false) }
            } label: {
                Label("Refresh Sessions", systemImage: "arrow.clockwise")
            }

            if !controller.sessions.isEmpty {
                Divider()
                ForEach(controller.sessions, id: \.id) { session in
                    Button {
                        controller.attach(summary: session)
                    } label: {
                        let label = session.title.isEmpty
                            ? (session.url.isEmpty ? String(session.id.prefix(8)) : session.url)
                            : session.title
                        Label(
                            label,
                            systemImage: session.id == controller.activeSummary?.id
                                ? "checkmark.circle.fill"
                                : "globe"
                        )
                    }
                }
            }

            if controller.activeSummary != nil {
                Divider()
                Button(role: .destructive) {
                    showCloseConfirm = true
                } label: {
                    Label("Destroy Browser", systemImage: "trash")
                }
            }
        } label: {
            Label(
                controller.sessions.isEmpty ? "Sessions" : "Sessions (\(controller.sessions.count))",
                systemImage: "globe"
            )
            .font(.subheadline)
        }
    }

    private var statusHeaderBar: some View {
        let modeColor = VirtualDisplayMath.controlModeColor(
            controller.activeSummary?.controlMode,
            palette: palette
        )
        return HStack(spacing: 8) {
            HStack(spacing: 5) {
                Circle()
                    .fill(modeColor)
                    .frame(width: 7, height: 7)
                Text(VirtualDisplayMath.controlModeLabel(controller.activeSummary?.controlMode))
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(palette.primaryText)
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .background(palette.tonalFill, in: Capsule())

            if let fp = controller.fingerprint, !fp.isEmpty {
                HStack(spacing: 3) {
                    Image(systemName: "lock.shield.fill")
                        .font(.caption2)
                        .foregroundStyle(palette.okText)
                    Text(VirtualDisplayMath.shortFingerprint(fp))
                        .font(.caption2.monospaced())
                        .foregroundStyle(palette.secondaryText)
                }
            }

            Spacer()

            if controller.isLoading {
                ProgressView().controlSize(.mini)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .background(palette.chromeSurface)
    }

    private func errorBanner(_ message: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(palette.errText)
            Text(message)
                .font(.caption)
                .foregroundStyle(palette.errText)
                .lineLimit(2)
            Spacer()
            Button {
                controller.errorMessage = nil
            } label: {
                Image(systemName: "xmark")
                    .font(.caption2)
                    .foregroundStyle(palette.secondaryText)
            }
            .buttonStyle(.plain)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(palette.errText.opacity(0.10))
    }

    private func takeoverBanner(_ reason: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "hand.raised.fill")
                .foregroundStyle(palette.cautionText)
            Text(reason)
                .font(.caption.weight(.medium))
                .foregroundStyle(palette.primaryText)
                .lineLimit(2)
            Spacer()
            if !controller.isHumanControl {
                Button("Take Control") {
                    controller.setControlMode(.humanControl)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.mini)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .background(palette.cautionText.opacity(0.14))
    }

    private var urlNavigationBar: some View {
        HStack(spacing: 6) {
            Button { controller.history("back") } label: {
                Image(systemName: "chevron.left")
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .accessibilityLabel("Back")

            Button { controller.history("forward") } label: {
                Image(systemName: "chevron.right")
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .accessibilityLabel("Forward")

            Button { controller.history("reload") } label: {
                Image(systemName: "arrow.clockwise")
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .accessibilityLabel("Reload")

            TextField("https://example.com", text: $urlDraft)
                .font(.caption.monospaced())
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .keyboardType(.URL)
                .submitLabel(.go)
                .onSubmit { controller.navigate(rawUrl: urlDraft) }
                .padding(.horizontal, 9)
                .padding(.vertical, 6)
                .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).stroke(palette.hairline, lineWidth: 1))

            Button("Go") {
                controller.navigate(rawUrl: urlDraft)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.small)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(palette.chromeSurface)
    }

    private var viewportCanvas: some View {
        GeometryReader { outerGeo in
            let fitted = VirtualDisplayMath.fittedViewportSize(
                containerSize: outerGeo.size,
                viewportWidth: controller.frameWidth,
                viewportHeight: controller.frameHeight,
                padding: 10
            )
            ZStack {
                if let image = controller.frameImage {
                    ZStack(alignment: .topLeading) {
                        Image(uiImage: image)
                            .resizable()
                            .frame(width: fitted.width, height: fitted.height)

                        if let reticle = controller.reticle {
                            let pos = VirtualDisplayMath.mapViewportToOverlay(
                                x: reticle.x,
                                y: reticle.y,
                                boxSize: fitted,
                                viewportWidth: controller.frameWidth,
                                viewportHeight: controller.frameHeight
                            )
                            reticleOverlay(reticle: reticle, at: pos)
                        }
                    }
                    .frame(width: fitted.width, height: fitted.height)
                    .contentShape(Rectangle())
                    .gesture(
                        SpatialTapGesture()
                            .onEnded { value in
                                controller.tapAt(point: value.location, in: fitted)
                            }
                    )
                    .simultaneousGesture(
                        DragGesture(minimumDistance: 16)
                            .onEnded { value in
                                controller.scrollAt(
                                    point: value.startLocation,
                                    in: fitted,
                                    deltaX: Double(-value.translation.width * 2.0),
                                    deltaY: Double(-value.translation.height * 2.0)
                                )
                            }
                    )
                } else {
                    VStack(spacing: 10) {
                        ProgressView()
                        Text("Waiting for E2EE browser frame…")
                            .font(.caption)
                            .foregroundStyle(palette.secondaryText)
                    }
                }
            }
            .frame(width: outerGeo.size.width, height: outerGeo.size.height)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.black.opacity(colorScheme == .dark ? 0.35 : 0.06))
    }

    private func reticleOverlay(reticle: CoreDisplayReticle, at point: CGPoint) -> some View {
        VStack(spacing: 3) {
            Circle()
                .stroke(palette.primary, lineWidth: 2.5)
                .background(Circle().fill(palette.primary.opacity(0.22)))
                .frame(width: 24, height: 24)
            if let label = reticle.label, !label.isEmpty {
                Text(label)
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(.white)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(palette.primary, in: Capsule())
            }
        }
        .position(point)
        .allowsHitTesting(false)
    }

    private var controlArbitrationBar: some View {
        HStack(spacing: 8) {
            if controller.isHumanControl {
                Button {
                    controller.setControlMode(.agentAutonomous)
                } label: {
                    Label("Hand Back", systemImage: "arrow.uturn.left.circle.fill")
                        .font(.caption.weight(.semibold))
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
            } else {
                Button {
                    controller.setControlMode(.humanControl)
                } label: {
                    Label("Take Control", systemImage: "hand.point.up.left.fill")
                        .font(.caption.weight(.semibold))
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
            }

            Button {
                let isPaused = controller.activeSummary?.controlMode == VirtualDisplayControlMode.paused.rawValue
                controller.setControlMode(isPaused ? .agentAutonomous : .paused)
            } label: {
                let isPaused = controller.activeSummary?.controlMode == VirtualDisplayControlMode.paused.rawValue
                Label(isPaused ? "Resume" : "Pause", systemImage: isPaused ? "play.fill" : "pause.fill")
                    .font(.caption.weight(.semibold))
            }
            .buttonStyle(.bordered)
            .controlSize(.small)

            Spacer()

            if controller.isHumanControl {
                Button {
                    showKeyboardControls.toggle()
                } label: {
                    Label("Keys", systemImage: showKeyboardControls ? "keyboard.chevron.compact.down" : "keyboard")
                        .font(.caption.weight(.semibold))
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(palette.chromeSurface)
    }

    private var humanInputBar: some View {
        VStack(spacing: 6) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(VirtualDisplayQuickKey.defaults) { key in
                        Button(key.label) {
                            controller.sendKey(key.keyName)
                        }
                        .font(.caption.monospaced().weight(.medium))
                        .buttonStyle(.bordered)
                        .controlSize(.mini)
                    }
                }
                .padding(.horizontal, 10)
            }

            HStack(spacing: 8) {
                TextField("Type into focused browser element…", text: $typeDraft)
                    .font(.subheadline)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.send)
                    .onSubmit {
                        controller.sendText(typeDraft)
                        typeDraft = ""
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 7)
                    .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).stroke(palette.hairline, lineWidth: 1))

                Button("Send") {
                    controller.sendText(typeDraft)
                    typeDraft = ""
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .disabled(typeDraft.isEmpty)
            }
            .padding(.horizontal, 10)
        }
        .padding(.vertical, 7)
        .background(palette.chromeSurface)
    }

    private var emptyBrowserState: some View {
        let hasSessions = !controller.sessions.isEmpty
        return ContentUnavailableView {
            Label(
                hasSessions
                    ? "Virtual Browser Disconnected"
                    : (controller.browserAvailable ? "No Virtual Browser Open" : "No Headless Browser Detected"),
                systemImage: "globe"
            )
        } description: {
            Text(
                hasSessions
                    ? "Reconnect to an active browser session on the host or launch a new one."
                    : (controller.browserAvailable
                        ? "Launch an isolated headless Chromium session on the host with live E2EE streaming."
                        : "Install Chrome, Chromium, Brave, or Edge on the host (or set REDSTART_BROWSER_BIN).")
            )
        } actions: {
            if let first = controller.sessions.first {
                Button("Reconnect") {
                    controller.attach(summary: first)
                }
                .buttonStyle(.borderedProminent)
                .disabled(controller.isLoading)
                if controller.browserAvailable {
                    Button("Launch New") {
                        Task { await controller.createAndConnect() }
                    }
                    .buttonStyle(.bordered)
                    .disabled(controller.isLoading)
                }
            } else if controller.browserAvailable {
                Button("Launch Virtual Browser") {
                    Task { await controller.createAndConnect() }
                }
                .buttonStyle(.borderedProminent)
                .disabled(controller.isLoading)
            }
        }
    }
}
