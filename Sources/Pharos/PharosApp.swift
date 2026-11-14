import SwiftUI
import AppKit

@main
struct PharosApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate
    @AppStorage("pharos.appearance", store: PharosPrefs.shared)
    private var appearance: AppearanceMode = .system
    @Environment(\.openWindow) private var openWindow

    var body: some Scene {
        WindowGroup("Pharos", id: "main") {
            ContentView()
                .preferredColorScheme(appearance.colorScheme)
        }
        .windowStyle(.hiddenTitleBar)
        .windowToolbarStyle(.unified(showsTitle: false))
        .defaultSize(width: 1120, height: 740)
        .commands {
            CommandGroup(replacing: .appInfo) {
                Button("About Pharos") {
                    NSApp.activate(ignoringOtherApps: true)
                    openWindow(id: "about")
                }
            }
        }

        Window("About Pharos", id: "about") {
            AboutView()
                .preferredColorScheme(appearance.colorScheme)
        }
        .windowStyle(.hiddenTitleBar)
        .windowResizability(.contentSize)

        Settings {
            SettingsView()
                .preferredColorScheme(appearance.colorScheme)
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
    }
}
