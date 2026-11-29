import PharosDemoData
import SwiftUI

struct ChannelChatView: View {
    @Environment(AppModel.self) private var appModel
    let channel: DemoChannel

    @State private var messages: [DemoChatMessage] = []
    @State private var draft: String = ""
    @State private var showSearchStub = false

    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(messages.enumerated()), id: \.element.id) { index, message in
                        let previous = index > 0 ? messages[index - 1] : nil
                        SlackMessageRow(
                            message: message,
                            showsHeader: SlackMessageGrouping.showsHeader(for: message, previous: previous),
                            onOpenThread: { threadId in
                                appModel.openRight(.thread(id: threadId))
                            }
                        )
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
            }

            ComposerView(
                text: $draft,
                configuration: .channel(title: channel.title),
                onSend: send
            )
        }
        .background(Color(uiColor: .systemBackground))
        .toolbar {
            ToolbarItem(placement: .principal) {
                Button {
                    // Channel switcher stub — list stays in left drawer.
                } label: {
                    HStack(spacing: 4) {
                        Text("#\(channel.title)")
                            .font(.headline)
                            .foregroundStyle(.primary)
                        Image(systemName: "chevron.down")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                    }
                }
                .buttonStyle(.plain)
                .accessibilityLabel(String(format: String(localized: "channel.title"), channel.title))
            }
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    showSearchStub = true
                } label: {
                    Image(systemName: "magnifyingglass")
                }
                .accessibilityLabel(String(localized: "channel.search"))
            }
        }
        .alert(String(localized: "channel.search"), isPresented: $showSearchStub) {
            Button(String(localized: "common.ok"), role: .cancel) {}
        } message: {
            Text(String(localized: "channel.searchStub"))
        }
        .task { await reload() }
    }

    private func reload() async {
        messages = (try? await appModel.data.listMessages(conversationId: channel.id)) ?? []
    }

    private func send() {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        draft = ""
        Task {
            _ = try? await appModel.data.sendMessage(conversationId: channel.id, text: text)
            await reload()
        }
    }
}
