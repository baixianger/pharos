import Foundation

public struct ClientChannelRepository: Sendable, Codable, Equatable {
    public let channelId: String
    public let githubHost: String
    public let repoId: String
    public let fullName: String
    public let installationId: String?
    public let allowedEvents: [String]
    public let enabled: Bool
    public let createdAt: Double
}

/// An authoritative binding in one exact conversation. No parent binding fallback.
public struct ClientChatBinding: Sendable, Codable, Equatable {
    public let conversation: ClientConversationRef
    public let memberId: String
    public let hostId: String
    public let provider: String
    public let sessionId: String
    public let version: Int64
    public let updatedAt: String
}

public struct ClientChatSuperAgent: Sendable, Codable, Equatable {
    public let conversation: ClientConversationRef
    public let mode: String
    public let memberId: String?
    public let sessionId: String?
    public let hostId: String?
    public let status: String
    public let updatedAt: String
}

/// Admission reports submission, not completed Agent work or invented rounds.
public struct ClientChatDispatchResult: Sendable, Codable, Equatable {
    public let conversation: ClientConversationRef
    public let memberId: String?
    public let messageId: String
    public let message: ClientChatMessage
    public let admission: JSONValue
}

public struct ClientChatJoinPrompt: Sendable, Codable, Equatable {
    public let conversation: ClientConversationRef
    public let memberId: String
    public let requiresAdminEnrollment: Bool
    public let prompt: String
    public let command: String
}

public struct ClientChatReadResult: Sendable, Codable, Equatable {
    public let conversation: ClientConversationRef
    public let memberId: String
    public let consumed: Int
}
