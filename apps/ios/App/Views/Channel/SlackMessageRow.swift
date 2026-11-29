import PharosDemoData
import SwiftUI

/// Slack iOS-style channel message: square-rounded avatar, bold name + grey time,
/// left-aligned body (no bubbles), reaction chips, optional attachment card.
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
                                // Prefer primary-tinted grey over `.secondary` for XCTest contrast.
                                .foregroundStyle(Color.primary.opacity(0.72))
                        }
                    }

                    MentionText(text: message.text)
                        .font(.body)
                        .foregroundStyle(.primary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(messageBodyAccessibilityLabel)

                if let attachment = message.attachment {
                    SlackAttachmentCard(attachment: attachment)
                        .padding(.top, 4)
                }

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

                if let reactions = message.reactionSummaries, !reactions.isEmpty {
                    ReactionsPlaceholder(reactions: reactions)
                        .padding(.top, 4)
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

/// Highlights `@mention` tokens in Slack blue.
struct MentionText: View {
    let text: String

    var body: some View {
        Text(attributed)
    }

    private var attributed: AttributedString {
        var result = AttributedString(text)
        let pattern = #"@[A-Za-z0-9_.\-]+"#
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return result }
        let ns = text as NSString
        let matches = regex.matches(in: text, range: NSRange(location: 0, length: ns.length))
        for match in matches.reversed() {
            guard let range = Range(match.range, in: text),
                  let attrRange = Range(range, in: result) else { continue }
            result[attrRange].foregroundColor = .phAccentBlue
            result[attrRange].inlinePresentationIntent = .stronglyEmphasized
        }
        return result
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

struct ReactionsPlaceholder: View {
    let reactions: [DemoReactionSummary]

    var body: some View {
        HStack(spacing: 6) {
            ForEach(reactions) { reaction in
                // Single Text so emoji aren't separate AX nodes (contrast/clip audits).
                Text("\(reaction.emoji) \(reaction.count)")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(reaction.reactedByMe ? Color.phAccentBlue : Color.primary.opacity(0.78))
                    .padding(.horizontal, 8)
                    .padding(.vertical, 5)
                    .background(
                        reaction.reactedByMe
                            ? Color.phAccentBlue.opacity(0.12)
                            : Color(uiColor: .tertiarySystemFill),
                        in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .stroke(
                                reaction.reactedByMe ? Color.phAccentBlue.opacity(0.85) : Color.clear,
                                lineWidth: 1
                            )
                    )
                    .accessibilityLabel("\(reaction.emoji), \(reaction.count)")
            }
            Button {
                // Placeholder — reactions API not exported yet.
            } label: {
                Image(systemName: "face.smiling")
                    .font(.body)
                    .foregroundStyle(.secondary)
                    .frame(minWidth: 36, minHeight: 36)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(String(localized: "channel.reactions.add"))
        }
    }
}

struct SlackAttachmentCard: View {
    let attachment: DemoMessageAttachment

    var body: some View {
        HStack(alignment: .top, spacing: 0) {
            Rectangle()
                .fill(Color(hex: attachment.accentHex))
                .frame(width: 4)

            HStack(alignment: .top, spacing: 10) {
                Image(systemName: attachment.kind == .event ? "calendar" : "doc.text")
                    .font(.title3)
                    .foregroundStyle(Color(hex: attachment.accentHex))
                    .frame(width: 28)

                VStack(alignment: .leading, spacing: 2) {
                    Text(attachment.title)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.primary)
                    if let subtitle = attachment.subtitle {
                        Text(subtitle)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(10)
        }
        .background(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(Color(uiColor: .secondarySystemBackground))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .stroke(Color(uiColor: .separator).opacity(0.5), lineWidth: 0.5)
        )
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(attachment.title). \(attachment.subtitle ?? "")")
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
