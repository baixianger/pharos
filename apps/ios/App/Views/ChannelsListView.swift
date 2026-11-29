import PharosDemoData
import SwiftUI

struct ChannelsListView: View {
    @Environment(AppModel.self) private var appModel
    @State private var channels: [DemoChannel] = []
    @State private var errorText: String?

    var body: some View {
        List(channels) { channel in
            NavigationLink(value: channel) {
                HStack(spacing: 12) {
                    Image(systemName: "bubble.left")
                        .foregroundStyle(.secondary)
                        .frame(width: 22)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(channel.title)
                            .font(.body)
                        Text(channel.updatedAt.formatted(.relative(presentation: .named)))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                .frame(minHeight: 44)
            }
        }
        .listStyle(.plain)
        .navigationTitle(String(localized: "tab.channels"))
        .navigationDestination(for: DemoChannel.self) { channel in
            ChannelChatView(channel: channel)
        }
        .overlay {
            if let errorText {
                Text(errorText).foregroundStyle(.red)
            } else if channels.isEmpty {
                ContentUnavailableView(
                    String(localized: "channels.empty"),
                    systemImage: "bubble.left"
                )
            }
        }
        .task { await reload() }
        .refreshable { await reload() }
    }

    private func reload() async {
        do {
            channels = try await appModel.data.listChannels()
            errorText = nil
        } catch {
            errorText = String(localized: "error.loadFailed")
        }
    }
}
