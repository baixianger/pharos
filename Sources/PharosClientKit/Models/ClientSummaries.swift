import Foundation

/// Activity status of an agent session.
public enum SessionActivityStatus: String, Sendable, Codable, Equatable {
    case idle = "idle"
    case working = "working"
    case needsHuman = "needs_human"
    case stopped = "stopped"
    case unknown = "unknown"
}

public struct ClientSessionInventoryIssue: Sendable, Codable, Equatable {
    public let host: String
    public let agent: String

    public init(host: String, agent: String) { self.host = host; self.agent = agent }
}

public struct HostSessionInventoryStatus: Sendable, Codable, Equatable {
    public let supportedAgents: [String]
    public let unavailableAgents: [String]

    public init(supportedAgents: [String], unavailableAgents: [String]) {
        self.supportedAgents = supportedAgents
        self.unavailableAgents = unavailableAgents
    }
}

/// Sessions and availability from the same Host inventory operation.
public struct HostSessionInventorySnapshot: Sendable, Codable, Equatable {
    public let sessions: [ClientSessionSummary]
    public let status: HostSessionInventoryStatus
    public init(sessions: [ClientSessionSummary], status: HostSessionInventoryStatus) {
        self.sessions = sessions; self.status = status
    }
}

/// Summary item representing an active 1:1 agent session in the Sessions tab.
public struct ClientSessionSummary: Sendable, Codable, Equatable, Identifiable {
    public var id: String { sessionId }
    public let sessionId: String
    public let machineId: String
    public let agentType: String
    public let workspacePath: String
    public let title: String
    public let status: SessionActivityStatus
    public let latestMessagePreview: String?
    public let updatedAt: Date
    public let avatarSeed: String
    public let rawVendorPayload: [String: JSONValue]?
    /// True when the last inventory refresh failed and this row is cached.
    public let inventoryStale: Bool?
    /// Actual remote transport used for this row; absent for local sessions.
    public let connectionRoute: String?
    /// Whether this session is archived in the P13 lifecycle store.
    public let archived: Bool
    /// ISO-8601 timestamp when the session was archived, if any.
    public let archivedAt: String?
    /// Origin of this session entry: `"live"`, `"discovered"`, or `"both"`.
    public let provenance: String?
    /// Native vendor session identifier discovered on the machine, if any.
    public let nativeId: String?
    /// Suggested resume CLI command for discovered historical sessions.
    public let resumeCommand: String?

    private enum CodingKeys: String, CodingKey {
        case sessionId
        case machineId
        case agentType
        case workspacePath
        case title
        case status
        case latestMessagePreview
        case updatedAt
        case avatarSeed
        case rawVendorPayload
        case inventoryStale
        case connectionRoute
        case archived
        case archivedAt
        case provenance
        case nativeId
        case resumeCommand
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        sessionId = try container.decode(String.self, forKey: .sessionId)
        machineId = try container.decode(String.self, forKey: .machineId)
        agentType = try container.decode(String.self, forKey: .agentType)
        workspacePath = try container.decode(String.self, forKey: .workspacePath)
        title = try container.decode(String.self, forKey: .title)
        status = try container.decode(SessionActivityStatus.self, forKey: .status)
        latestMessagePreview = try container.decodeIfPresent(String.self, forKey: .latestMessagePreview)
        updatedAt = try container.decode(Date.self, forKey: .updatedAt)
        avatarSeed = try container.decode(String.self, forKey: .avatarSeed)
        rawVendorPayload = try container.decodeIfPresent([String: JSONValue].self, forKey: .rawVendorPayload)
        inventoryStale = try container.decodeIfPresent(Bool.self, forKey: .inventoryStale)
        connectionRoute = try container.decodeIfPresent(String.self, forKey: .connectionRoute)
        archived = try container.decodeIfPresent(Bool.self, forKey: .archived) ?? false
        archivedAt = try container.decodeIfPresent(String.self, forKey: .archivedAt)
        provenance = try container.decodeIfPresent(String.self, forKey: .provenance)
        nativeId = try container.decodeIfPresent(String.self, forKey: .nativeId)
        resumeCommand = try container.decodeIfPresent(String.self, forKey: .resumeCommand)
    }

