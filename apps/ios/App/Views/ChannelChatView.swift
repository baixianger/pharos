import PharosDemoData
import SwiftUI

struct ChannelChatView: View {
    @Environment(AppModel.self) private var appModel
    let channel: DemoChannel

    @State private var messages: [DemoChatMessage] = []
    @State private var threads: [DemoThread] = []
    @State private var draft: String = ""
    @State private var showThreads = false
    @State private var showSuperAgent = false
    @State private var selectedMember: DemoMember?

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
        .background(Color.phBackgroundPrimary)
        .navigationTitle(channel.title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                Button {
                    showSuperAgent = true
                } label: {
                    Image(systemName: "sparkles")
                }
                .accessibilityLabel(String(localized: "channel.superAgent"))

                Button {
                    showThreads = true
                } label: {
                    Image(systemName: "text.bubble")
                }
                .accessibilityLabel(String(localized: "channel.threads"))
            }
        }
        .sheet(isPresented: $showThreads) {
            NavigationStack {
                ThreadsListView(channel: channel, threads: threads)
            }
            .presentationDetents([.medium, .large])
        }
        .sheet(isPresented: $showSuperAgent) {
            NavigationStack {
                SuperAgentChatView(channelId: channel.id)
            }
        }
        .sheet(item: $selectedMember) { member in
            MemberDetailView(member: member)
        }
        .task { await reload() }
    }

    private func reload() async {
        messages = (try? await appModel.data.listMessages(conversationId: channel.id)) ?? []
        threads = (try? await appModel.data.listThreads(channelId: channel.id)) ?? []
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
