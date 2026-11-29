import PharosDemoData
import SwiftUI

struct SuperAgentChatView: View {
    @Environment(AppModel.self) private var appModel
    let channelId: String

    @State private var state: DemoSuperAgentState?
    @State private var draft: String = ""
    @State private var compactStubAlert = false

    var body: some View {
        VStack(spacing: 0) {
            if let state {
                HStack {
                    Text(state.displayName)
                        .font(.headline)
                    Spacer()
                    ContextRing(fill: state.contextFill)
                        .frame(width: 28, height: 28)
                    Button(String(localized: "superAgent.compact")) {
                        compactStubAlert = true
                    }
                    .disabled(!state.compactionSupported)
                    .opacity(state.compactionSupported ? 1 : 0.45)
                }
                .padding(.horizontal)
                .padding(.vertical, 8)

                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        ForEach(state.messages) { message in
                            DirectMessageBubble(message: message)
                        }
                    }
                    .padding()
                }
            } else {
                ProgressView()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            ComposerView(text: $draft, onSend: send)
        }
        .navigationTitle(String(localized: "channel.superAgent"))
        .navigationBarTitleDisplayMode(.inline)
        .alert(String(localized: "superAgent.compactStubTitle"), isPresented: $compactStubAlert) {
            Button(String(localized: "common.ok"), role: .cancel) {}
        } message: {
            Text(String(localized: "superAgent.compactStubBody"))
        }
        .task { await reload() }
    }

    private func reload() async {
        state = try? await appModel.data.superAgentState(channelId: channelId)
    }

    private func send() {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        draft = ""
        Task {
            _ = try? await appModel.data.sendSuperAgentMessage(channelId: channelId, text: text)
            await reload()
        }
    }
}
