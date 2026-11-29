import PharosDemoData
import SwiftUI

struct RightDetailPanel: View {
    @Environment(AppModel.self) private var appModel

    var body: some View {
        NavigationStack {
            Group {
                switch appModel.rightContent {
                case .none:
                    ContentUnavailableView(
                        String(localized: "right.empty"),
                        systemImage: "sidebar.right",
                        description: Text(String(localized: "right.empty.hint"))
                    )
                case .thread(let id):
                    if let thread = appModel.threads.first(where: { $0.id == id }) {
                        ThreadChatView(thread: thread)
                    } else {
                        ContentUnavailableView(String(localized: "threads.empty"), systemImage: "text.bubble")
                    }
                case .member(let id):
                    MemberDetailLoader(id: id)
                case .superAgent(let channelId):
                    SuperAgentChatView(channelId: channelId)
                case .kanban:
                    ContentUnavailableView(String(localized: "channel.kanban"), systemImage: "rectangle.split.3x1")
                case .files:
                    ContentUnavailableView(String(localized: "channel.files"), systemImage: "folder")
                case .sessionDetail(let id):
                    if let session = appModel.sessions.first(where: { $0.id == id }) {
                        SessionDetailPanel(session: session)
                    }
                case .machineDetail(let id):
                    if let machine = appModel.machines.first(where: { $0.id == id }) {
                        MachineDetailPanel(machine: machine)
                    }
                }
            }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button {
                        withAnimation(.spring(response: 0.42, dampingFraction: 0.9)) {
                            appModel.closeRight()
                        }
                    } label: {
                        Image(systemName: "xmark")
                    }
                    .accessibilityLabel(String(localized: "common.close"))
                }
            }
            .navigationTitle(rightTitle)
            .navigationBarTitleDisplayMode(.inline)
        }
    }

    private var rightTitle: String {
        switch appModel.rightContent {
        case .none:
            String(localized: "right.empty")
        case .thread:
            String(localized: "channel.threads")
        case .member:
            String(localized: "member.title")
        case .superAgent:
            String(localized: "channel.superAgent")
        case .kanban:
            String(localized: "channel.kanban")
        case .files:
            String(localized: "channel.files")
        case .sessionDetail:
            String(localized: "session.detail")
        case .machineDetail:
            String(localized: "machine.detail")
        }
    }
}

private struct MemberDetailLoader: View {
    @Environment(AppModel.self) private var appModel
    let id: String
    @State private var member: DemoMember?

    var body: some View {
        Group {
            if let member {
                MemberDetailView(member: member)
            } else {
                ProgressView()
            }
        }
        .task {
            member = try? await appModel.data.memberDetail(id: id)
        }
    }
}

struct SessionDetailPanel: View {
    let session: DemoSession

    var body: some View {
        List {
            Section {
                LabeledContent(String(localized: "member.name"), value: session.agentName)
                HStack {
                    Text(String(localized: "member.status"))
                    Spacer()
                    StatusDot(status: session.status)
                    Text(session.status.rawValue).foregroundStyle(.secondary)
                }
                HStack {
                    Text(String(localized: "member.context"))
                    Spacer()
                    ContextRing(fill: session.contextFill)
                        .frame(width: 28, height: 28)
                    Text("\(Int(session.contextFill * 100))%")
                        .foregroundStyle(.secondary)
                }
            }
            Section(String(localized: "session.task")) {
                Text(session.title)
            }
            Section(String(localized: "session.tools")) {
                Text(String(localized: "session.tools.placeholder"))
                    .foregroundStyle(.secondary)
            }
        }
        .listStyle(.plain)
        .navigationTitle(String(localized: "session.detail"))
    }
}

struct MachineDetailPanel: View {
    let machine: DemoMachine

    var body: some View {
        List {
            LabeledContent(String(localized: "machine.name"), value: machine.displayName)
            LabeledContent(String(localized: "machine.id"), value: machine.id)
            if let hostname = machine.hostname {
                LabeledContent(String(localized: "machine.hostname"), value: hostname)
            }
            if let platform = machine.platform {
                LabeledContent(String(localized: "machine.platform"), value: platform)
            }
            LabeledContent(
                String(localized: "member.status"),
                value: machine.reachable
                    ? String(localized: "machine.reachable")
                    : String(localized: "machine.unreachable")
            )
        }
        .listStyle(.plain)
        .navigationTitle(String(localized: "machine.detail"))
    }
}
