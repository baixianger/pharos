import SwiftUI

struct ApprovalsBanner: View {
    @Environment(AppModel.self) private var appModel
    var onTap: () -> Void

    var body: some View {
        if appModel.pendingApprovalCount > 0 {
            Button(action: onTap) {
                HStack(spacing: 10) {
                    Image(systemName: "checkmark.shield.fill")
                    Text(String(format: String(localized: "approvals.banner"), appModel.pendingApprovalCount))
                        .font(.subheadline.weight(.semibold))
                    Spacer()
                    Image(systemName: "chevron.right")
                        .font(.caption.weight(.semibold))
                }
                .foregroundStyle(.white)
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
                .background(Color.phWarning, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .padding(.horizontal, 16)
                .padding(.top, 8)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(String(localized: "tab.approvals"))
        }
    }
}
