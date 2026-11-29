import PharosDemoData
import SwiftUI

struct SuperAgentChatView: View {
    @Environment(AppModel.self) private var appModel
    let channelId: String

    @State private var state: DemoSuperAgentState?
    @State private var draft: String = ""
    @State private var compactStubAlert = false
    private let bottomID = "sa_bottom"

    var body: some View {
        VStack(spacing: 0) {
            if let state {
                ZStack(alignment: .bottom) {
                    ScrollViewReader { proxy in
                        ScrollView {
                            LazyVStack(alignment: .leading, spacing: 16) {
                                if let first = state.messages.first {
                                    ChatDateSeparator(date: first.createdAt)
                                }
                                ForEach(state.messages) { message in
                                    DirectMessageBubble(message: message)
                                        .id(message.id)
                                }
                                Color.clear.frame(height: 1).id(bottomID)
                            }
                            .padding(.horizontal, 16)
                            .padding(.top, 8)
                            .padding(.bottom, 96)
                        }
                        .scrollDismissesKeyboard(.interactively)
                        .overlay(alignment: .bottom) {
                            // ChatGPT-style scroll affordance (demo always shows when content exists).
                            if state.messages.count > 1 {
                                Button {
                                    withAnimation(.easeOut(duration: 0.25)) {
                                        proxy.scrollTo(bottomID, anchor: .bottom)
                                    }
                                } label: {
                                    Image(systemName: "arrow.down")
                                        .font(.subheadline.weight(.semibold))
                                        .foregroundStyle(.primary)
                                        .frame(width: 36, height: 36)
                                        .background(.ultraThinMaterial, in: Circle())
                                        .shadow(color: .black.opacity(0.12), radius: 6, y: 2)
                                }
                                .frame(maxWidth: .infinity)
                                .padding(.bottom, 100)
                                .accessibilityLabel(String(localized: "composer.scrollToBottom"))
                            }
                        }
                    }

                    ComposerView(text: $draft, configuration: .superAgent(), onSend: send)
                }
            } else {
                ProgressView()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(Color(uiColor: .systemBackground))
        .navigationTitle(String(localized: "channel.superAgent"))
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Button {
                        compactStubAlert = true
                    } label: {
                        Label(String(localized: "superAgent.compact"), systemImage: "arrow.down.right.and.arrow.up.left")
                    }
                    .disabled(!(state?.compactionSupported ?? false))
                } label: {
                    ContextRing(fill: state?.contextFill ?? 0)
                        .frame(width: 22, height: 22)
                }
                .accessibilityLabel(
                    String(format: String(localized: "context.fill"), Int((state?.contextFill ?? 0) * 100))
                )
            }
        }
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
