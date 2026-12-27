import RedstartCore
import SwiftUI
import UIKit

/// End-to-end encrypted Private Shell sheet backed by `RedstartPtyClient` and pure-Rust VT100 snapshots.
struct PrivateShellSheet: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dismiss) private var dismiss

    @Bindable var store: RedstartAppStore
    @State private var controller = PrivateShellController()
    @State private var inputLine: String = ""
    @State private var pendingCloseTab: CorePtyTabSummary?

    private var palette: RedstartPalette { .forScheme(colorScheme) }
    private var extraKeys: [PtyExtraKey] { corePtyExtraKeys() }

    private var effectiveCwd: String {
        WorkspaceFormatters.effectiveCwd(store.activeCwd)
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                statusBar
                if !controller.connectionState.isInsecureTransport,
                   let err = controller.errorMessage,
                   !err.isEmpty {
                    errorBanner(err)
                }
                terminalViewport
                if !controller.connectionState.isInsecureTransport {
                    Divider().overlay(palette.hairline)
                    extraKeysBar
                    Divider().overlay(palette.hairline)
                    commandInputBar
                }
            }
            .background(palette.canvas)
            .navigationTitle(controller.activeTabLabel)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    if !controller.connectionState.isInsecureTransport {
                        tabsMenu
                    }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .task(id: "\(store.activeHost?.id ?? ""):\(store.activeHost?.baseUrl ?? ""):\(store.activeToken ?? "")") {
            guard let host = store.activeHost else { return }
            await controller.bootstrap(
                baseUrl: host.baseUrl,
                token: store.activeToken,
                cwd: effectiveCwd
            )
            #if DEBUG
            if let cmd = DebugDemoLaunchConfig.fromEnvironment()?.ptyCommand, !cmd.isEmpty {
                try? await Task.sleep(for: .seconds(1.4))
                controller.sendText(cmd + "\n")
            }
            #endif
        }
        .onChange(of: effectiveCwd) { _, newCwd in
            controller.updateDefaultCwd(newCwd)
        }
        .onDisappear {
            controller.dismissCleanup()
        }
        .alert(
            "Close Shell Tab?",
            isPresented: Binding(
                get: { pendingCloseTab != nil },
                set: { if !$0 { pendingCloseTab = nil } }
            ),
            presenting: pendingCloseTab
        ) { tab in
            Button("Close Tab", role: .destructive) {
                pendingCloseTab = nil
                Task { await controller.closeTab(tab) }
            }
            Button("Cancel", role: .cancel) {
                pendingCloseTab = nil
            }
        } message: { tab in
            Text("Terminate '\(tab.label.isEmpty ? tab.sessionId : tab.label)' on the host?")
        }
    }

    private var tabsMenu: some View {
        Menu {
            Button {
                controller.connectNewTab(label: nil, persistent: true)
            } label: {
                Label("New Shell Tab", systemImage: "plus.rectangle")
            }
            Button {
                controller.connectNewTab(label: "Temporary", persistent: false)
            } label: {
                Label("New Temporary Tab", systemImage: "clock")
            }

            if !controller.tabs.isEmpty {
                Divider()
                ForEach(controller.tabs, id: \.sessionId) { tab in
                    Button {
                        controller.attachTab(tab)
                    } label: {
                        let title = tab.label.isEmpty ? String(tab.sessionId.prefix(8)) : tab.label
                        let suffix = tab.persistent ? " (Pinned)" : ""
                        Label(
                            "\(title)\(suffix)",
                            systemImage: tab.sessionId == controller.activeTabId
                                ? "checkmark.circle.fill"
                                : "terminal"
                        )
                    }
                }
                if let active = controller.tabs.first(where: { $0.sessionId == controller.activeTabId }) {
                    Divider()
                    Button(role: .destructive) {
                        pendingCloseTab = active
                    } label: {
                        Label("Close Active Tab", systemImage: "xmark.circle")
                    }
                }
            }
        } label: {
            Label(
                controller.tabs.isEmpty ? "Tabs" : "Tabs (\(controller.tabs.count))",
                systemImage: "terminal"
            )
            .font(.subheadline)
        }
    }

    private var statusBar: some View {
        let statusIcon: String = if controller.connectionState.isLive {
            "lock.shield.fill"
        } else if controller.connectionState.isInsecureTransport {
            "lock.slash"
        } else {
            "bolt.slash"
        }
        let statusTint: Color = if controller.connectionState.isLive {
            palette.okText
        } else if controller.connectionState.isInsecureTransport {
            palette.errText
        } else {
            palette.warnText
        }
        return HStack(spacing: 8) {
            HStack(spacing: 5) {
                Image(systemName: statusIcon)
                    .font(.caption2)
                    .foregroundStyle(statusTint)
                Text(controller.connectionState.statusLabel)
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(palette.primaryText)
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .background(palette.tonalFill, in: Capsule())

            if let fp = controller.connectionState.fingerprint, !fp.isEmpty {
                Text(PrivateShellSecurity.shortFingerprint(fp))
                    .font(.caption2.monospaced())
                    .foregroundStyle(palette.secondaryText)
                    .lineLimit(1)
            }

            if let proc = controller.foregroundProcess, !proc.isEmpty {
                Text("· \(proc)")
                    .font(.caption2.monospaced().weight(.medium))
                    .foregroundStyle(palette.infoText)
                    .lineLimit(1)
            }

            Spacer()

            if case .reconnecting = controller.connectionState {
                Button("Retry") { controller.reconnectNow() }
                    .font(.caption2.weight(.semibold))
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
            } else if case .exited = controller.connectionState {
                Button("Restart") {
                    controller.connectNewTab(label: nil, persistent: controller.activeTabPersistent)
                }
                .font(.caption2.weight(.semibold))
                .buttonStyle(.bordered)
                .controlSize(.mini)
            } else if case .failed = controller.connectionState {
                Button("Retry") { controller.reconnectNow() }
                    .font(.caption2.weight(.semibold))
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
            } else if case .idle = controller.connectionState, !controller.isLoadingTabs {
                Button("Reconnect") { controller.reconnectNow() }
                    .font(.caption2.weight(.semibold))
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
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

    private var terminalViewport: some View {
        let termBg = colorScheme == .dark ? Color(hex: 0x0D1117) : Color(hex: 0xF8FAFC)
        let termFg = colorScheme == .dark ? Color(hex: 0xE6EDF3) : Color(hex: 0x1E293B)
        let fontPt = max(11.0, store.chatTextSize.codePointSize - 1.0)

        return GeometryReader { geo in
            ZStack(alignment: .bottomTrailing) {
                ScrollView([.vertical, .horizontal], showsIndicators: true) {
                    if let snap = controller.snapshot {
                        LazyVStack(alignment: .leading, spacing: 1) {
                            ForEach(Array(snap.lines.enumerated()), id: \.offset) { _, row in
                                Text(
                                    PrivateShellScreenRenderer.renderRow(
                                        row,
                                        darkTheme: colorScheme == .dark,
                                        defaultForeground: termFg,
                                        defaultBackground: termBg,
                                        cursorColor: palette.primary
                                    )
                                )
                                .font(.custom("Monaspace Neon Var", size: fontPt))
                                .textSelection(.enabled)
                            }
                        }
                        .padding(.horizontal, 8)
                        .padding(.vertical, 6)
                        .frame(minWidth: geo.size.width, alignment: .leading)
                    } else if case .insecureTransport(let reason) = controller.connectionState {
                        ContentUnavailableView {
                            Label("HTTPS/WSS Required", systemImage: "lock.slash")
                        } description: {
                            Text(reason)
                        }
                        .frame(width: geo.size.width, height: max(220, geo.size.height))
                    } else if controller.connectionState.isConnectingOrReconnecting || controller.isLoadingTabs {
                        VStack(spacing: 10) {
                            ProgressView()
                            Text("Establishing E2EE terminal session…")
                                .font(.caption)
                                .foregroundStyle(palette.secondaryText)
                        }
                        .frame(width: geo.size.width, height: max(180, geo.size.height))
                    } else if case .failed(let reason) = controller.connectionState {
                        ContentUnavailableView {
                            Label("Connection Failed", systemImage: "exclamationmark.triangle")
                        } description: {
                            Text(reason)
                        } actions: {
                            Button("Retry") { controller.reconnectNow() }
                                .buttonStyle(.borderedProminent)
                        }
                        .frame(width: geo.size.width, height: max(220, geo.size.height))
                    } else if case .exited(let code) = controller.connectionState {
                        ContentUnavailableView {
                            Label("Shell Exited (\(code))", systemImage: "terminal")
                        } description: {
                            Text("Start a fresh encrypted shell session on this host.")
                        } actions: {
                            Button("Restart Shell") {
                                controller.connectNewTab(label: nil, persistent: controller.activeTabPersistent)
                            }
                            .buttonStyle(.borderedProminent)
                        }
                        .frame(width: geo.size.width, height: max(220, geo.size.height))
                    } else {
                        ContentUnavailableView {
                            Label("Disconnected", systemImage: "terminal")
                        } description: {
                            Text("Connect to open an encrypted Private Shell tab.")
                        } actions: {
                            Button("Start Shell") { controller.reconnectNow() }
                                .buttonStyle(.borderedProminent)
                        }
                        .frame(width: geo.size.width, height: max(220, geo.size.height))
                    }
                }
                .background(termBg)

                if let snap = controller.snapshot, snap.scrollbackOffset > 0 {
                    Button {
                        controller.setScrollback(0)
                    } label: {
                        Label("Live (↑\(snap.scrollbackOffset))", systemImage: "arrow.down.to.line")
                            .font(.caption2.weight(.semibold))
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.mini)
                    .padding(10)
                }
            }
            .onAppear {
                let grid = PrivateShellGridMath.computeGrid(size: geo.size, fontPointSize: fontPt)
                controller.updateViewportSize(cols: grid.cols, rows: grid.rows)
            }
            .onChange(of: geo.size) { _, newSize in
                let grid = PrivateShellGridMath.computeGrid(size: newSize, fontPointSize: fontPt)
                controller.updateViewportSize(cols: grid.cols, rows: grid.rows)
            }
        }
    }

    private var extraKeysBar: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                Button {
                    controller.ctrlArmed.toggle()
                } label: {
                    Text("Ctrl")
                        .font(.caption.monospaced().weight(.semibold))
                        .padding(.horizontal, 10)
                        .padding(.vertical, 6)
                        .background(
                            controller.ctrlArmed ? palette.primary : palette.tonalFill,
                            in: RoundedRectangle(cornerRadius: 7)
                        )
                        .foregroundStyle(controller.ctrlArmed ? palette.onPrimary : palette.primaryText)
                }
                .buttonStyle(.plain)

                ForEach(extraKeys, id: \.label) { key in
                    Button {
                        controller.sendExtraKey(key)
                    } label: {
                        Text(key.label)
                            .font(.caption.monospaced().weight(.medium))
                            .padding(.horizontal, 9)
                            .padding(.vertical, 6)
                            .background(palette.tonalFill, in: RoundedRectangle(cornerRadius: 7))
                            .foregroundStyle(palette.primaryText)
                    }
                    .buttonStyle(.plain)
                }

                Button {
                    if let pasted = UIPasteboard.general.string, !pasted.isEmpty {
                        controller.sendText(pasted)
                    }
                } label: {
                    Label("Paste", systemImage: "doc.on.clipboard")
                        .font(.caption.weight(.medium))
                        .padding(.horizontal, 9)
                        .padding(.vertical, 6)
                        .background(palette.tonalFill, in: RoundedRectangle(cornerRadius: 7))
                        .foregroundStyle(palette.primaryText)
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 7)
        }
        .background(palette.chromeSurface)
    }

    private var commandInputBar: some View {
        HStack(spacing: 8) {
            TextField(
                controller.ctrlArmed ? "Ctrl+key…" : "Type command or input…",
                text: $inputLine
            )
            .font(RedstartTypography.codeFont(size: store.chatTextSize))
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .submitLabel(.send)
            .onSubmit {
                submitCommandLine()
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .background(palette.elevatedSurface, in: RoundedRectangle(cornerRadius: 9))
            .overlay(RoundedRectangle(cornerRadius: 9).stroke(palette.hairline, lineWidth: 1))

            Button {
                submitCommandLine()
            } label: {
                Image(systemName: "return")
                    .font(.subheadline.weight(.semibold))
                    .frame(width: 34, height: 34)
                    .background(palette.primary, in: RoundedRectangle(cornerRadius: 9))
                    .foregroundStyle(palette.onPrimary)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Send Line")
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(palette.chromeSurface)
    }

    private func submitCommandLine() {
        let payload = controller.ctrlArmed ? inputLine : "\(inputLine)\r"
        controller.sendText(payload)
        inputLine = ""
    }
}
