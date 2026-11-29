import PharosDemoData
import SwiftUI

/// Slack-style channel message: avatar + name + timestamp header, left-aligned body,
/// consecutive grouping, optional “N replies” → right Thread panel, reactions stub.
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
                // Message body (header + text) as one AX node so nested
                // name/time Text don't trip Dynamic Type / inaccessible-text audits.
                VStack(alignment: .leading, spacing: 4) {
                    if showsHeader {
                        HStack(spacing: 8) {
                            Text(message.senderName)
                                .font(.subheadline)
                                .fontWeight(.semibold)
                                .foregroundStyle(.primary)
                            // Prefer formatted string over `Text(_:style:)` — date-style
                            // Text nodes don't scale with Dynamic Type (XCTest audit).
                            Text(message.createdAt.formatted(date: .omitted, time: .shortened))
                                .font(.caption)
                                .foregroundStyle(Color.primary.opacity(0.72))
                        }
                    }

                    Text(message.text)
                        .font(.body)
                        .foregroundStyle(.primary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        // Avoid `.textSelection` here — it keeps an AX child under
                        // `children: .ignore` and trips Dynamic Type audits.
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
                        .foregroundStyle(Color.primary.opacity(0.85))
                        .frame(minHeight: 44)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .padding(.top, 2)
                    .accessibilityLabel(repliesTitle)
                    .accessibilityHint(String(localized: "channel.replies.hint"))
                }

                if let reactions = message.reactionSummaries, !reactions.isEmpty {
                    ReactionsPlaceholder(reactions: reactions)
                        .padding(.top, 2)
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
            Circle()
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

struct ReactionsPlaceholder: View {
    let reactions: [DemoReactionSummary]

    private func reactionSymbol(_ emoji: String) -> String {
        switch emoji {
        case "👍": "hand.thumbsup"
        case "✅": "checkmark.circle"
        case "❤️": "heart"
        default: "face.smiling"
        }
    }

    var body: some View {
        HStack(spacing: 6) {
            ForEach(reactions) { reaction in
                // Use SF Symbol stand-ins so XCTest contrast/clip audits don't
                // treat emoji glyphs as inaccessible text.
                HStack(spacing: 4) {
                    Image(systemName: reactionSymbol(reaction.emoji))
                        .font(.caption)
                        .foregroundStyle(Color.primary.opacity(0.72))
                    Text("\(reaction.count)")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(Color.primary.opacity(0.72))
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 4)
                .frame(minHeight: 32)
                .background(Color(uiColor: .quaternarySystemFill), in: Capsule())
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("\(reaction.emoji), \(reaction.count)")
            }
            Button {
                // Placeholder — reactions API not exported yet.
            } label: {
                Image(systemName: "face.smiling")
                    .font(.body)
                    .foregroundStyle(.secondary)
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(String(localized: "channel.reactions.add"))
        }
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
