import SwiftUI

/// Shared floating capsule composer (Liquid Glass) for Super Agent, Channel, and Session.
/// v1: text field + send only. Channel tools / attachments / @mentions are out of scope.
struct ComposerConfiguration: Equatable {
    var placeholder: String
    var isRunning: Bool = false
    /// Hook for a future `+` menu (attachments, slash, etc.). Off in v1.
    var showsPlusMenu: Bool = false

    static func superAgent(placeholder: String = String(localized: "composer.askPlaceholder")) -> ComposerConfiguration {
        ComposerConfiguration(placeholder: placeholder)
    }

    static func channel(title: String) -> ComposerConfiguration {
        ComposerConfiguration(
            placeholder: String(format: String(localized: "composer.messageChannel"), title)
        )
    }

    static func session(isRunning: Bool) -> ComposerConfiguration {
        ComposerConfiguration(
            placeholder: String(localized: "composer.sessionPlaceholder"),
            isRunning: isRunning
        )
    }

    static var plain: ComposerConfiguration {
        ComposerConfiguration(placeholder: String(localized: "composer.placeholder"))
    }
}

struct ComposerView: View {
    @Binding var text: String
    var configuration: ComposerConfiguration = .plain
    var onSend: () -> Void
    var onStop: (() -> Void)? = nil

    @FocusState private var focused: Bool

    private var canSend: Bool {
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        HStack(alignment: .bottom, spacing: 10) {
            // Reserved for post-v1 `+` menu — keep layout stable when enabled later.
            if configuration.showsPlusMenu {
                plusMenuHook
            }

            TextField(configuration.placeholder, text: $text, axis: .vertical)
                .focused($focused)
                .lineLimit(1...6)
                .font(.body)
                .frame(maxWidth: .infinity, alignment: .leading)

            primaryAction
        }
        .padding(.leading, configuration.showsPlusMenu ? 8 : 16)
        .padding(.trailing, 8)
        .padding(.vertical, 10)
        .modifier(ComposerCapsuleChrome())
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
    }

    /// Post-v1 entry point — not shown while `showsPlusMenu` is false.
    private var plusMenuHook: some View {
        Button {
            // Intentionally empty in v1.
        } label: {
            Image(systemName: "plus")
                .font(.body.weight(.semibold))
                .foregroundStyle(.primary)
                .frame(width: 36, height: 36)
                .background(Color(uiColor: .tertiarySystemFill), in: Circle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(String(localized: "composer.more"))
        .accessibilityHidden(true)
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
