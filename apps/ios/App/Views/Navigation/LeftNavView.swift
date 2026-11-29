import PharosDemoData
import SwiftUI

/// ChatGPT-style sidebar: icon + text rows; selected row may use a barely-visible
/// `quaternarySystemFill` rounded fill (no shadow/border/card). Non-selected: clear.
/// Also: semibold + accent icon, 44pt hit targets, Dynamic Type.
struct LeftNavView: View {
    @Environment(AppModel.self) private var appModel

    /// ChatGPT-level selection wash — adapts in dark mode via UIKit dynamic colors.
    private var selectedRowFill: Color {
        Color(uiColor: .quaternarySystemFill)
    }

    var body: some View {
        @Bindable var model = appModel
        VStack(spacing: 0) {
            HStack {
                Text("Pharos")
                    .font(.title.weight(.semibold))
                    .accessibilityAddTraits(.isHeader)
                Spacer()
                Button {
                    model.showSettings = true
                } label: {
                    Image(systemName: "gearshape")
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.borderless)
                .accessibilityLabel(String(localized: "tab.settings"))
                .accessibilityIdentifier("nav.settings")
            }
            .padding(.horizontal, 20)
            .padding(.top, 8)

            Picker(String(localized: "nav.section"), selection: $model.section) {
                ForEach(NavSection.allCases) { section in
                    Text(String(localized: section.titleKey)).tag(section)
                }
            }
            .pickerStyle(.segmented)
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
            .accessibilityLabel(String(localized: "nav.section"))
            .onChange(of: model.section) { _, next in
                model.selectSection(next)
            }

            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    sectionHeader(String(localized: model.section.titleKey))

                    switch model.section {
                    case .sessions:
                        ForEach(Array(model.sessions.enumerated()), id: \.element.id) { index, session in
                            sessionRow(session)
                            if index < model.sessions.count - 1 {
                                thinDivider()
                            }
                        }
                    case .channels:
                        ForEach(Array(model.channels.enumerated()), id: \.element.id) { index, channel in
                            channelRow(channel)
                            if channel.id == model.lastChannelId {
                                channelSubNav(channelId: channel.id)
                            }
                            if index < model.channels.count - 1 {
                                thinDivider()
                            }
                        }
                    case .machines:
                        ForEach(Array(model.machines.enumerated()), id: \.element.id) { index, machine in
                            machineRow(machine)
                            if index < model.machines.count - 1 {
                                thinDivider()
                            }
                        }
                    }
                }
                .padding(.horizontal, 12)
                .padding(.bottom, 24)
            }
        }
        .background(Color(uiColor: .systemBackground))
    }

    private func sectionHeader(_ title: String) -> some View {
        Text(title)
            .font(.subheadline.weight(.bold))
            .foregroundStyle(.primary)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 12)
            .padding(.top, 4)
            .padding(.bottom, 10)
            .accessibilityAddTraits(.isHeader)
    }

    private func thinDivider() -> some View {
        Divider()
            .padding(.leading, 44)
            .padding(.vertical, 6)
    }

    private func sessionRow(_ session: DemoSession) -> some View {
        let selected = session.id == appModel.lastSessionId
        return Button {
            appModel.selectSession(session.id)
        } label: {
            HStack(spacing: 12) {
                Image(systemName: "terminal")
                    .foregroundStyle(selected ? Color.accentColor : Color.secondary)
                    .frame(width: 24, alignment: .center)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(session.title)
                        .font(.body.weight(selected ? .semibold : .regular))
                        .foregroundStyle(.primary)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                    Text(session.agentName)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                Spacer(minLength: 8)
                StatusDot(status: session.status)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
            .background(selectedRowBackground(selected))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(session.title)
        .accessibilityValue(session.agentName)
        .accessibilityAddTraits(selected ? [.isSelected, .isButton] : .isButton)
    }

    private func channelRow(_ channel: DemoChannel) -> some View {
        let selected = channel.id == appModel.lastChannelId
        return Button {
            appModel.selectChannel(channel.id)
        } label: {
            HStack(spacing: 12) {
                Image(systemName: "bubble.left")
                    .foregroundStyle(selected ? Color.accentColor : Color.secondary)
                    .frame(width: 24, alignment: .center)
                    .accessibilityHidden(true)
                Text(channel.title)
                    .font(.body.weight(selected ? .semibold : .regular))
                    .foregroundStyle(.primary)
                    .lineLimit(2)
                    .multilineTextAlignment(.leading)
                Spacer(minLength: 8)
                if channel.unreadCount > 0 {
                    // Small unobtrusive count; keep enough contrast for XCTest a11y audit
                    // (`.secondary` alone was "nearly passed" on iPad).
                    Text("\(channel.unreadCount)")
                        .font(.subheadline)
                        .foregroundStyle(Color.primary.opacity(0.72))
                        .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
            .background(selectedRowBackground(selected))
            .accessibilityElement(children: .ignore)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(channel.title)
        .accessibilityValue(
            channel.unreadCount > 0
                ? String(format: String(localized: "channel.unread"), channel.unreadCount)
                : ""
        )
        .accessibilityAddTraits(selected ? [.isSelected, .isButton] : .isButton)
    }

    private func channelSubNav(channelId: String) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(appModel.threads) { thread in
                let active = {
                    if case .thread(let id) = appModel.rightContent { return id == thread.id }
                    return false
                }()
                subLink(thread.title, systemImage: "text.bubble", active: active) {
                    appModel.openRight(.thread(id: thread.id))
                }
            }
            subLink(
                String(localized: "channel.superAgent"),
                systemImage: "sparkles",
                active: { if case .superAgent = appModel.rightContent { true } else { false } }()
            ) {
                appModel.openRight(.superAgent(channelId: channelId))
            }
            subLink(
                String(localized: "channel.kanban"),
                systemImage: "rectangle.split.3x1",
                active: { if case .kanban = appModel.rightContent { true } else { false } }()
            ) {
                appModel.openRight(.kanban(channelId: channelId))
            }
            subLink(
                String(localized: "channel.files"),
                systemImage: "folder",
                active: { if case .files = appModel.rightContent { true } else { false } }()
            ) {
                appModel.openRight(.files(channelId: channelId))
            }
        }
        .padding(.bottom, 4)
    }

    private func subLink(
        _ title: String,
        systemImage: String,
        active: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 12) {
                Image(systemName: systemImage)
                    .foregroundStyle(active ? Color.accentColor : Color.secondary)
                    .frame(width: 24, alignment: .center)
                    .accessibilityHidden(true)
                Text(title)
                    .font(.body.weight(active ? .semibold : .regular))
                    .foregroundStyle(.primary)
                    .lineLimit(2)
                    .multilineTextAlignment(.leading)
                Spacer(minLength: 0)
            }
            .padding(.leading, 36)
            .padding(.trailing, 12)
            .padding(.vertical, 4)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
            .background(selectedRowBackground(active))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
        .accessibilityAddTraits(active ? [.isSelected, .isButton] : .isButton)
    }

    private func machineRow(_ machine: DemoMachine) -> some View {
        let selected = machine.id == appModel.lastMachineId
        let status = machine.reachable
            ? String(localized: "machine.reachable")
            : String(localized: "machine.unreachable")
        return Button {
            appModel.selectMachine(machine.id)
        } label: {
            HStack(spacing: 12) {
                Image(systemName: "desktopcomputer")
                    .foregroundStyle(selected ? Color.accentColor : Color.secondary)
                    .frame(width: 24, alignment: .center)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(machine.displayName)
                        .font(.body.weight(selected ? .semibold : .regular))
                        .foregroundStyle(.primary)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                    Text(machine.hostname ?? machine.platform ?? machine.id)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                Spacer(minLength: 8)
                Circle()
                    .fill(machine.reachable ? Color.phAccentGreen : Color.phDestructive)
                    .frame(width: 8, height: 8)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
            .background(selectedRowBackground(selected))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(machine.displayName)
        .accessibilityValue(status)
        .accessibilityAddTraits(selected ? [.isSelected, .isButton] : .isButton)
    }

    @ViewBuilder
    private func selectedRowBackground(_ selected: Bool) -> some View {
        if selected {
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(selectedRowFill)
        }
    }
}
