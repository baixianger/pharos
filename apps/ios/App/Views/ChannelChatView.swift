import PharosDemoData
import SwiftUI

struct ChannelChatView: View {
    @Environment(AppModel.self) private var appModel
    let channel: DemoChannel

    @State private var messages: [DemoChatMessage] = []
    @State private var draft: String = ""

    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 12) {
                    ForEach(messages) { message in
                        MessageBubble(message: message)
                            .onTapGesture {
                                if !message.isFromCurrentUser {
                                    appModel.openRight(.member(id: "mem_sa"))
                                }
                            }
                    }
                }
                .padding()
            }
            ComposerView(text: $draft, onSend: send)
        }
        .background(Color(uiColor: .systemBackground))
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                Button {
                    appModel.openRight(.superAgent(channelId: channel.id))
                } label: {
                    Image(systemName: "sparkles")
                }
                .accessibilityLabel(String(localized: "channel.superAgent"))

                Button {
                    if let thread = appModel.threads.first {
                        appModel.openRight(.thread(id: thread.id))
                    }
                } label: {
                    Image(systemName: "text.bubble")
                }
                .accessibilityLabel(String(localized: "channel.threads"))
            }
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