    public init(
        sessionId: String,
        machineId: String,
        agentType: String,
        workspacePath: String,
        title: String,
        status: SessionActivityStatus,
        latestMessagePreview: String? = nil,
        updatedAt: Date = Date(),
        avatarSeed: String,
        rawVendorPayload: [String: JSONValue]? = nil,
        inventoryStale: Bool? = nil,
        connectionRoute: String? = nil,
        archived: Bool = false,
        archivedAt: String? = nil,
        provenance: String? = nil,
        nativeId: String? = nil,
        resumeCommand: String? = nil
    ) {
        self.sessionId = sessionId
        self.machineId = machineId
        self.agentType = agentType
        self.workspacePath = workspacePath
        self.title = title
        self.status = status
        self.latestMessagePreview = latestMessagePreview
        self.updatedAt = updatedAt
        self.avatarSeed = avatarSeed
        self.rawVendorPayload = rawVendorPayload
        self.inventoryStale = inventoryStale
        self.connectionRoute = connectionRoute
        self.archived = archived
        self.archivedAt = archivedAt
        self.provenance = provenance
        self.nativeId = nativeId
        self.resumeCommand = resumeCommand
    }
}

/// Stable Channel identity and its main-stream summary.
public struct ClientChannelSummary: Sendable, Codable, Equatable, Identifiable {
    public var id: String { channelId }
    public let channelId: String
    public let title: String
    public let projectIds: [String]
    public let memberIds: [String]
    public let unreadCount: Int
    public let lastActivityAt: Date?
    public var conversation: ClientConversationRef { .channel(channelId: channelId) }
    public init(channelId: String, title: String, projectIds: [String] = [], memberIds: [String] = [], unreadCount: Int = 0, lastActivityAt: Date? = nil) {
        self.channelId = channelId; self.title = title; self.projectIds = projectIds; self.memberIds = memberIds
        self.unreadCount = unreadCount; self.lastActivityAt = lastActivityAt
    }
    private enum CodingKeys: String, CodingKey { case channelId, title, projectIds, memberIds, unreadCount, lastActivityAt }
    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        channelId = try fields.decode(String.self, forKey: .channelId); title = try fields.decode(String.self, forKey: .title)
        projectIds = try fields.decode([String].self, forKey: .projectIds); memberIds = try fields.decode([String].self, forKey: .memberIds)
        unreadCount = try fields.decode(Int.self, forKey: .unreadCount)
        lastActivityAt = try fields.decodeIfPresent(String.self, forKey: .lastActivityAt).map { try ChatWireDate.parse($0, codingPath: fields.codingPath + [CodingKeys.lastActivityAt]) }
    }
    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(channelId, forKey: .channelId); try fields.encode(title, forKey: .title)
        try fields.encode(projectIds, forKey: .projectIds); try fields.encode(memberIds, forKey: .memberIds); try fields.encode(unreadCount, forKey: .unreadCount)
        try fields.encodeIfPresent(lastActivityAt.map(ChatWireDate.string), forKey: .lastActivityAt)
    }
}

public enum ClientThreadStatus: String, Sendable, Codable { case open, archived }

