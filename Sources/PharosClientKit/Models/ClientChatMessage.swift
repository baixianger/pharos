import Foundation

/// An exact conversation destination. Display titles never participate in identity.
public enum ClientConversationRef: Sendable, Hashable, Codable {
    case channel(channelId: String)
    case thread(channelId: String, threadId: String)

    public var channelId: String {
        switch self { case .channel(let id), .thread(let id, _): id }
    }
    public var threadId: String? {
        switch self { case .channel: nil; case .thread(_, let id): id }
    }
    public var kind: String { threadId == nil ? "channel" : "thread" }

    /// Matches the Web client's JSON tuple key, including literal slashes.
    public var selectionKey: String {
        let components = threadId.map { ["thread", channelId, $0] } ?? ["channel", channelId]
        // A JSON array containing Swift Strings is always representable.
        let data = try! JSONSerialization.data(withJSONObject: components, options: [.withoutEscapingSlashes])
        return String(decoding: data, as: UTF8.self)
    }

    public func validate() throws {
        guard !channelId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              threadId.map({ !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) ?? true else {
            throw PharosClientError.operationFailed("A conversation requires its exact parent and child IDs")
        }
    }

    private struct Key: CodingKey {
        let stringValue: String
        var intValue: Int? { nil }
        init(stringValue: String) { self.stringValue = stringValue }
        init?(intValue: Int) { return nil }
        static let kind = Key(stringValue: "kind")
        static let channelId = Key(stringValue: "channelId")
        static let threadId = Key(stringValue: "threadId")
    }
    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: Key.self)
        let kind = try fields.decode(String.self, forKey: .kind)
        let expected: Set<String> = kind == "channel" ? ["kind", "channelId"] : kind == "thread" ? ["kind", "channelId", "threadId"] : []
        guard !expected.isEmpty, Set(fields.allKeys.map(\.stringValue)) == expected else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Conversation kind and parent/child fields must match exactly"))
        }
        let parent = try fields.decode(String.self, forKey: .channelId)
        self = kind == "channel" ? .channel(channelId: parent) : .thread(channelId: parent, threadId: try fields.decode(String.self, forKey: .threadId))
        do { try validate() }
        catch { throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Conversation IDs cannot be empty")) }
    }
    public func encode(to encoder: Encoder) throws {
        try validate()
        var fields = encoder.container(keyedBy: Key.self)
        try fields.encode(kind, forKey: .kind)
        try fields.encode(channelId, forKey: .channelId)
        if let threadId { try fields.encode(threadId, forKey: .threadId) }
    }
}

/// Shared plain-message DTO for Channel main streams and true child Threads.
public struct ClientChatMessage: Sendable, Codable, Equatable, Identifiable {
    public let id: String
    public let conversation: ClientConversationRef
    public let senderId: String
    public let senderName: String
    public let senderAvatarSeed: String?
    public let text: String
    public let timestamp: Date
    public let receipt: DeliveryReceiptState
    public let targetMemberIds: [String]
    public let replyTo: ClientChatReply?

    public init(id: String, conversation: ClientConversationRef, senderId: String, senderName: String,
                senderAvatarSeed: String? = nil, text: String, timestamp: Date = Date(),
                receipt: DeliveryReceiptState = .stored, targetMemberIds: [String] = [], replyTo: ClientChatReply? = nil) {
        self.id = id; self.conversation = conversation; self.senderId = senderId; self.senderName = senderName
        self.senderAvatarSeed = senderAvatarSeed; self.text = text; self.timestamp = timestamp
        self.receipt = receipt; self.targetMemberIds = targetMemberIds; self.replyTo = replyTo
    }
    private enum CodingKeys: String, CodingKey {
        case id, conversation, senderId, senderName, senderAvatarSeed, text, timestamp, receipt, targetMemberIds, replyTo
    }
    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        id = try fields.decode(String.self, forKey: .id)
        conversation = try fields.decode(ClientConversationRef.self, forKey: .conversation)
        senderId = try fields.decode(String.self, forKey: .senderId)
        senderName = try fields.decode(String.self, forKey: .senderName)
        senderAvatarSeed = try fields.decodeIfPresent(String.self, forKey: .senderAvatarSeed)
        text = try fields.decode(String.self, forKey: .text)
        let rawDate = try fields.decode(String.self, forKey: .timestamp)
        timestamp = try ChatWireDate.parse(rawDate, codingPath: fields.codingPath + [CodingKeys.timestamp])
        receipt = try fields.decode(DeliveryReceiptState.self, forKey: .receipt)
        targetMemberIds = try fields.decode([String].self, forKey: .targetMemberIds)
        replyTo = try fields.decodeIfPresent(ClientChatReply.self, forKey: .replyTo)
    }
    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(id, forKey: .id); try fields.encode(conversation, forKey: .conversation)
        try fields.encode(senderId, forKey: .senderId); try fields.encode(senderName, forKey: .senderName)
        try fields.encodeIfPresent(senderAvatarSeed, forKey: .senderAvatarSeed)
        try fields.encode(text, forKey: .text); try fields.encode(ChatWireDate.string(timestamp), forKey: .timestamp)
        try fields.encode(receipt, forKey: .receipt); try fields.encode(targetMemberIds, forKey: .targetMemberIds)
        try fields.encodeIfPresent(replyTo, forKey: .replyTo)
    }
}

public struct ClientChatReply: Sendable, Codable, Equatable {
    public let messageId: String
    public let senderName: String
    public let preview: String
    public init(messageId: String, senderName: String, preview: String) {
        self.messageId = messageId; self.senderName = senderName; self.preview = preview
    }
}

enum ChatWireDate {
    static func parse(_ raw: String, codingPath: [CodingKey]) throws -> Date {
        let fractional = ISO8601DateFormatter()
        fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let date = fractional.date(from: raw) { return date }
        let basic = ISO8601DateFormatter()
        basic.formatOptions = [.withInternetDateTime]
        guard let date = basic.date(from: raw) else {
            throw DecodingError.dataCorrupted(.init(codingPath: codingPath, debugDescription: "Chat dates must be RFC3339"))
        }
        return date
    }
    static func string(_ date: Date) -> String {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return formatter.string(from: date)
    }
}
