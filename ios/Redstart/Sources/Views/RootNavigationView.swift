import SwiftUI

struct RootNavigationView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var store: RedstartAppStore

    @State private var columnVisibility: NavigationSplitViewVisibility = .automatic

    private var palette: RedstartPalette { .forScheme(colorScheme) }

    var body: some View {
        Group {
            if store.savedHosts.isEmpty {
                onboardingView
            } else {
                NavigationSplitView(columnVisibility: $columnVisibility) {
                    SidebarView(store: store) {
                        columnVisibility = .detailOnly
                    }
                } detail: {
                    ChatTimelineView(store: store)
                }
                .navigationSplitViewStyle(.balanced)
            }
        }
        .sheet(isPresented: $store.showHostSetupSheet) {
            HostSetupSheet(store: store)
        }
        .sheet(isPresented: $store.showNewSessionSheet) {
            NewSessionSheet(store: store)
        }
        .sheet(isPresented: $store.showQRScannerSheet) {
            QRCodeScannerSheet { scanned in
                _ = store.applyPairingUriString(scanned)
            }
        }
        .task {
            store.bootstrapIfNeeded()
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
