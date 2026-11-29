import SwiftUI

/// Shared composers: ChatGPT floating pill vs Slack channel bar.
enum ComposerStyle: Equatable {
    /// Floating rounded bar: + · field · mic · voice.
    case chatGPT
    /// Slack: “Message #channel” + toolbar icons + Send.
    case slack(channelTitle: String)
    /// Minimal fallback (sessions / threads).
    case plain
}

struct ComposerView: View {
    @Binding var text: String
    var style: ComposerStyle = .plain
    var onSend: () -> Void

    private var canSend: Bool {
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        switch style {
        case .chatGPT:
            chatGPTBar
        case .slack(let title):
            slackBar(channelTitle: title)
        case .plain:
            plainBar
        }
    }

    private var plainBar: some View {
        HStack(spacing: 10) {
            TextField(String(localized: "composer.placeholder"), text: $text, axis: .vertical)
                .lineLimit(1...6)
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .background(.quaternary.opacity(0.5), in: Capsule())

            Button(action: onSend) {
                Image(systemName: "arrow.up.circle.fill")
                    .font(.title)
                    .symbolRenderingMode(.hierarchical)
                    .frame(minWidth: 44, minHeight: 44)
            }
            .disabled(!canSend)
            .accessibilityLabel(String(localized: "composer.send"))
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .background(.bar)
    }

    private var chatGPTBar: some View {
        HStack(spacing: 10) {
            Button {} label: {
                Image(systemName: "plus")
                    .font(.body.weight(.semibold))
                    .foregroundStyle(.primary)
                    .frame(width: 36, height: 36)
                    .background(Color(uiColor: .tertiarySystemFill), in: Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(String(localized: "composer.attach"))

            TextField(String(localized: "composer.askPlaceholder"), text: $text, axis: .vertical)
                .lineLimit(1...5)
                .font(.body)

            Button {} label: {
                Image(systemName: "mic.fill")
                    .font(.body)
                    .foregroundStyle(.secondary)
                    .frame(minWidth: 36, minHeight: 36)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(String(localized: "composer.mic"))

            Button(action: onSend) {
                Image(systemName: canSend ? "arrow.up.circle.fill" : "waveform")
                    .font(.title2)
                    .foregroundStyle(canSend ? Color.accentColor : Color.primary)
                    .frame(width: 36, height: 36)
                    .background(
                        canSend ? Color.clear : Color.primary.opacity(0.08),
                        in: Circle()
                    )
            }
            .accessibilityLabel(
                canSend
                    ? String(localized: "composer.send")
                    : String(localized: "composer.voice")
            )
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(
            RoundedRectangle(cornerRadius: 28, style: .continuous)
                .fill(Color(uiColor: .secondarySystemGroupedBackground))
                .shadow(color: .black.opacity(0.08), radius: 12, y: 4)
        )
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(Color.clear)
    }

    private func slackBar(channelTitle: String) -> some View {
        let placeholder = String(format: String(localized: "composer.messageChannel"), channelTitle)
        return VStack(spacing: 8) {
            TextField(placeholder, text: $text, axis: .vertical)
                .lineLimit(1...6)
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
                .background(
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .stroke(Color(uiColor: .separator), lineWidth: 1)
                )

            HStack(spacing: 4) {
                slackTool("at", label: String(localized: "composer.mention"))
                slackTool("textformat", label: String(localized: "composer.format"))
                slackTool("mic.fill", label: String(localized: "composer.mic"))
                slackTool("photo", label: String(localized: "composer.photo"))
                Spacer(minLength: 8)
                Button(action: onSend) {
                    Text(String(localized: "composer.send"))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(canSend ? Color.white : Color.secondary)
                        .padding(.horizontal, 14)
                        .padding(.vertical, 8)
                        .background(
                            canSend ? Color.accentColor : Color(uiColor: .tertiarySystemFill),
                            in: Capsule()
                        )
                        .frame(minHeight: 36)
                }
                .disabled(!canSend)
                .accessibilityLabel(String(localized: "composer.send"))
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(Color(uiColor: .systemBackground))
        .overlay(alignment: .top) {
            Divider()
        }
    }

    private func slackTool(_ systemName: String, label: String) -> some View {
        Button {} label: {
            Image(systemName: systemName)
                .font(.body)
                .foregroundStyle(.secondary)
                .frame(minWidth: 40, minHeight: 40)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}