/// A true child, with an immutable parent and independent stream/assignment.
public struct ClientThreadSummary: Sendable, Codable, Equatable, Identifiable {
    public var id: String { threadId }
    public let threadId: String
    public let channelId: String
    public let title: String
    public let rootMessageId: String?
    public let projectIds: [String]
    public let participantIds: [String]
    public let defaultAssigneeMemberId: String?
    public let status: ClientThreadStatus
    public let unreadCount: Int
    public let lastActivityAt: Date?
    public var conversation: ClientConversationRef { .thread(channelId: channelId, threadId: threadId) }
    public init(threadId: String, channelId: String, title: String, rootMessageId: String? = nil, projectIds: [String] = [], participantIds: [String] = [], defaultAssigneeMemberId: String? = nil, status: ClientThreadStatus = .open, unreadCount: Int = 0, lastActivityAt: Date? = nil) {
        self.threadId = threadId; self.channelId = channelId; self.title = title; self.rootMessageId = rootMessageId
        self.projectIds = projectIds; self.participantIds = participantIds; self.defaultAssigneeMemberId = defaultAssigneeMemberId
        self.status = status; self.unreadCount = unreadCount; self.lastActivityAt = lastActivityAt
    }
    private enum CodingKeys: String, CodingKey { case threadId, channelId, title, rootMessageId, projectIds, participantIds, defaultAssigneeMemberId, status, unreadCount, lastActivityAt }
    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        threadId = try fields.decode(String.self, forKey: .threadId); channelId = try fields.decode(String.self, forKey: .channelId); title = try fields.decode(String.self, forKey: .title)
        rootMessageId = try fields.decodeIfPresent(String.self, forKey: .rootMessageId)
        projectIds = try fields.decode([String].self, forKey: .projectIds); participantIds = try fields.decode([String].self, forKey: .participantIds)
        defaultAssigneeMemberId = try fields.decodeIfPresent(String.self, forKey: .defaultAssigneeMemberId)
        status = try fields.decode(ClientThreadStatus.self, forKey: .status); unreadCount = try fields.decode(Int.self, forKey: .unreadCount)
        lastActivityAt = try fields.decodeIfPresent(String.self, forKey: .lastActivityAt).map { try ChatWireDate.parse($0, codingPath: fields.codingPath + [CodingKeys.lastActivityAt]) }
    }
    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(threadId, forKey: .threadId); try fields.encode(channelId, forKey: .channelId); try fields.encode(title, forKey: .title)
        try fields.encodeIfPresent(rootMessageId, forKey: .rootMessageId); try fields.encode(projectIds, forKey: .projectIds); try fields.encode(participantIds, forKey: .participantIds)
        try fields.encodeIfPresent(defaultAssigneeMemberId, forKey: .defaultAssigneeMemberId); try fields.encode(status, forKey: .status); try fields.encode(unreadCount, forKey: .unreadCount)
        try fields.encodeIfPresent(lastActivityAt.map(ChatWireDate.string), forKey: .lastActivityAt)
    }
}

/// Summary item representing a registered workspace repository in the Projects tab.
public struct ClientProjectSummary: Sendable, Codable, Equatable, Identifiable {
    public var id: String { projectId }
    public let projectId: String
    public let projectPath: String
    public let name: String
    public let trackedDevices: [String]
    public let activeSessionsCount: Int
    /// nil means the session inventory has not been loaded yet.
    public let relatedSessionIds: [String]?
    /// Hosts whose checkout mappings could not be read; their project membership is unknown.
    public let checkoutUnavailableHosts: [String]?
    public let locations: [ClientProjectLocation]
    public let repositoryUrl: String?

    public init(
        projectPath: String,
        name: String,
        trackedDevices: [String] = [],
        activeSessionsCount: Int = 0,
        projectId: String,
        relatedSessionIds: [String]? = nil,
        checkoutUnavailableHosts: [String]? = nil,
        locations: [ClientProjectLocation] = [],
        repositoryUrl: String? = nil
    ) {
        self.projectPath = projectPath
        self.name = name
        self.trackedDevices = trackedDevices
        self.activeSessionsCount = activeSessionsCount
        self.projectId = projectId
        self.relatedSessionIds = relatedSessionIds
        self.checkoutUnavailableHosts = checkoutUnavailableHosts
        self.locations = locations; self.repositoryUrl = repositoryUrl
    }
    private enum CodingKeys: String, CodingKey { case projectId, projectPath, name, trackedDevices, activeSessionsCount, relatedSessionIds, checkoutUnavailableHosts, locations, repositoryUrl }
    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        projectId = try fields.decode(String.self, forKey: .projectId)
        guard !projectId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw DecodingError.dataCorruptedError(forKey: .projectId, in: fields, debugDescription: "A registered Project requires its stable projectId")
        }
        projectPath = try fields.decode(String.self, forKey: .projectPath); name = try fields.decode(String.self, forKey: .name)
        trackedDevices = try fields.decode([String].self, forKey: .trackedDevices); activeSessionsCount = try fields.decode(Int.self, forKey: .activeSessionsCount)
        relatedSessionIds = try fields.decodeIfPresent([String].self, forKey: .relatedSessionIds)
        checkoutUnavailableHosts = try fields.decodeIfPresent([String].self, forKey: .checkoutUnavailableHosts)
        locations = try fields.decodeIfPresent([ClientProjectLocation].self, forKey: .locations) ?? []
        repositoryUrl = try fields.decodeIfPresent(String.self, forKey: .repositoryUrl)
    }
    /// No bare-path fallback: an absent or ambiguous owner mapping stays unknown.
    public func location(on hostId: String) -> ClientProjectLocation? {
        let matching = locations.filter { $0.hostId == hostId }
        return matching.count == 1 ? matching[0] : nil
    }

}

