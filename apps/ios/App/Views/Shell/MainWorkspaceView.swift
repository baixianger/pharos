import PharosDemoData
import SwiftUI

struct MainWorkspaceView: View {
    @Environment(AppModel.self) private var appModel
    @State private var showApprovals = false

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                ApprovalsBanner {
                    showApprovals = true
                }
                Group {
                    switch appModel.section {
                    case .channels:
                        if let channel = appModel.selectedChannel {
                            ChannelChatView(channel: channel)
                        } else {
                            empty(String(localized: "channels.empty"), systemImage: "bubble.left")
                        }
                    case .sessions:
                        if let session = appModel.selectedSession {
                            SessionMainView(session: session)
                        } else {
                            empty(String(localized: "sessions.empty"), systemImage: "terminal")
                        }
                    case .machines:
                        if let machine = appModel.selectedMachine {
                            MachineMainView(machine: machine)
                        } else {
                            empty(String(localized: "machines.empty"), systemImage: "desktopcomputer")
                        }
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .background(Color(uiColor: .systemBackground))
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button {
                        withAnimation(.spring(response: 0.42, dampingFraction: 0.9)) {
                            appModel.leftOpen.toggle()
                            if appModel.leftOpen { appModel.rightOpen = false }
                        }
                    } label: {
                        Image(systemName: "sidebar.left")
                    }
                    .accessibilityLabel(String(localized: "nav.toggleLeft"))
                    .accessibilityIdentifier("sidebar.toggle")
                }
            }
            .workspaceOverflowToolbar()
            .navigationTitle(mainTitle)
            .navigationBarTitleDisplayMode(.inline)
            .sheet(isPresented: $showApprovals) {
                NavigationStack {
                    ApprovalsListView()
                }
                .presentationDetents([.medium, .large])
            }
        }
    }

    private var mainTitle: String {
        switch appModel.section {
        case .channels: appModel.selectedChannel?.title ?? String(localized: "nav.channels")
        case .sessions: appModel.selectedSession?.title ?? String(localized: "nav.sessions")
        case .machines: appModel.selectedMachine?.displayName ?? String(localized: "nav.machines")
        }
    }

    private func empty(_ title: String, systemImage: String) -> some View {
        ContentUnavailableView(title, systemImage: systemImage)
    }
}

struct SessionMainView: View {
    @Environment(AppModel.self) private var appModel
    let session: DemoSession

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                StatusDot(status: session.status)
                Text(session.agentName)
                    .foregroundStyle(.secondary)
                Spacer()
                ContextRing(fill: session.contextFill)
                    .frame(width: 36, height: 36)
                    .accessibilityLabel(
                        String(format: String(localized: "context.fill"), Int(session.contextFill * 100))
                    )
                Text("\(Int(session.contextFill * 100))%")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
            }
            Text(session.title)
                .font(.title2.weight(.semibold))
            Text(String(localized: "session.mainHint"))
                .foregroundStyle(.secondary)
            Button(String(localized: "session.openDetail")) {
                appModel.openRight(.sessionDetail(id: session.id))
            }
            .buttonStyle(.borderedProminent)
            Spacer()
        }
        .padding(20)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}

struct MachineMainView: View {
    @Environment(AppModel.self) private var appModel
    let machine: DemoMachine

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Circle()
                    .fill(machine.reachable ? Color.phAccentGreen : Color.phDestructive)
                    .frame(width: 10, height: 10)
                    .accessibilityHidden(true)
                Text(machine.reachable ? String(localized: "machine.reachable") : String(localized: "machine.unreachable"))
                    .foregroundStyle(.secondary)
            }
            Text(machine.displayName)
                .font(.title2.weight(.semibold))
            if let hostname = machine.hostname {
                Text(hostname).foregroundStyle(.secondary)
            }
            Button(String(localized: "machine.openDetail")) {
                appModel.openRight(.machineDetail(id: machine.id))
            }
            .buttonStyle(.borderedProminent)
            Spacer()
        }
        .padding(20)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}
