import SwiftUI

/// Shared floating capsule composer (Liquid Glass) for Super Agent, Channel, and Session.
/// Channel list stays Slack; Channel tools live in the `+` menu and an accessory row while typing.
struct ComposerConfiguration: Equatable {
    var placeholder: String
    /// When set, shows a bolt + model chip (Session / Super Agent).
    var modelLabel: String? = nil
    var isRunning: Bool = false
    /// Channel: @mention, attach, slash, format in `+` menu + typing accessory.
    var showsChannelTools: Bool = false
    /// When idle and empty, primary control can show a voice affordance (Super Agent).
    var showsVoiceWhenEmpty: Bool = false

    static func superAgent(placeholder: String = String(localized: "composer.askPlaceholder")) -> ComposerConfiguration {
        ComposerConfiguration(
            placeholder: placeholder,
            modelLabel: nil,
            isRunning: false,
            showsChannelTools: false,
            showsVoiceWhenEmpty: true
        )
    }

    static func channel(title: String) -> ComposerConfiguration {
        ComposerConfiguration(
            placeholder: String(format: String(localized: "composer.messageChannel"), title),
            modelLabel: nil,
            isRunning: false,
            showsChannelTools: true,
            showsVoiceWhenEmpty: false
        )
    }

    static func session(modelLabel: String, isRunning: Bool) -> ComposerConfiguration {
        ComposerConfiguration(
            placeholder: String(localized: "composer.sessionPlaceholder"),
            modelLabel: modelLabel,
            isRunning: isRunning,
            showsChannelTools: false,
            showsVoiceWhenEmpty: false
        )
    }

    static var plain: ComposerConfiguration {
        ComposerConfiguration(
            placeholder: String(localized: "composer.placeholder"),
            modelLabel: nil,
            isRunning: false,
            showsChannelTools: false,
            showsVoiceWhenEmpty: false
        )
    }
}

struct ComposerView: View {
    @Binding var text: String
    var configuration: ComposerConfiguration = .plain
    var onSend: () -> Void
    var onStop: (() -> Void)? = nil

    @FocusState private var focused: Bool
    @State private var stubTitle: String?
    @State private var showStub = false

