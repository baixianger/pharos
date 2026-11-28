import SwiftUI

struct RootView: View {
    @Environment(AppModel.self) private var appModel

    var body: some View {
        Group {
            if appModel.isSignedIn {
                MainTabView()
            } else {
                SignInView()
            }
        }
        .background(Color.phBackgroundPrimary.ignoresSafeArea())
    }
}

struct MainTabView: View {
    var body: some View {
        TabView {
            NavigationStack {
                ChannelsListView()
            }
            .tabItem { Label(String(localized: "tab.channels"), systemImage: "bubble.left.and.bubble.right") }

            NavigationStack {
                SessionsListView()
            }
            .tabItem { Label(String(localized: "tab.sessions"), systemImage: "terminal") }

            NavigationStack {
                ApprovalsListView()
            }
            .tabItem { Label(String(localized: "tab.approvals"), systemImage: "checkmark.shield") }

            NavigationStack {
                SettingsPlaceholderView()
            }
            .tabItem { Label(String(localized: "tab.settings"), systemImage: "gearshape") }
        }
        .tint(.phAccentBlue)
    }
}

struct SettingsPlaceholderView: View {
    @Environment(AppModel.self) private var appModel

    var body: some View {
        List {
            Section {
                LabeledContent(String(localized: "settings.mode"), value: appModel.usesDemoData
                    ? String(localized: "settings.mode.demo")
                    : String(localized: "settings.mode.live"))
                LabeledContent(String(localized: "settings.server"), value: appModel.serverURLString)
            }
            Section {
                Button(String(localized: "settings.signOut"), role: .destructive) {
                    appModel.signOut()
                }
            }
            Section(String(localized: "settings.about")) {
                Text(String(localized: "settings.attribution"))
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
        }
        .navigationTitle(String(localized: "tab.settings"))
    }
}
