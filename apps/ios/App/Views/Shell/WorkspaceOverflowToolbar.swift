import SwiftUI

/// Secondary workspace actions for the navigation bar overflow.
///
/// On iOS 27+ use the system overflow (`toolbarOverflowMenu` / ellipsis).
/// Earlier OS: a single trailing `Menu` with `ellipsis.circle`.
/// No always-visible primary trailing action — justified in
/// `docs/ios/hig-audit-ios27.md` (HIG Toolbars / WWDC26).
struct WorkspaceOverflowActions: View {
    @Environment(AppModel.self) private var appModel
    @ViewBuilder var body: some View {
        switch appModel.section {
        case .channels:
            channelActions
        case .sessions:
            sessionActions
        case .machines:
            machineActions
        }

        Divider()

        Button {
            withAnimation(.spring(response: 0.42, dampingFraction: 0.9)) {
                if appModel.rightOpen {
                    appModel.closeRight()
                } else {
                    openDefaultRight()
                }
            }
        } label: {
            Label(
                appModel.rightOpen
                    ? String(localized: "nav.hideDetail")
                    : String(localized: "nav.showDetail"),
                systemImage: "sidebar.right"
            )
        }
        .accessibilityIdentifier("workspace.toggleDetail")
    }

    @ViewBuilder
    private var channelActions: some View {
        let channelId = appModel.lastChannelId ?? appModel.selectedChannel?.id

        if let thread = appModel.threads.first {
            Button {
                appModel.openRight(.thread(id: thread.id))
            } label: {
                Label(String(localized: "channel.threads"), systemImage: "text.bubble")
            }
        }

        if let channelId {
            Button {
                appModel.openRight(.superAgent(channelId: channelId))
            } label: {
                Label(String(localized: "channel.superAgent"), systemImage: "sparkles")
            }

            Button {
                appModel.openRight(.kanban(channelId: channelId))
            } label: {
                Label(String(localized: "channel.kanban"), systemImage: "rectangle.split.3x1")
            }

            Button {
                appModel.openRight(.files(channelId: channelId))
            } label: {
                Label(String(localized: "channel.files"), systemImage: "folder")
            }
        }
    }

    @ViewBuilder
    private var sessionActions: some View {
        if let id = appModel.lastSessionId ?? appModel.selectedSession?.id {
            Button {
                appModel.openRight(.sessionDetail(id: id))
            } label: {
                Label(String(localized: "session.openDetail"), systemImage: "info.circle")
            }
        }
    }

    @ViewBuilder
    private var machineActions: some View {
        if let id = appModel.lastMachineId ?? appModel.selectedMachine?.id {
            Button {
                appModel.openRight(.machineDetail(id: id))
            } label: {
                Label(String(localized: "machine.openDetail"), systemImage: "info.circle")
            }
        }
    }

    private func openDefaultRight() {
        switch appModel.section {
        case .channels:
            if let id = appModel.lastChannelId ?? appModel.selectedChannel?.id {
                appModel.openRight(.superAgent(channelId: id))
            }
        case .sessions:
            if let id = appModel.lastSessionId ?? appModel.selectedSession?.id {
                appModel.openRight(.sessionDetail(id: id))
            }
        case .machines:
            if let id = appModel.lastMachineId ?? appModel.selectedMachine?.id {
                appModel.openRight(.machineDetail(id: id))
            }
        }
    }
}

extension View {
    /// Attaches workspace overflow actions using the iOS 27 system overflow when
    /// available; otherwise a single trailing More menu.
    @ViewBuilder
    func workspaceOverflowToolbar() -> some View {
        if #available(iOS 27.0, *) {
            self.toolbarOverflowMenu {
                WorkspaceOverflowActions()
            }
        } else {
            self.toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Menu {
                        WorkspaceOverflowActions()
                    } label: {
                        Label(String(localized: "nav.more"), systemImage: "ellipsis.circle")
                    }
                    .accessibilityLabel(String(localized: "nav.more"))
                    .accessibilityIdentifier("workspace.more")
                }
            }
        }
    }
}