    private var canSend: Bool {
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private var isTyping: Bool {
        focused || canSend
    }

    private var showsAccessory: Bool {
        configuration.showsChannelTools && isTyping
    }

    var body: some View {
        VStack(spacing: 8) {
            if showsAccessory {
                channelAccessoryRow
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }

            capsule
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .animation(.easeInOut(duration: 0.18), value: showsAccessory)
        .alert(stubTitle ?? "", isPresented: $showStub) {
            Button(String(localized: "common.ok"), role: .cancel) {}
        } message: {
            Text(String(localized: "composer.toolStub"))
        }
    }

    private func presentStub(_ title: String) {
        stubTitle = title
        showStub = true
    }

    private var capsule: some View {
        VStack(alignment: .leading, spacing: 8) {
            TextField(configuration.placeholder, text: $text, axis: .vertical)
                .focused($focused)
                .lineLimit(1...6)
                .font(.body)
                .padding(.horizontal, 4)
                .padding(.top, 2)

            HStack(spacing: 4) {
                plusControl

                if let model = configuration.modelLabel, !model.isEmpty {
                    Spacer(minLength: 4)
                    modelChip(model)
                } else {
                    Spacer(minLength: 4)
                }

                Button {
                    presentStub(String(localized: "composer.mic"))
                } label: {
                    Image(systemName: "mic")
                        .font(.title3)
                        .foregroundStyle(.primary)
                        .frame(width: 44, height: 44)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(String(localized: "composer.mic"))

                primaryAction
            }
        }
        .padding(.leading, 12)
        .padding(.trailing, 8)
        .padding(.vertical, 8)
        .modifier(ComposerCapsuleChrome())
    }

    @ViewBuilder
    private var plusControl: some View {
        if configuration.showsChannelTools {
            Menu {
                Button {
                    insertToken("@")
                } label: {
                    Label(String(localized: "composer.mention"), systemImage: "at")
                }
                Button {
                    presentStub(String(localized: "composer.attach"))
                } label: {
                    Label(String(localized: "composer.attach"), systemImage: "paperclip")
                }
                Button {
                    presentStub(String(localized: "composer.photo"))
                } label: {
                    Label(String(localized: "composer.photo"), systemImage: "photo")
                }
                Button {
                    insertToken("/")
                } label: {
                    Label(String(localized: "composer.slash"), systemImage: "terminal")
                }
                Button {
                    presentStub(String(localized: "composer.format"))
                } label: {
                    Label(String(localized: "composer.format"), systemImage: "textformat")
                }
            } label: {
                Image(systemName: "plus")
                    .font(.body.weight(.semibold))
                    .foregroundStyle(.primary)
                    .frame(width: 36, height: 36)
                    .background(Color(uiColor: .tertiarySystemFill), in: Circle())
            }
            .accessibilityLabel(String(localized: "composer.more"))
        } else {
            Menu {
                Button {
                    presentStub(String(localized: "composer.attach"))
                } label: {
                    Label(String(localized: "composer.attach"), systemImage: "paperclip")
                }
                if configuration.modelLabel != nil {
                    Button {
                        presentStub(String(localized: "composer.permission"))
                    } label: {
                        Label(String(localized: "composer.permission"), systemImage: "lock.shield")
                    }
                }
            } label: {
                Image(systemName: "plus")
                    .font(.body.weight(.semibold))
                    .foregroundStyle(.primary)
                    .frame(width: 36, height: 36)
                    .background(Color(uiColor: .tertiarySystemFill), in: Circle())
            }
            .accessibilityLabel(String(localized: "composer.attach"))
        }
    }

    private var channelAccessoryRow: some View {
        HStack(spacing: 8) {
            accessoryChip(systemName: "at", label: String(localized: "composer.mention")) {
                insertToken("@")
            }
            accessoryChip(systemName: "textformat", label: String(localized: "composer.format")) {
                presentStub(String(localized: "composer.format"))
            }
            accessoryChip(systemName: "terminal", label: String(localized: "composer.slash")) {
                insertToken("/")
            }
            accessoryChip(systemName: "photo", label: String(localized: "composer.photo")) {
                presentStub(String(localized: "composer.photo"))
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 4)
    }

    private func accessoryChip(systemName: String, label: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: systemName)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.primary)
                .frame(minWidth: 40, minHeight: 36)
                .background(.ultraThinMaterial, in: Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }

    private func modelChip(_ label: String) -> some View {
        HStack(spacing: 4) {
            Image(systemName: "bolt.fill")
                .font(.caption)
            Text(label)
                .font(.caption.weight(.semibold))
                .lineLimit(1)
        }
        .padding(.horizontal, 8)
        .frame(minHeight: 36)
        .background(Color(uiColor: .tertiarySystemFill), in: Capsule())
        .accessibilityElement(children: .combine)
        .accessibilityLabel(String(localized: "composer.model"))
        .accessibilityValue(label)
    }

    @ViewBuilder
    private var primaryAction: some View {
        if configuration.isRunning {
            Button {
                onStop?()
            } label: {
                Image(systemName: "stop.fill")
                    .font(.caption.weight(.bold))
                    .foregroundStyle(.white)
                    .frame(width: 36, height: 36)
                    .background(Color.primary, in: Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(String(localized: "composer.stop"))
        } else if configuration.showsVoiceWhenEmpty, !canSend {
            Button {
                presentStub(String(localized: "composer.voice"))
            } label: {
                Image(systemName: "waveform")
                    .font(.body.weight(.semibold))
                    .foregroundStyle(.primary)
                    .frame(width: 36, height: 36)
                    .background(Color.primary.opacity(0.08), in: Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(String(localized: "composer.voice"))
        } else {
            Button(action: onSend) {
                Image(systemName: "arrow.up")
                    .font(.body.weight(.bold))
                    .foregroundStyle(canSend ? Color(uiColor: .systemBackground) : .secondary)
                    .frame(width: 36, height: 36)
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

    private func insertToken(_ token: String) {
        if text.isEmpty || text.hasSuffix(" ") || text.hasSuffix("\n") {
            text += token
        } else {
            text += " " + token
        }
        focused = true
    }
}

// MARK: - Liquid Glass chrome

private struct ComposerCapsuleChrome: ViewModifier {
    private let corner: CGFloat = 22

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: corner, style: .continuous)
        if #available(iOS 26.0, *) {
            content
                .glassEffect(.regular, in: shape)
                .overlay(shape.stroke(Color.secondary.opacity(0.12), lineWidth: 0.5))
                .shadow(color: .black.opacity(0.08), radius: 16, y: 6)
        } else {
            content
                .background(.regularMaterial, in: shape)
                .overlay(shape.stroke(Color.secondary.opacity(0.16), lineWidth: 0.5))
                .shadow(color: .black.opacity(0.08), radius: 16, y: 6)
        }
    }
}
