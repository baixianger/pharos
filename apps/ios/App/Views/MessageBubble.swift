import PharosDemoData
import SwiftUI

/// ChatGPT-style 1:1 turn: user = light-grey right bubble; agent = full-width markdown, no bubble/avatar/name.
struct DirectMessageBubble: View {
    let message: DemoChatMessage

    var body: some View {
        if message.isFromCurrentUser {
            HStack {
                Spacer(minLength: 56)
                Text(message.text)
                    .font(.body)
                    .foregroundStyle(.primary)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)
                    .background(
                        Color(uiColor: .secondarySystemFill),
                        in: RoundedRectangle(cornerRadius: 18, style: .continuous)
                    )
                    .accessibilityLabel(message.text)
            }
        } else {
            MarkdownContentView(markdown: message.text)
                .frame(maxWidth: .infinity, alignment: .leading)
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

struct ChatDateSeparator: View {
    let date: Date

    var body: some View {
        Text(date.formatted(.dateTime.weekday(.wide).hour().minute()))
            .font(.caption)
            .foregroundStyle(.tertiary)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 8)
            .accessibilityAddTraits(.isHeader)
    }
}
