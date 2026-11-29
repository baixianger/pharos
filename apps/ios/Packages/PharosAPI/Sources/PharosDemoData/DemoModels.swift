import Foundation

/// TEMPORARY demo / fixture models for UI development when OpenAPI lacks typed
/// response schemas (esp. Node). Marked clearly; replace with generated types
/// as soon as `docs/ios/api-requests.md` items land. Do not treat as wire DTOs.

public struct DemoChannel: Identifiable, Sendable, Equatable, Hashable {
    public var id: String
    public var title: String
    public var unreadCount: Int
    public var updatedAt: Date

    public init(id: String, title: String, unreadCount: Int = 0, updatedAt: Date = .now) {
        self.id = id
        self.title = title
        self.unreadCount = unreadCount
        self.updatedAt = updatedAt
    }
}

public struct DemoThread: Identifiable, Sendable, Equatable, Hashable {
    public var id: String
    public var channelId: String
    public var title: String
    public var updatedAt: Date

    public init(id: String, channelId: String, title: String, updatedAt: Date = .now) {
        self.id = id
        self.channelId = channelId
        self.title = title
        self.updatedAt = updatedAt
    }
}

public struct DemoReactionSummary: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { emoji }
    public var emoji: String
    public var count: Int
    /// When true, chip uses the “mine” highlight (Slack blue border).
    public var reactedByMe: Bool

    public init(emoji: String, count: Int, reactedByMe: Bool = false) {
        self.emoji = emoji
        self.count = count
        self.reactedByMe = reactedByMe
    }
}

public enum DemoMessageAttachmentKind: String, Sendable, Equatable, Hashable {
    case event
    case file
}

/// Slack-style attachment / event card under a channel message.
public struct DemoMessageAttachment: Identifiable, Sendable, Equatable, Hashable {
    public var id: String
    public var kind: DemoMessageAttachmentKind
    public var title: String
    public var subtitle: String?
    public var accentHex: UInt32

    public init(
        id: String = UUID().uuidString,
        kind: DemoMessageAttachmentKind,
        title: String,
        subtitle: String? = nil,
        accentHex: UInt32 = 0x2BAC76
    ) {
        self.id = id
        self.kind = kind
        self.title = title
        self.subtitle = subtitle
        self.accentHex = accentHex
    }
}

public struct DemoChatMessage: Identifiable, Sendable, Equatable, Hashable {
    public var id: String
    public var conversationId: String
    public var senderName: String
    public var text: String
    public var isFromCurrentUser: Bool
    public var createdAt: Date
    /// Optional member id for avatar → right panel.
    public var senderMemberId: String?
    /// `human` / `agent` / `superagent` — drives avatar badge.
    public var senderRole: String?
    public var replyCount: Int?
    public var threadId: String?
    public var reactionSummaries: [DemoReactionSummary]?
    public var attachment: DemoMessageAttachment?

    public init(
        id: String,
        conversationId: String,
        senderName: String,
        text: String,
        isFromCurrentUser: Bool,
        createdAt: Date = .now,
        senderMemberId: String? = nil,
        senderRole: String? = nil,
        replyCount: Int? = nil,
        threadId: String? = nil,
        reactionSummaries: [DemoReactionSummary]? = nil,
        attachment: DemoMessageAttachment? = nil
    ) {
        self.id = id
        self.conversationId = conversationId
        self.senderName = senderName
        self.text = text
        self.isFromCurrentUser = isFromCurrentUser
        self.createdAt = createdAt
        self.senderMemberId = senderMemberId
        self.senderRole = senderRole
        self.replyCount = replyCount
        self.threadId = threadId
        self.reactionSummaries = reactionSummaries
        self.attachment = attachment
    }
}

public enum DemoToolCallStatus: String, Sendable, Equatable, Hashable {
    case preparing
    case running
    case completed
    case failed
    case interrupted
}

public enum DemoTurnPartKind: String, Sendable, Equatable, Hashable {
    case userText
    case text
    case reasoning
    case toolCall
    case usage
    case error
}

/// Mirrors `NodeReceiptTurnPart` / adapter-dsh `TurnPart` for UI demo + future live mapping.
public struct DemoTurnPart: Identifiable, Sendable, Equatable, Hashable {
    public var id: String
    public var kind: DemoTurnPartKind
    public var text: String?
    public var summary: String?
    public var toolCallId: String?
    public var toolName: String?
    public var toolStatus: DemoToolCallStatus?
    public var toolInput: String?
    public var toolOutput: String?
    public var toolError: String?
    public var usageLabel: String?

