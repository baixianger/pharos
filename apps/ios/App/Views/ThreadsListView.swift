import PharosDemoData
import SwiftUI

struct ThreadsListView: View {
    let channel: DemoChannel
    let threads: [DemoThread]

    var body: some View {
        List(threads) { thread in
            NavigationLink {
                ThreadChatView(thread: thread)
            } label: {
                VStack(alignment: .leading, spacing: 4) {
                    Text(thread.title)
                        .font(.body.weight(.semibold))
                    Text(thread.updatedAt, style: .relative)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
        }
        .navigationTitle(String(localized: "channel.threads"))
        .overlay {
            if threads.isEmpty {
                ContentUnavailableView(
                    String(localized: "threads.empty"),
                    systemImage: "text.bubble"
                )
            }
        }
    }
}

struct ThreadChatView: View {
    @Environment(AppModel.self) private var appModel
    let thread: DemoThread
    @State private var messages: [DemoChatMessage] = []
    @State private var draft: String = ""

    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 12) {
                    ForEach(messages) { message in
                        MessageBubble(message: message)
                    }
                }
                .padding()
            }
            ComposerView(text: $draft, onSend: send)
        }
        .navigationTitle(thread.title)
        .navigationBarTitleDisplayMode(.inline)
        .task { await reload() }
    }

    private func reload() async {
        messages = (try? await appModel.data.listMessages(conversationId: thread.id)) ?? []
    }

    private func send() {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        draft = ""
        Task {
            _ = try? await appModel.data.sendMessage(conversationId: thread.id, text: text)
            await reload()
        }
    }
}
