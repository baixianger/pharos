import PharosDemoData
import SwiftUI

struct ChannelsListView: View {
    @Environment(AppModel.self) private var appModel
    @State private var channels: [DemoChannel] = []
    @State private var errorText: String?

    var body: some View {
        List(channels) { channel in
            NavigationLink(value: channel) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(channel.title)
                        .font(.body.weight(.semibold))
                    Text(channel.updatedAt, style: .relative)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .padding(.vertical, 4)
            }
        }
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