    public init(
        id: String = UUID().uuidString,
        kind: DemoTurnPartKind,
        text: String? = nil,
        summary: String? = nil,
        toolCallId: String? = nil,
        toolName: String? = nil,
        toolStatus: DemoToolCallStatus? = nil,
        toolInput: String? = nil,
        toolOutput: String? = nil,
        toolError: String? = nil,
        usageLabel: String? = nil
    ) {
        self.id = id
        self.kind = kind
        self.text = text
        self.summary = summary
        self.toolCallId = toolCallId
        self.toolName = toolName
        self.toolStatus = toolStatus
        self.toolInput = toolInput
        self.toolOutput = toolOutput
        self.toolError = toolError
        self.usageLabel = usageLabel
    }
}

public struct DemoSessionTurn: Identifiable, Sendable, Equatable, Hashable {
    public var id: String
    public var turnNumber: Int
    public var parts: [DemoTurnPart]

    public init(id: String, turnNumber: Int, parts: [DemoTurnPart]) {
        self.id = id
        self.turnNumber = turnNumber
        self.parts = parts
    }
}

public struct DemoSessionTranscript: Sendable, Equatable, Hashable {
    public var sessionId: String
    public var turns: [DemoSessionTurn]
    public var isStreaming: Bool

    public init(sessionId: String, turns: [DemoSessionTurn], isStreaming: Bool = false) {
        self.sessionId = sessionId
        self.turns = turns
        self.isStreaming = isStreaming
    }
}

public enum DemoSessionStatus: String, Sendable, Equatable, Hashable {
    case idle
    case running
    case needsHuman
    case offline
}

public struct DemoSession: Identifiable, Sendable, Equatable, Hashable {
    public var id: String
    public var title: String
    public var agentName: String
    public var status: DemoSessionStatus
    /// 0…1 context fill; drives the context ring.
    public var contextFill: Double
    public var updatedAt: Date

    public init(
        id: String,
        title: String,
        agentName: String,
        status: DemoSessionStatus,
        contextFill: Double,
        updatedAt: Date = .now
    ) {
        self.id = id
        self.title = title
        self.agentName = agentName
        self.status = status
        self.contextFill = min(1, max(0, contextFill))
        self.updatedAt = updatedAt
    }
}

public struct DemoMember: Identifiable, Sendable, Equatable, Hashable {
    public var id: String
    public var displayName: String
    public var role: String
    public var model: String?
    public var status: DemoSessionStatus
    public var contextFill: Double?

    public init(
        id: String,
        displayName: String,
        role: String,
        model: String? = nil,
        status: DemoSessionStatus = .idle,
        contextFill: Double? = nil
    ) {
        self.id = id
        self.displayName = displayName
        self.role = role
        self.model = model
        self.status = status
        self.contextFill = contextFill.map { min(1, max(0, $0)) }
    }
}

public struct DemoMachine: Identifiable, Sendable, Equatable, Hashable {
    public var id: String
    public var displayName: String
    public var reachable: Bool
    public var platform: String?
    public var hostname: String?

    public init(
        id: String,
        displayName: String,
        reachable: Bool = true,
        platform: String? = nil,
        hostname: String? = nil
    ) {
        self.id = id
        self.displayName = displayName
        self.reachable = reachable
        self.platform = platform
        self.hostname = hostname
    }
}

public struct DemoApproval: Identifiable, Sendable, Equatable, Hashable {
    public var id: String
    public var sessionId: String
    public var summary: String
    public var detail: String
    public var createdAt: Date

    public init(
        id: String,
        sessionId: String,
        summary: String,
        detail: String,
        createdAt: Date = .now
    ) {
        self.id = id
        self.sessionId = sessionId
        self.summary = summary
        self.detail = detail
        self.createdAt = createdAt
    }
}

public struct DemoSuperAgentState: Sendable, Equatable, Hashable {
    public var channelId: String
    public var displayName: String
    public var contextFill: Double
    public var compactionSupported: Bool
    public var messages: [DemoChatMessage]

    public init(
        channelId: String,
        displayName: String,
        contextFill: Double,
        compactionSupported: Bool,
        messages: [DemoChatMessage]
    ) {
        self.channelId = channelId
        self.displayName = displayName
        self.contextFill = min(1, max(0, contextFill))
        self.compactionSupported = compactionSupported
        self.messages = messages
    }
}
