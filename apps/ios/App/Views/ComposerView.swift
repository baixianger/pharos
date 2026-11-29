import SwiftUI

/// Shared composers: ChatGPT pill, Slack channel bar, dsh-ios session card, plain.
enum ComposerStyle: Equatable {
    /// Floating rounded bar: + · field · mic · voice (Super Agent).
    case chatGPT
    /// Slack: “Message #channel” + toolbar icons + Send (Channel only).
    case slack(channelTitle: String)
    /// DeepSeek Harness session composer (material card, model chip, send/stop).
    case session(modelLabel: String, isRunning: Bool)
    /// Minimal fallback (threads).
    case plain
}

struct ComposerView: View {
    @Binding var text: String
    var style: ComposerStyle = .plain
    var onSend: () -> Void
    var onStop: (() -> Void)? = nil

    private var canSend: Bool {
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        switch style {
        case .chatGPT:
            chatGPTBar
        case .slack(let title):
            slackBar(channelTitle: title)
        case .session(let modelLabel, let isRunning):
            sessionDSHBar(modelLabel: modelLabel, isRunning: isRunning)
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

    /// Mirrors dsh-ios `ComposerView` chrome: material rounded card, +, model, mic, send/stop.
    private func sessionDSHBar(modelLabel: String, isRunning: Bool) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            TextField(String(localized: "composer.sessionPlaceholder"), text: $text, axis: .vertical)
                .lineLimit(1...6)
                .font(.body)
                .padding(.horizontal, 4)
                .padding(.top, 2)

            HStack(spacing: 4) {
                Button {} label: {
                    Image(systemName: "plus")
                        .font(.title3)
                        .frame(width: 44, height: 44)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(String(localized: "composer.attach"))

                Button {} label: {
                    Image(systemName: "lock.shield")
                        .font(.body)
                        .foregroundStyle(.primary)
                        .frame(width: 44, height: 44)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(String(localized: "composer.permission"))

                Spacer(minLength: 4)

                HStack(spacing: 4) {
                    Image(systemName: "bolt.fill")
                        .font(.caption)
                    Text(modelLabel)
                        .font(.caption.weight(.semibold))
                        .lineLimit(1)
                }
                .padding(.horizontal, 6)
                .frame(minHeight: 44)
                .accessibilityElement(children: .combine)
                .accessibilityLabel(String(localized: "composer.model"))
                .accessibilityValue(modelLabel)

                Button {} label: {
                    Image(systemName: "mic")
                        .font(.title3)
                        .foregroundStyle(.primary)
                        .frame(width: 44, height: 44)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(String(localized: "composer.mic"))

                if isRunning {
                    Button {
                        onStop?()
                    } label: {
                        Image(systemName: "stop.fill")
                            .font(.caption.weight(.bold))
                            .foregroundStyle(.white)
                            .frame(width: 44, height: 44)
                            .background(Color.primary, in: Circle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(String(localized: "composer.stop"))
                } else {
                    Button(action: onSend) {
                        Image(systemName: "arrow.up")
                            .font(.body.weight(.bold))
                            .foregroundStyle(canSend ? Color(uiColor: .systemBackground) : .secondary)
                            .frame(width: 44, height: 44)
                            .background(
                                canSend ? Color.primary : Color.secondary.opacity(0.12),
                                in: Circle()
                            )
                    }
                    .buttonStyle(.plain)
                    .disabled(!canSend)
                    .accessibilityLabel(String(localized: "composer.send"))
                }
            }
        }
        .padding(.leading, 12)
        .padding(.trailing, 8)
        .padding(.vertical, 8)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 22, style: .continuous)
                .stroke(Color.secondary.opacity(0.16), lineWidth: 0.5)
        )
        .shadow(color: .black.opacity(0.08), radius: 16, y: 6)
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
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
