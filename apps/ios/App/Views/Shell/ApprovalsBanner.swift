import SwiftUI

struct ApprovalsBanner: View {
    @Environment(AppModel.self) private var appModel
    var onTap: () -> Void

    private var bannerText: String {
        String(format: String(localized: "approvals.banner"), appModel.pendingApprovalCount)
    }

    var body: some View {
        if appModel.pendingApprovalCount > 0 {
            Button(action: onTap) {
                HStack(spacing: 10) {
                    Image(systemName: "checkmark.shield.fill")
                        .foregroundStyle(.orange)
                        .accessibilityHidden(true)
                    Text(bannerText)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.primary)
                        .multilineTextAlignment(.leading)
                    Spacer(minLength: 8)
                    Image(systemName: "chevron.right")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .accessibilityHidden(true)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
                .frame(minHeight: 44)
                .background(Color.orange.opacity(0.18), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .padding(.horizontal, 16)
                .padding(.top, 8)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(bannerText)
            .accessibilityHint(String(localized: "approvals.banner.hint"))
            .accessibilityAddTraits(.isButton)
        }
    }
}
