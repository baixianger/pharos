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
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Text(message.text)
                    .font(.body)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)
                    .background(
                        message.isFromCurrentUser ? Color.phAccentBlue : Color.phSurfacePrimary,
                        in: RoundedRectangle(cornerRadius: PharosRadius.medium, style: .continuous)
                    )
                    .foregroundStyle(message.isFromCurrentUser ? Color.white : Color.primary)
            }
            if !message.isFromCurrentUser { Spacer(minLength: 48) }
        }
    }
}
