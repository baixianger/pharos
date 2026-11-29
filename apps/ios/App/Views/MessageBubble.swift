import PharosDemoData
import SwiftUI

struct MessageBubble: View {
    let message: DemoChatMessage

    var body: some View {
        HStack {
            if message.isFromCurrentUser { Spacer(minLength: 48) }
            VStack(alignment: message.isFromCurrentUser ? .trailing : .leading, spacing: 4) {
                if !message.isFromCurrentUser {
                    Text(message.senderName)
                        .font(.caption.weight(.medium))
                        // Prefer stronger-than-secondary for WCAG; XCTest contrast
                        // audit flagged pure `.secondary` as "nearly passed".
                        .foregroundStyle(Color.primary.opacity(0.72))
                        .accessibilityHidden(true)
                }
                Text(message.text)
                    .font(.body)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)
                    .background(
                        message.isFromCurrentUser ? Color.accentColor : Color(uiColor: .secondarySystemBackground),
                        in: RoundedRectangle(cornerRadius: PharosRadius.medium, style: .continuous)
                    )
                    .foregroundStyle(message.isFromCurrentUser ? Color.white : Color.primary)
            }
            .accessibilityElement(children: .combine)
            .accessibilityLabel(
                message.isFromCurrentUser
                    ? message.text
                    : "\(message.senderName). \(message.text)"
            )
            if !message.isFromCurrentUser { Spacer(minLength: 48) }
        }
    }
}
