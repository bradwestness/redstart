import SwiftUI

@main
struct RedstartApp: App {
    @Environment(\.scenePhase) private var scenePhase
    @State private var store = RedstartAppStore()

    var body: some Scene {
        WindowGroup {
            RootNavigationView(store: store)
                .preferredColorScheme(store.themePreference.colorScheme)
                .onOpenURL { url in
                    _ = store.handleIncomingUrl(url)
                }
                .onChange(of: scenePhase) { _, newPhase in
                    if newPhase == .active {
                        store.handleSceneBecameActive()
                    }
                }
        }
    }
}
