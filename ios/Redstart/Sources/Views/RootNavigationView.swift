import SwiftUI

struct RootNavigationView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    @State private var columnVisibility: NavigationSplitViewVisibility = {
        #if DEBUG
        if let col = DebugDemoLaunchConfig.fromEnvironment()?.column {
            switch col {
            case "detail": return .detailOnly
            case "sidebar": return .all
            default: break
            }
        }
        #endif
        return .automatic
    }()

    @State private var preferredCompactColumn: NavigationSplitViewColumn = {
        #if DEBUG
        if DebugDemoLaunchConfig.fromEnvironment()?.column == "sidebar" {
            return .sidebar
        }
        #endif
        return .detail
    }()

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    var body: some View {
        ZStack {
            Group {
                if store.savedHosts.isEmpty {
                    onboardingView
                } else {
                    NavigationSplitView(
                        columnVisibility: $columnVisibility,
                        preferredCompactColumn: $preferredCompactColumn
                    ) {
                        SidebarView(store: store) {
                            columnVisibility = .detailOnly
                            preferredCompactColumn = .detail
                        }
                    } detail: {
                        ChatTimelineView(store: store)
                    }
                    .navigationSplitViewStyle(.balanced)
                }
            }
            .accessibilityHidden(store.isHandsFreeMode)
            .allowsHitTesting(!store.isHandsFreeMode)

            if store.isHandsFreeMode {
                HandsFreeCockpitOverlay(store: store)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                    .zIndex(100)
            }
        }
        .animation(.easeInOut(duration: 0.24), value: store.isHandsFreeMode)
        .sheet(isPresented: $store.showHostSetupSheet, onDismiss: {
            store.promoteQueuedPairingIfReady()
        }) {
            HostSetupSheet(store: store)
        }
        .sheet(isPresented: $store.showNewSessionSheet, onDismiss: {
            store.promoteQueuedPairingIfReady()
        }) {
            NewSessionSheet(store: store)
        }
        .sheet(isPresented: $store.showQRScannerSheet, onDismiss: {
            store.promoteQueuedPairingIfReady()
        }) {
            QRCodeScannerSheet { scanned in
                _ = store.applyPairingUriString(scanned, dismissSheets: false)
            }
        }
        .sheet(item: $store.activeUtilitySheet, onDismiss: {
            store.promoteQueuedPairingIfReady()
        }) { sheet in
            switch sheet {
            case .attention:
                AttentionInboxSheet(store: store)
            case .agentHub:
                AgentHubSheet(store: store)
            case .usageAndQuota:
                UsageAndQuotaSheet(store: store)
            case .fleetHealth:
                FleetHealthSheet(store: store)
            case .fleetPowerTools:
                FleetPowerToolsSheet(store: store)
            case .workspaceInspector:
                WorkspaceInspectorSheet(store: store)
            case .privateShell:
                PrivateShellSheet(store: store)
            case .virtualBrowser:
                VirtualDisplaySheet(store: store)
            case .dynamicPanels:
                DynamicPanelsSheet(store: store)
            case .schedules:
                SchedulesSheet(store: store)
            case .mcpHub:
                McpHubSheet(store: store)
            case .sessionHandoff:
                SessionHandoffSheet(store: store)
            case .preferences:
                PreferencesSheet(store: store)
            }
        }
        .alert(
            "Connect to Server?",
            isPresented: Binding(
                get: { store.pendingPairingConfirmation != nil },
                set: { presented in
                    if !presented {
                        store.dismissPendingPairing()
                    }
                }
            ),
            presenting: store.pendingPairingConfirmation
        ) { _ in
            Button("Connect") {
                store.confirmPendingPairing()
            }
            Button("Cancel", role: .cancel) {
                store.dismissPendingPairing()
            }
        } message: { req in
            Text(
                "Host: \(req.name)\n\(req.url)\nWorkspace: \(req.cwd)"
                    + (req.isUnencrypted ? "\nWarning: unencrypted ws:// connection." : "")
            )
        }
        .task {
            store.installNotifications()
            store.bootstrapIfNeeded()
            #if DEBUG
            if let demo = DebugDemoLaunchConfig.fromEnvironment() {
                if let hfPhase = demo.handsFreePhase {
                    try? await Task.sleep(for: .seconds(1.5))
                    store.handsFreeCoordinator.debugPhaseOverride = hfPhase
                    store.enterHandsFreeMode()
                } else if let sheet = demo.sheet {
                    try? await Task.sleep(for: .seconds(2))
                    store.activeUtilitySheet = sheet
                }
            }
            #endif
        }
    }

    private var onboardingView: some View {
        NavigationStack {
            VStack(spacing: 20) {
                Spacer()

                Image(systemName: "flame.fill")
                    .font(.system(size: 52))
                    .foregroundStyle(palette.primary)

                VStack(spacing: 8) {
                    Text("Redstart")
                        .font(.largeTitle.weight(.bold))
                        .foregroundStyle(palette.primaryText)
                    Text("Tailnet-native ACP coding agents on iPhone & iPad — zero cloud relays.")
                        .font(.subheadline)
                        .foregroundStyle(palette.secondaryText)
                        .multilineTextAlignment(.center)
                        .padding(.horizontal, 28)
                }

                VStack(spacing: 12) {
                    Button {
                        store.showQRScannerSheet = true
                    } label: {
                        Label("Scan Host QR Code", systemImage: "qrcode.viewfinder")
                            .frame(maxWidth: 280)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.large)

                    Button {
                        store.showHostSetupSheet = true
                    } label: {
                        Label("Enter Host URL Manually", systemImage: "server.rack")
                            .frame(maxWidth: 280)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.large)
                }
                .padding(.top, 8)

                Spacer()
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.canvas)
            .navigationTitle("")
        }
    }
}
