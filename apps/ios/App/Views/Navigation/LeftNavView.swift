import PharosDemoData
import SwiftUI

struct LeftNavView: View {
    @Environment(AppModel.self) private var appModel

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
                LazyVStack(alignment: .leading, spacing: 4) {
                    switch model.section {
                    case .sessions:
                        ForEach(model.sessions) { session in
                            sessionRow(session)
                        }
                    case .channels:
                        ForEach(model.channels) { channel in
                            channelRow(channel)
                            if channel.id == model.lastChannelId {
                                channelSubNav(channelId: channel.id)
                            }
                        }
                    case .machines:
                        ForEach(model.machines) { machine in
                            machineRow(machine)
                        }
                    }
                }
                .padding(.horizontal, 16)
                .padding(.bottom, 24)
            }
        }
        .background(Color(uiColor: .systemBackground))
    }

    private func sessionRow(_ session: DemoSession) -> some View {
        let selected = session.id == appModel.lastSessionId
        return Button {
            appModel.selectSession(session.id)
        } label: {
            HStack(spacing: 10) {
                StatusDot(status: session.status)
                VStack(alignment: .leading, spacing: 2) {
                    Text(session.title)
                        .font(.body.weight(selected ? .semibold : .regular))
                        .foregroundStyle(.primary)
                        .lineLimit(2)
                    Text(session.agentName)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                Spacer(minLength: 8)
                ContextRing(fill: session.contextFill)
                    .frame(width: 22, height: 22)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .frame(minHeight: 44)
            .background(selected ? Color.phSurfaceSelected : Color.clear, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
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
            HStack {
                Text(channel.title)
                    .font(.body.weight(selected ? .semibold : .regular))
                    .foregroundStyle(.primary)
                    .lineLimit(2)
                Spacer(minLength: 8)
                if channel.unreadCount > 0 {
                    Text("\(channel.unreadCount)")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.primary)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 4)
                        .background(Color(uiColor: .tertiarySystemFill), in: Capsule())
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .frame(minHeight: 44)
            .background(selected ? Color.phSurfaceSelected : Color.clear, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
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
        VStack(alignment: .leading, spacing: 2) {
            ForEach(appModel.threads) { thread in
                Button {
                    appModel.openRight(.thread(id: thread.id))
                } label: {
                    Label(thread.title, systemImage: "text.bubble")
                        .font(.subheadline)
                        .foregroundStyle(.primary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.leading, 28)
                        .padding(.trailing, 12)
                        .frame(minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(thread.title)
            }
            subLink(String(localized: "channel.superAgent"), systemImage: "sparkles") {
                appModel.openRight(.superAgent(channelId: channelId))
            }
            subLink(String(localized: "channel.kanban"), systemImage: "rectangle.split.3x1") {
                appModel.openRight(.kanban(channelId: channelId))
            }
            subLink(String(localized: "channel.files"), systemImage: "folder") {
                appModel.openRight(.files(channelId: channelId))
            }
        }
        .padding(.bottom, 8)
    }

    private func subLink(_ title: String, systemImage: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Label(title, systemImage: systemImage)
                .font(.subheadline)
                .foregroundStyle(.primary)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.leading, 28)
                .padding(.trailing, 12)
                .frame(minHeight: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
    }

    private func machineRow(_ machine: DemoMachine) -> some View {
        let selected = machine.id == appModel.lastMachineId
        let status = machine.reachable
            ? String(localized: "machine.reachable")
            : String(localized: "machine.unreachable")
        return Button {
            appModel.selectMachine(machine.id)
        } label: {
            HStack(spacing: 10) {
                Circle()
                    .fill(machine.reachable ? Color.phAccentGreen : Color.phDestructive)
                    .frame(width: 10, height: 10)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(machine.displayName)
                        .font(.body.weight(selected ? .semibold : .regular))
                        .foregroundStyle(.primary)
                        .lineLimit(2)
                    Text(machine.hostname ?? machine.platform ?? machine.id)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                Spacer(minLength: 8)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .frame(minHeight: 44)
            .background(selected ? Color.phSurfaceSelected : Color.clear, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(machine.displayName)
        .accessibilityValue(status)
        .accessibilityAddTraits(selected ? [.isSelected, .isButton] : .isButton)
    }
}
