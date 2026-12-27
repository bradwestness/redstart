import SwiftUI
import UIKit

@MainActor
final class RedstartAppDelegate: NSObject, UIApplicationDelegate {
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        LocalNotificationManager.shared.installDelegateIfNeeded()
        return true
    }
}

@main
struct RedstartApp: App {
    @UIApplicationDelegateAdaptor(RedstartAppDelegate.self) private var appDelegate
    @Environment(\.scenePhase) private var scenePhase
    @State private var store: RedstartAppStore

    init() {
        #if DEBUG
        if let demo = DebugDemoLaunchConfig.fromEnvironment() {
            _store = State(initialValue: demo.makeDemoStore())
            return
        }
        #endif
        _store = State(initialValue: RedstartAppStore(notificationManager: .shared))
    }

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
