import PharosDemoData
import SwiftUI

struct ApprovalsListView: View {
    @Environment(AppModel.self) private var appModel
    @State private var approvals: [DemoApproval] = []

    var body: some View {
        List {
            ForEach(approvals) { approval in
                ApprovalCard(
                    approval: approval,
                    onApprove: { Task { await decide(approval, approve: true) } },
                    onReject: { Task { await decide(approval, approve: false) } }
                )
                .listRowInsets(EdgeInsets(top: 8, leading: 16, bottom: 8, trailing: 16))
                .listRowSeparator(.hidden)
                .listRowBackground(Color.clear)
            }
        }
        .listStyle(.plain)
        .navigationTitle(String(localized: "tab.approvals"))
        .overlay {
            if approvals.isEmpty {
                ContentUnavailableView(
                    String(localized: "approvals.empty"),
                    systemImage: "checkmark.shield"
                )
            }
        }
        .task { await reload() }
        .refreshable { await reload() }
    }

    private func reload() async {
        approvals = (try? await appModel.data.listApprovals()) ?? []
    }

    private func decide(_ approval: DemoApproval, approve: Bool) async {
        try? await appModel.data.decideApproval(id: approval.id, approve: approve)
        await reload()
    }
}

struct ApprovalCard: View {
    let approval: DemoApproval
    var onApprove: () -> Void
    var onReject: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(approval.summary)
                .font(.headline)
            Text(approval.detail)
                .font(.subheadline)
                .foregroundStyle(.secondary)
            Text(approval.sessionId)
                .font(.caption.monospaced())
                .foregroundStyle(.tertiary)
            HStack {
                Button(String(localized: "approvals.reject"), role: .destructive, action: onReject)
                Spacer()
                Button(String(localized: "approvals.approve"), action: onApprove)
                    .buttonStyle(.borderedProminent)
                    .tint(.phAccentBlue)
            }
        }
        .padding(16)
        .background(Color.phSurfaceElevated, in: RoundedRectangle(cornerRadius: PharosRadius.large, style: .continuous))
    }
}
