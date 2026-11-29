import PharosDemoData
import SwiftUI

/// 1:1 Direct chat bubble (Super Agent / iMessage-style). No per-message sender labels.
struct DirectMessageBubble: View {
    let message: DemoChatMessage

    var body: some View {
        HStack {
            if message.isFromCurrentUser { Spacer(minLength: 48) }
            Text(message.text)
                .font(.body)
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .background(
                    message.isFromCurrentUser
                        ? Color.accentColor
                        : Color(uiColor: .secondarySystemBackground),
                    in: RoundedRectangle(cornerRadius: PharosRadius.medium, style: .continuous)
                )
                .foregroundStyle(message.isFromCurrentUser ? Color.white : Color.primary)
                .accessibilityLabel(message.text)
            if !message.isFromCurrentUser { Spacer(minLength: 48) }
        }
    }
}

/// Legacy alias — prefer `DirectMessageBubble` for 1:1; channel uses Slack rows.
struct MessageBubble: View {
    let message: DemoChatMessage

    var body: some View {
        DirectMessageBubble(message: message)
    }
}
