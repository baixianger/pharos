import Foundation

// Session-only services must fail explicitly rather than manufacture chat success.
public extension PharosClientService {
    private func chatUnavailable() -> PharosClientError { .operationFailed("This client service does not provide the requested Channel/Thread operation") }
    func fetchChannels() async throws -> [ClientChannelSummary] { throw chatUnavailable() }
    func fetchChannelRepositories(channelId: String) async throws -> [ClientChannelRepository] { throw chatUnavailable() }
    func bindChannelRepository(channelId: String, githubHost: String, repoId: String, fullName: String, allowedEvents: [String]) async throws -> ClientChannelRepository { throw chatUnavailable() }
    func unbindChannelRepository(channelId: String, githubHost: String, repoId: String) async throws { throw chatUnavailable() }
    func reconcileChatDelivery(conversation: ClientConversationRef, messageId: String, memberId: String, state: String, error: String?) async throws { throw chatUnavailable() }
    func fetchChannel(channelId: String) async throws -> ClientChannelSummary { throw chatUnavailable() }
    func createChannel(title: String, projectIds: [String], memberIds: [String], idempotencyKey: String) async throws -> ClientChannelSummary { throw chatUnavailable() }
    func updateChannel(channelId: String, title: String?, projectIds: [String]?) async throws -> ClientChannelSummary { throw chatUnavailable() }
    func fetchThreads(channelId: String) async throws -> [ClientThreadSummary] { throw chatUnavailable() }
    func fetchThread(conversation: ClientConversationRef) async throws -> ClientThreadSummary { throw chatUnavailable() }
    func createThread(channelId: String, title: String, rootMessageId: String?, projectIds: [String], idempotencyKey: String) async throws -> ClientThreadSummary { throw chatUnavailable() }
    func updateThread(conversation: ClientConversationRef, title: String?, projectIds: [String]?, status: ClientThreadStatus?) async throws -> ClientThreadSummary { throw chatUnavailable() }
    func assignThread(conversation: ClientConversationRef, memberId: String?) async throws -> ClientThreadSummary { throw chatUnavailable() }
    func fetchChatMessages(conversation: ClientConversationRef, since: String? = nil, limit: Int? = nil) async throws -> [ClientChatMessage] { throw chatUnavailable() }
    func sendChatMessage(conversation: ClientConversationRef, text: String, targetMemberIds: [String], replyToMessageId: String? = nil, idempotencyKey: String) async throws -> ClientChatMessage { throw chatUnavailable() }
    func fetchChatMembers(conversation: ClientConversationRef) async throws -> [ClientMemberDetail] { throw chatUnavailable() }
    func fetchChatBindings(conversation: ClientConversationRef) async throws -> [ClientChatBinding] { throw chatUnavailable() }
    func bindChatSession(conversation: ClientConversationRef, memberId: String, sessionId: String) async throws -> ClientChatBinding { throw chatUnavailable() }
    func unbindChatSession(conversation: ClientConversationRef, memberId: String) async throws { throw chatUnavailable() }
    func acknowledgeChatRead(conversation: ClientConversationRef, upToMessageId: String?) async throws -> ClientChatReadResult { throw chatUnavailable() }
    func fetchChatSuperAgent(conversation: ClientConversationRef) async throws -> ClientChatSuperAgent { throw chatUnavailable() }
    func setChatSuperAgent(conversation: ClientConversationRef, mode: String, memberId: String?) async throws -> ClientChatSuperAgent { throw chatUnavailable() }
    func dispatchChatSuperAgent(conversation: ClientConversationRef, objective: String, maxAutomaticDeliveries: Int, tasks: [String], idempotencyKey: String) async throws -> ClientChatDispatchResult { throw chatUnavailable() }
    func fetchChatJoinPrompt(conversation: ClientConversationRef, memberId: String) async throws -> ClientChatJoinPrompt { throw chatUnavailable() }
}
