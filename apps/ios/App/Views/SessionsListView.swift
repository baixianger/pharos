import PharosDemoData
import SwiftUI

struct SessionsListView: View {
    @Environment(AppModel.self) private var appModel
    @State private var sessions: [DemoSession] = []
    @State private var selectedMember: DemoMember?

    var body: some View {
        List(sessions) { session in
            Button {
                Task { await openMember(for: session) }
            } label: {
                HStack(spacing: 12) {
                    Image(systemName: "terminal")
                        .foregroundStyle(.secondary)
                        .frame(width: 22)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(session.title)
                            .font(.body)
                            .foregroundStyle(.primary)
                            .multilineTextAlignment(.leading)
                        Text(session.agentName)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 8)
                    StatusDot(status: session.status)
                }
                .frame(minHeight: 44)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
        .listStyle(.plain)
        .navigationTitle(String(localized: "tab.sessions"))
        .sheet(item: $selectedMember) { member in
            MemberDetailView(member: member)
        }
        .task { await reload() }
        .refreshable { await reload() }
    }

    private func reload() async {
        sessions = (try? await appModel.data.listSessions()) ?? []
    }

    private func openMember(for session: DemoSession) async {
        // Demo mapping: prefer member whose name matches agent.
        if let member = try? await appModel.data.memberDetail(id: "mem_\(session.agentName)") {
            selectedMember = member
        } else if let fallback = try? await appModel.data.memberDetail(id: "mem_codex") {
            selectedMember = DemoMember(
                id: session.id,
                displayName: session.agentName,
                role: "agent",
                model: fallback.model,
                status: session.status,
                contextFill: session.contextFill
            )
        } else {
            selectedMember = DemoMember(
                id: session.id,
                displayName: session.agentName,
                role: "agent",
                status: session.status,
                contextFill: session.contextFill
            )
        }
    }
}

struct StatusDot: View {
    let status: DemoSessionStatus

    var body: some View {
        Circle()
            .fill(color)
            .frame(width: 10, height: 10)
            .accessibilityLabel(Text(status.rawValue))
    }

    private var color: Color {
        switch status {
        case .idle: .secondary
        case .running: .phAccentGreen
        case .needsHuman: .phWarning
        case .offline: .phDestructive
        }
    }
}

struct ContextRing: View {
    let fill: Double

    var body: some View {
        ZStack {
            Circle()
                .stroke(Color.phSurfaceSelected, lineWidth: 3)
            Circle()
                .trim(from: 0, to: fill)
                .stroke(Color.phAccentBlue, style: StrokeStyle(lineWidth: 3, lineCap: .round))
                .rotationEffect(.degrees(-90))
        }
        .accessibilityLabel(Text(String(format: String(localized: "context.fill"), Int(fill * 100))))
    }
}
