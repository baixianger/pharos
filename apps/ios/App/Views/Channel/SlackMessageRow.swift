import PharosDemoData
import SwiftUI

/// Slack iOS-style channel message (v1): square-rounded avatar, bold name + grey time,
/// left-aligned plain text, optional “N replies” → right Thread panel.
/// No attachments, reactions, quote-reply, or @mention tooling in v1.
struct SlackMessageRow: View {
    @Environment(AppModel.self) private var appModel
    let message: DemoChatMessage
    var showsHeader: Bool
    var onOpenThread: ((String) -> Void)?

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            if showsHeader {
                MemberAvatar(name: message.senderName, roleHint: message.senderRole)
                    .accessibilityHidden(true)
            } else {
                Color.clear.frame(width: 36, height: 36)
            }

            VStack(alignment: .leading, spacing: 4) {
                VStack(alignment: .leading, spacing: 4) {
                    if showsHeader {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Text(message.senderName)
                                .font(.subheadline)
                                .fontWeight(.bold)
                                .foregroundStyle(.primary)
                            Text(message.createdAt.formatted(date: .omitted, time: .shortened))
                                .font(.caption)
                                .foregroundStyle(Color.primary.opacity(0.72))
                        }
                    }

                    Text(message.text)
                        .font(.body)
                        .foregroundStyle(.primary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(messageBodyAccessibilityLabel)

                if let count = message.replyCount, count > 0, let threadId = message.threadId {
                    let repliesTitle = String(format: String(localized: "channel.replies"), count)
                    Button {
                        onOpenThread?(threadId)
                    } label: {
                        HStack(spacing: 6) {
                            Image(systemName: "text.bubble")
                            Text(repliesTitle)
                        }
                        .font(.subheadline)
                        .fontWeight(.semibold)
                        .foregroundStyle(Color.accentColor)
                        .frame(minHeight: 36)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .padding(.top, 2)
                    .accessibilityLabel(repliesTitle)
                    .accessibilityHint(String(localized: "channel.replies.hint"))
                }
            }
        }
        .padding(.vertical, showsHeader ? 8 : 2)
        .contentShape(Rectangle())
        .onTapGesture {
            if !message.isFromCurrentUser, let memberId = message.senderMemberId {
                appModel.openRight(.member(id: memberId))
            }
        }
    }

    private var messageBodyAccessibilityLabel: String {
        if showsHeader {
            let time = message.createdAt.formatted(date: .omitted, time: .shortened)
            return "\(message.senderName), \(time). \(message.text)"
        }
        return message.text
    }
}

struct MemberAvatar: View {
    let name: String
    var roleHint: String?

    private var initials: String {
        let parts = name.split(separator: " ")
        let letters = parts.prefix(2).compactMap(\.first).map(String.init)
        return letters.joined().uppercased().isEmpty ? String(name.prefix(1)).uppercased() : letters.joined().uppercased()
    }

    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(Color.accentColor.opacity(0.18))
            Text(initials)
                .font(.caption.weight(.semibold))
                .foregroundStyle(Color.accentColor)
            if roleHint == "agent" || roleHint == "superagent" {
                Image(systemName: "sparkles")
                    .font(.caption2)
                    .foregroundStyle(Color.accentColor)
                    .offset(x: 12, y: 12)
                    .accessibilityHidden(true)
            }
        }
        .frame(width: 36, height: 36)
        .accessibilityLabel(name)
    }
}

enum SlackMessageGrouping {
    /// Consecutive messages from the same sender within 5 minutes share one header.
    static func showsHeader(for message: DemoChatMessage, previous: DemoChatMessage?) -> Bool {
        guard let previous else { return true }
        if previous.senderName != message.senderName { return true }
        if previous.senderMemberId != message.senderMemberId { return true }
        return message.createdAt.timeIntervalSince(previous.createdAt) > 5 * 60
    }
}