/// Detailed operational attributes for a roster member.
public struct ClientMemberDetail: Sendable, Codable, Equatable, Identifiable {
    public var id: String { memberId }
    public let memberId: String
    public let name: String
    public let agent: String
    public let machine: String
    public let model: String
    public let mode: String
    public let status: String
    public let tmuxSession: String?
    public let avatarSeed: String
    /// Persisted display name from `GET /api/v1/members/{id}` / thread members.
    public let displayName: String?
    /// Avatar shape token (e.g. `"cloud"`); nil when never configured.
    public let avatarShape: String?
    /// Avatar colour token (e.g. `"blue"`); nil when never configured.
    public let avatarColor: String?
    /// Bound session id, only known for Thread members (nil for plain member settings).
    public let sessionId: String?

    public init(
        name: String,
        agent: String,
        machine: String,
        model: String,
        mode: String,
        status: String,
        tmuxSession: String? = nil,
        avatarSeed: String,
        displayName: String? = nil,
        avatarShape: String? = nil,
        avatarColor: String? = nil,
        sessionId: String? = nil,
        memberId: String? = nil
    ) {
        self.name = name
        self.memberId = memberId ?? name
        self.agent = agent
        self.machine = machine
        self.model = model
        self.mode = mode
        self.status = status
        self.tmuxSession = tmuxSession
        self.avatarSeed = avatarSeed
        self.displayName = displayName
        self.avatarShape = avatarShape
        self.avatarColor = avatarColor
        self.sessionId = sessionId
    }
}

/// Persistent identity and avatar customization attributes.
public struct ClientAvatarInfo: Sendable, Codable, Equatable {
    public let seed: String
    public let colorHex: String?
    public let customImageUri: String?
    /// Avatar shape NAME accepted by `PATCH /api/v1/members/{id}` (e.g. `"cloud"`).
    public let shape: String?
    /// Avatar colour NAME accepted by `PATCH /api/v1/members/{id}` (e.g. `"blue"`).
    public let color: String?

    public init(
        seed: String,
        colorHex: String? = nil,
        customImageUri: String? = nil,
        shape: String? = nil,
        color: String? = nil
    ) {
        self.seed = seed
        self.colorHex = colorHex
        self.customImageUri = customImageUri
        self.shape = shape
        self.color = color
    }
}

/// One uploaded session attachment (`POST/GET /api/v1/sessions/{id}/attachments`).
public struct ClientAttachment: Sendable, Codable, Equatable, Identifiable {
    public var id: String { attachmentId }
    public let attachmentId: String
    public let sessionId: String
    public let filename: String
    public let contentType: String
    public let sizeBytes: Int
    public let sha256: String
    public let createdAt: Date

    public init(
        attachmentId: String,
        sessionId: String,
        filename: String,
        contentType: String,
        sizeBytes: Int,
        sha256: String,
        createdAt: Date
    ) {
        self.attachmentId = attachmentId
        self.sessionId = sessionId
        self.filename = filename
        self.contentType = contentType
        self.sizeBytes = sizeBytes
        self.sha256 = sha256
        self.createdAt = createdAt
    }
}

/// Registration metadata only; it neither mounts nor grants execution on a host.
public struct ClientProjectLocation: Sendable, Codable, Equatable {
    public let hostId: String
    public let path: String
    public init(hostId: String, path: String) { self.hostId = hostId; self.path = path }
}
