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
            // Channel + Session supply their own `#title ▾` principal.
            .navigationTitle(usesCustomPrincipal ? "" : mainTitle)
            .navigationBarTitleDisplayMode(.inline)
            .sheet(isPresented: $showApprovals) {
                NavigationStack {
                    ApprovalsListView()
                }
                .presentationDetents([.medium, .large])
            }
        }
    }

    private var usesCustomPrincipal: Bool {
        switch appModel.section {
        case .channels, .sessions: true
        case .machines: false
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
    @State private var transcript: DemoSessionTranscript?
    @State private var draft: String = ""
    @State private var showSearchStub = false

    var body: some View {
        VStack(spacing: 0) {
            // Compact status strip (Slack header stays in nav; context/status here).
            HStack(spacing: 10) {
                StatusDot(status: session.status)
                Text(session.agentName)
                    .font(.caption)
                    .foregroundStyle(Color.primary.opacity(0.72))
                Spacer()
                ContextRing(fill: session.contextFill)
                    .frame(width: 22, height: 22)
                    .accessibilityLabel(
                        String(format: String(localized: "context.fill"), Int(session.contextFill * 100))
                    )
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 6)

            Divider()

            if let transcript {
                SessionTranscriptView(
                    session: session,
                    turns: transcript.turns,
                    isStreaming: transcript.isStreaming
                )
            } else {
                ProgressView()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }

            ComposerView(
                text: $draft,
                style: .slack(channelTitle: session.title),
                onSend: {
                    // Live send lands when session stream host is wired; demo is read-only.
                    draft = ""
                }
            )
        }
        .background(Color(uiColor: .systemBackground))
        .toolbar {
            ToolbarItem(placement: .principal) {
                Button {} label: {
                    HStack(spacing: 4) {
                        Text("#\(session.title)")
                            .font(.headline)
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                        Image(systemName: "chevron.down")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                    }
                }
                .buttonStyle(.plain)
                .accessibilityLabel(String(format: String(localized: "session.title"), session.title))
            }
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    showSearchStub = true
                } label: {
                    Image(systemName: "magnifyingglass")
                }
                .accessibilityLabel(String(localized: "session.search"))
            }
        }
        .alert(String(localized: "session.search"), isPresented: $showSearchStub) {
            Button(String(localized: "common.ok"), role: .cancel) {}
        } message: {
            Text(String(localized: "session.searchStub"))
        }
        .task {
            transcript = try? await appModel.data.sessionTranscript(sessionId: session.id)
        }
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
