import SwiftUI

struct RootView: View {
    @Environment(AppModel.self) private var appModel
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass

    var body: some View {
        Group {
            if appModel.isSignedIn {
                WorkspaceRootView()
            } else {
                SignInView()
            }
        }
        .background(Color(uiColor: .systemBackground).ignoresSafeArea())
        .sheet(isPresented: Binding(
            get: { appModel.showSettings },
            set: { appModel.showSettings = $0 }
        )) {
            NavigationStack {
                SettingsPlaceholderView()
            }
        }
    }
}

struct WorkspaceRootView: View {
    @Environment(AppModel.self) private var appModel
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.verticalSizeClass) private var verticalSizeClass

    private var shouldPinLeft: Bool {
        horizontalSizeClass == .regular && verticalSizeClass == .regular
    }

    var body: some View {
        @Bindable var model = appModel
        DualDrawerShell(
            leftOpen: $model.leftOpen,
            rightOpen: $model.rightOpen,
            leftPinned: shouldPinLeft,
            rightPinned: false
        ) {
            LeftNavView()
        } main: {
            MainWorkspaceView()
        } right: {
            RightDetailPanel()
        }
        .task {
            await appModel.reloadAll()
        }
    }
}

struct SettingsPlaceholderView: View {
    @Environment(AppModel.self) private var appModel
    @Environment(\.dismiss) private var dismiss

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
                    dismiss()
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
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button(String(localized: "common.close")) { dismiss() }
            }
        }
    }
}
