import Foundation

#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// HTTP/WS implementation of `PharosClientService` against the S4 Rust API
/// (`pharos-api` CONTRACTS_VERSION 0.2.0, base URL `http://127.0.0.1:<port>/`).
///
/// Foundation-only — no MeshCore / Runtime imports (ArchitectureBoundary).
public actor HttpPharosClientService: PharosClientService, BackendHealthReporting {
    public nonisolated let configuration: PharosAPIConfiguration
    private let session: URLSession
    private let decoder: JSONDecoder
    private let encoder: JSONEncoder

    /// Highest decoded attachment size accepted by the backend (10 MiB).
    static let maxAttachmentBytes = 10 * 1024 * 1024
    /// Extension -> content type allowlist, identical to `webui/transport.js`.
    static let attachmentContentTypes: [String: String] = [
        "txt": "text/plain",
        "md": "text/markdown",
        "markdown": "text/markdown",
        "csv": "text/csv",
        "json": "application/json",
        "png": "image/png",
        "jpg": "image/jpeg",
        "jpeg": "image/jpeg",
        "pdf": "application/pdf",
    ]

    private var eventContinuations: [UUID: AsyncStream<PharosClientEvent>.Continuation] = [:]
    private var webSocketTask: URLSessionWebSocketTask?
    private var webSocketPump: Task<Void, Never>?

    public init(
        configuration: PharosAPIConfiguration = .resolve(),
        session: URLSession = .shared
    ) {
        self.configuration = configuration
        self.session = session
        self.decoder = JSONDecoder()
        self.encoder = JSONEncoder()
    }

    deinit {
        webSocketPump?.cancel()
        webSocketTask?.cancel(with: .goingAway, reason: nil)
    }

    // MARK: - PharosClientService

    public func fetchChannels() async throws -> [ClientChannelSummary] {
        struct Response: Decodable { let channels: [ClientChannelSummary] }
        let response: Response = try await getJSON(path: "api/v1/channels")
        return response.channels
    }

    public func fetchChannelRepositories(channelId: String) async throws -> [ClientChannelRepository] {
        let repos: [ClientChannelRepository] = try await getJSON(path: chatPath(.channel(channelId: channelId)) + "/github-repos")
        guard repos.allSatisfy({ $0.channelId == channelId }) else { throw wrongChatScope() }
        return repos
    }

    public func bindChannelRepository(channelId: String, githubHost: String, repoId: String, fullName: String, allowedEvents: [String]) async throws -> ClientChannelRepository {
        struct Body: Encodable { let githubHost: String; let repoId: String; let fullName: String; let allowedEvents: [String] }
        let repo: ClientChannelRepository = try await postJSON(path: chatPath(.channel(channelId: channelId)) + "/github-repos", body: Body(githubHost: githubHost, repoId: repoId, fullName: fullName, allowedEvents: allowedEvents))
        guard repo.channelId == channelId, repo.githubHost == githubHost, repo.repoId == repoId else { throw wrongChatScope() }
        return repo
    }

    public func unbindChannelRepository(channelId: String, githubHost: String, repoId: String) async throws {
        struct Response: Decodable { let removed: Bool }
        let response: Response = try await deleteJSON(path: chatPath(.channel(channelId: channelId)) + "/github-repos/" + Self.encodeChatSegment(githubHost) + "/" + Self.encodeChatSegment(repoId))
        guard response.removed else { throw PharosClientError.operationFailed("Repository subscription was not removed") }
    }

    public func reconcileChatDelivery(conversation: ClientConversationRef, messageId: String, memberId: String, state: String, error: String?) async throws {
        struct Body: Encodable { let state: String; let error: String? }
        struct Response: Decodable { let changed: Bool }
        let response: Response = try await postJSON(path: chatPath(conversation) + "/deliveries/" + Self.encodeChatSegment(messageId) + "/" + chatMemberSegment(memberId) + "/reconcile", body: Body(state: state, error: error))
        guard response.changed else { throw PharosClientError.operationFailed("Delivery was not reconciled") }
    }

    public func fetchChannel(channelId: String) async throws -> ClientChannelSummary {
        let scope = ClientConversationRef.channel(channelId: channelId)
        let channel: ClientChannelSummary = try await getJSON(path: chatPath(scope))
        try requireScope(channel.conversation, scope)
        return channel
    }

    public func createChannel(title: String, projectIds: [String], memberIds: [String], idempotencyKey: String) async throws -> ClientChannelSummary {
        struct Body: Encodable { let title: String; let projectIds: [String]; let memberIds: [String]; let idempotencyKey: String }
        try requireChatKey(idempotencyKey)
        return try await postJSON(path: "api/v1/channels", body: Body(title: title, projectIds: projectIds, memberIds: memberIds, idempotencyKey: idempotencyKey))
    }

    public func updateChannel(channelId: String, title: String?, projectIds: [String]?) async throws -> ClientChannelSummary {
        struct Body: Encodable { let title: String?; let projectIds: [String]? }
        let scope = ClientConversationRef.channel(channelId: channelId)
        let channel: ClientChannelSummary = try await patchJSON(path: chatPath(scope), body: Body(title: title, projectIds: projectIds))
        try requireScope(channel.conversation, scope)
        return channel
    }

    public func fetchThreads(channelId: String) async throws -> [ClientThreadSummary] {
        struct Response: Decodable { let threads: [ClientThreadSummary] }
        let response: Response = try await getJSON(path: chatPath(.channel(channelId: channelId)) + "/threads")
        guard response.threads.allSatisfy({ $0.channelId == channelId }) else { throw wrongChatScope() }
        return response.threads
    }

    public func fetchThread(conversation: ClientConversationRef) async throws -> ClientThreadSummary {
        try requireChild(conversation)
        let thread: ClientThreadSummary = try await getJSON(path: chatPath(conversation))
        try requireScope(thread.conversation, conversation)
        return thread
    }

    public func createThread(channelId: String, title: String, rootMessageId: String?, projectIds: [String], idempotencyKey: String) async throws -> ClientThreadSummary {
        struct Body: Encodable { let title: String; let rootMessageId: String?; let projectIds: [String]; let idempotencyKey: String }
        try requireChatKey(idempotencyKey)
        let thread: ClientThreadSummary = try await postJSON(path: chatPath(.channel(channelId: channelId)) + "/threads", body: Body(title: title, rootMessageId: rootMessageId, projectIds: projectIds, idempotencyKey: idempotencyKey))
        guard thread.channelId == channelId else { throw wrongChatScope() }
        return thread
    }

    public func updateThread(conversation: ClientConversationRef, title: String?, projectIds: [String]?, status: ClientThreadStatus?) async throws -> ClientThreadSummary {
        struct Body: Encodable { let title: String?; let projectIds: [String]?; let status: ClientThreadStatus? }
        try requireChild(conversation)
        let thread: ClientThreadSummary = try await patchJSON(path: chatPath(conversation), body: Body(title: title, projectIds: projectIds, status: status))
        try requireScope(thread.conversation, conversation)
        return thread
    }

    public func assignThread(conversation: ClientConversationRef, memberId: String?) async throws -> ClientThreadSummary {
        try requireChild(conversation)
        // Explicit null clears assignment; omission would leave it unchanged.
        let body: [String: JSONValue] = ["defaultAssigneeMemberId": memberId.map(JSONValue.string) ?? .null]
        let thread: ClientThreadSummary = try await patchJSON(path: chatPath(conversation), body: body)
        try requireScope(thread.conversation, conversation)
        return thread
    }

    public func fetchChatMessages(conversation: ClientConversationRef, since: String? = nil, limit: Int? = nil) async throws -> [ClientChatMessage] {
        struct Response: Decodable { let messages: [ClientChatMessage] }
        var query: [String] = []
        if let since { query.append("since=" + Self.encodeQueryValue(since)) }
        if let limit { query.append("limit=\(limit)") }
        let suffix = query.isEmpty ? "" : "?" + query.joined(separator: "&")
        let response: Response = try await getJSON(path: chatPath(conversation) + "/messages" + suffix)
        guard response.messages.allSatisfy({ $0.conversation == conversation }) else { throw wrongChatScope() }
        return response.messages
    }

    public func sendChatMessage(conversation: ClientConversationRef, text: String, targetMemberIds: [String], replyToMessageId: String? = nil, idempotencyKey: String) async throws -> ClientChatMessage {
        struct Body: Encodable { let text: String; let targetMemberIds: [String]; let replyToMessageId: String?; let idempotencyKey: String }
        try requireChatKey(idempotencyKey)
        let message: ClientChatMessage = try await postJSON(path: chatPath(conversation) + "/messages", body: Body(text: text, targetMemberIds: targetMemberIds, replyToMessageId: replyToMessageId, idempotencyKey: idempotencyKey))
        try requireScope(message.conversation, conversation)
        return message
    }

    public func fetchChatMembers(conversation: ClientConversationRef) async throws -> [ClientMemberDetail] {
        struct Response: Decodable { let conversation: ClientConversationRef; let members: [APIChatMember] }
        let response: Response = try await getJSON(path: chatPath(conversation) + "/members")
        try requireScope(response.conversation, conversation)
        return response.members.map { $0.asClient() }
    }

    public func fetchChatBindings(conversation: ClientConversationRef) async throws -> [ClientChatBinding] {
        struct Response: Decodable { let conversation: ClientConversationRef; let bindings: [ClientChatBinding] }
        let response: Response = try await getJSON(path: chatPath(conversation) + "/bindings")
        try requireScope(response.conversation, conversation)
        for binding in response.bindings { try requireScope(binding.conversation, conversation) }
        return response.bindings
    }

    public func bindChatSession(conversation: ClientConversationRef, memberId: String, sessionId: String) async throws -> ClientChatBinding {
        struct Body: Encodable { let sessionId: String }
        guard !sessionId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw PharosClientError.operationFailed("Choose a Session before binding") }
        let binding: ClientChatBinding = try await putJSON(path: chatPath(conversation) + "/bindings/" + chatMemberSegment(memberId), body: Body(sessionId: sessionId))
        try requireScope(binding.conversation, conversation)
        guard binding.memberId == memberId, binding.sessionId == sessionId else { throw PharosClientError.operationFailed("Binding response changed the selected member or Session") }
        return binding
    }

    public func unbindChatSession(conversation: ClientConversationRef, memberId: String) async throws {
        struct Response: Decodable { let removed: Bool }
        let response: Response = try await deleteJSON(path: chatPath(conversation) + "/bindings/" + chatMemberSegment(memberId))
        guard response.removed else { throw PharosClientError.operationFailed("Binding was not removed") }
    }

    public func acknowledgeChatRead(conversation: ClientConversationRef, upToMessageId: String?) async throws -> ClientChatReadResult {
        struct Body: Encodable { let upToMessageId: String? }
        let result: ClientChatReadResult = try await postJSON(path: chatPath(conversation) + "/members/human/ack", body: Body(upToMessageId: upToMessageId))
        try requireScope(result.conversation, conversation)
        guard result.memberId == "human" else { throw PharosClientError.operationFailed("Read receipt belongs to another member") }
        return result
    }

    public func fetchChatSuperAgent(conversation: ClientConversationRef) async throws -> ClientChatSuperAgent {
        let config: ClientChatSuperAgent = try await getJSON(path: chatPath(conversation) + "/superagent")
        try requireScope(config.conversation, conversation)
        return config
    }

    public func setChatSuperAgent(conversation: ClientConversationRef, mode: String, memberId: String?) async throws -> ClientChatSuperAgent {
        struct Body: Encodable { let mode: String; let memberId: String? }
        guard ["none", "builtin", "grokbot"].contains(mode), (mode == "none") == (memberId == nil) else {
            throw PharosClientError.operationFailed("Select an explicitly bound Agent, or none")
        }
        let config: ClientChatSuperAgent = try await putJSON(path: chatPath(conversation) + "/superagent", body: Body(mode: mode, memberId: memberId))
        try requireScope(config.conversation, conversation)
        guard config.mode == mode, config.memberId == memberId else { throw PharosClientError.operationFailed("SuperAgent response changed the selection") }
        return config
    }

    public func dispatchChatSuperAgent(conversation: ClientConversationRef, objective: String, maxAutomaticDeliveries: Int, tasks: [String], idempotencyKey: String) async throws -> ClientChatDispatchResult {
        struct Body: Encodable { let objective: String; let maxAutomaticDeliveries: Int; let tasks: [String]; let idempotencyKey: String }
        try requireChatKey(idempotencyKey)
        let result: ClientChatDispatchResult = try await postJSON(path: chatPath(conversation) + "/superagent/dispatch", body: Body(objective: objective, maxAutomaticDeliveries: maxAutomaticDeliveries, tasks: tasks, idempotencyKey: idempotencyKey))
        try requireScope(result.conversation, conversation)
        try requireScope(result.message.conversation, conversation)
        guard result.messageId == result.message.id else { throw PharosClientError.operationFailed("Objective admission refers to another message") }
        return result
    }

    public func fetchChatJoinPrompt(conversation: ClientConversationRef, memberId: String) async throws -> ClientChatJoinPrompt {
        let result: ClientChatJoinPrompt = try await getJSON(path: chatPath(conversation) + "/join-prompt?memberId=" + Self.encodeQueryValue(memberId))
        try requireScope(result.conversation, conversation)
        guard result.memberId == memberId else { throw PharosClientError.operationFailed("Join prompt belongs to another member") }
        return result
    }

    private func chatPath(_ conversation: ClientConversationRef) throws -> String {
        try conversation.validate()
        let parent = "api/v1/channels/" + Self.encodeChatSegment(conversation.channelId)
        return conversation.threadId.map { parent + "/threads/" + Self.encodeChatSegment($0) } ?? parent
    }
    private static func encodeChatSegment(_ value: String) -> String {
        let unreserved = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")
        return value.addingPercentEncoding(withAllowedCharacters: unreserved)!
    }
    private func chatMemberSegment(_ value: String) throws -> String {
        guard !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw PharosClientError.operationFailed("A member ID is required") }
        return Self.encodeChatSegment(value)
    }
    private func requireChild(_ conversation: ClientConversationRef) throws {
        try conversation.validate()
        guard conversation.threadId != nil else { throw PharosClientError.operationFailed("This operation requires a child Thread and its parent Channel") }
    }
    private func requireChatKey(_ value: String) throws {
        guard !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw PharosClientError.operationFailed("A stable idempotency key is required") }
    }
    private func wrongChatScope() -> PharosClientError { .operationFailed("Backend response belongs to another conversation") }
    private func requireScope(_ actual: ClientConversationRef, _ expected: ClientConversationRef) throws {
        guard actual == expected else { throw wrongChatScope() }
    }

    public func fetchSessions() async throws -> [ClientSessionSummary] {
        let wire: [APISessionSummary] = try await getJSON(path: "api/v1/sessions")
        return wire.map { $0.asClient() }
    }

    public func fetchProjects() async throws -> [ClientProjectSummary] {
        try await getJSON(path: "api/v1/projects")
    }

    public func fetchHosts() async throws -> [ClientHostDescriptor] {
        let wire: APIHostsResponse = try await getJSON(path: "api/v1/hosts")
        return wire.hosts.map { $0.asClient() }
    }

    public func fetchHostAgents(hostId: String) async throws -> [ClientAgentPresence] {
        struct Response: Decodable { let agents: [APIAgentPresence] }
        let wire: Response = try await getJSON(path: "api/v1/hosts/\(Self.encodePathComponent(hostId))/agents")
        return wire.agents.map { $0.asClient() }
    }

    public func fetchAgentInstances() async throws -> [JSONValue] {
        struct Response: Decodable { let instances: [JSONValue] }
        let wire: Response = try await getJSON(path: "api/v1/agent-instances")
        return wire.instances
    }

    public func fetchHostDirectory(hostId: String, path: String?) async throws -> JSONValue {
        let query = path.map { "?path=\(Self.encodeQueryValue($0))" } ?? ""
        return try await getJSON(path: "api/v1/hosts/\(Self.encodePathComponent(hostId))/fs\(query)")
    }

    public func createHostDirectory(hostId: String, parentPath: String, name: String) async throws -> String {
        struct Body: Encodable { let parentPath: String; let name: String }
        struct Response: Decodable {
            struct Entry: Decodable { let path: String }
            let entry: Entry
        }
        let wire: Response = try await postJSON(path: "api/v1/hosts/\(Self.encodePathComponent(hostId))/fs/mkdir", body: Body(parentPath: parentPath, name: name))
        return wire.entry.path
    }

    public func fetchHostWorktrees(hostId: String, repoPath: String) async throws -> [JSONValue] {
        struct Response: Decodable { let worktrees: [JSONValue] }
        let wire: Response = try await getJSON(path: "api/v1/hosts/\(Self.encodePathComponent(hostId))/worktrees?repoPath=\(Self.encodeQueryValue(repoPath))")
        return wire.worktrees
    }

    public func createSession(hostId: String, provider: String, providerInstanceId: String? = nil, target: JSONValue, permissionPreset: String = "safe", model: String? = nil) async throws -> ClientSessionSummary {
        struct Body: Encodable {
            let hostId: String
            let provider: String
            let providerInstanceId: String?
            let target: JSONValue
            let permissionPreset: String
            let model: String?
        }
        let wire: APISessionSummary = try await postJSON(path: "api/v1/sessions", body: Body(hostId: hostId, provider: provider, providerInstanceId: providerInstanceId, target: target, permissionPreset: permissionPreset, model: model))
        return wire.asClient()
    }

    public func fetchMachineUsage(machineId: String) async throws -> ClientMachineUsageSnapshot {
        try await fetchMachineUsage(machineId: machineId, refresh: false)
    }

    public func fetchMachineUsage(machineId: String, refresh: Bool) async throws -> ClientMachineUsageSnapshot {
        let encoded = Self.encodePathComponent(machineId)
        let suffix = refresh ? "?refresh=1" : ""
        let wire: APIMachineUsageSnapshot = try await getJSON(path: "api/v1/machines/\(encoded)/usage\(suffix)")
        return wire.asClient()
    }

    public func fetchMachineSessions(machineId: String) async throws -> ClientMachineSessionsSnapshot {
        let encoded = Self.encodePathComponent(machineId)
        let wire: APIMachineSessionsResponse = try await getJSON(path: "api/v1/machines/\(encoded)/sessions")
        return wire.asClient()
    }

    public func fetchSessionHistory(sessionId: String) async throws -> [CanonicalTurn] {
        let encoded = Self.encodePathComponent(sessionId)
        let wire: [APICanonicalTurn] = try await getJSON(path: "api/v1/sessions/\(encoded)/history")
        return wire.map { $0.asClient() }
    }

    public func fetchSessionProgress(sessionId: String) async throws -> CanonicalSessionProgress? {
        try await getJSON(path: "api/v1/sessions/\(Self.encodePathComponent(sessionId))/progress")
    }

    public func fetchSessionConfiguration(sessionId: String) async throws -> ClientSessionConfiguration? {
        let wire: APISessionConfig = try await getJSON(
            path: "api/v1/sessions/\(Self.encodePathComponent(sessionId))/config"
        )
        return wire.asClient()
    }

    public func setSessionConfiguration(
        sessionId: String,
        configId: String,
        value: String
    ) async throws -> ClientSessionConfiguration {
        guard configId == "model" || configId == "mode" else {
            throw PharosClientError.operationFailed(
                "Unsupported Session configuration field: \(configId)"
            )
        }
        guard !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw PharosClientError.operationFailed("Choose a \(configId) value first")
        }
        // The server owns value validation (400 invalidRequest) and honest
        // 502 unsupportedField pass-through; the field is never reported saved.
        let wire: APISessionConfig = try await patchJSON(
            path: "api/v1/sessions/\(Self.encodePathComponent(sessionId))/config",
            body: [configId: value]
        )
        return wire.asClient()
    }

    public func supportsSessionTextAttachments(sessionId: String) async -> Bool {
        do {
            let wire: APISessionConfig = try await getJSON(
                path: "api/v1/sessions/\(Self.encodePathComponent(sessionId))/config"
            )
            return wire.capabilities.attachments
        } catch {
            return false
        }
    }

    public func sendSessionMessage(sessionId: String, text: String, files: [SessionFileUpload], requestId: String) async throws -> CanonicalTurn {
        if files.isEmpty {
            let wire: APICanonicalTurn = try await postJSON(
                path: "api/v1/sessions/\(Self.encodePathComponent(sessionId))/messages",
                body: ["text": text, "requestId": requestId]
            )
            let turn = wire.asClient()
            if turn.status == .inProgress { broadcast(.turnStarted(turn)) }
            else { broadcast(.turnCompleted(turn)) }
            return turn
        }
        let encoded = Self.encodePathComponent(sessionId)
        // Capability first: never upload orphans the adapter cannot consume.
        let config: APISessionConfig = try await getJSON(path: "api/v1/sessions/\(encoded)/config")
        guard config.capabilities.attachments else {
            throw PharosClientError.operationFailed(
                "Attachments are unavailable for this Session: the adapter does not advertise attachment support"
            )
        }
        var attachmentIds: [String] = []
        for file in files {
            let contentType = try Self.attachmentContentType(forFilename: file.name)
            guard !file.data.isEmpty else {
                throw PharosClientError.operationFailed(
                    "Attachment \(file.name) is empty; the backend accepts 1 byte to \(Self.maxAttachmentBytes) bytes"
                )
            }
            guard file.data.count <= Self.maxAttachmentBytes else {
                throw PharosClientError.operationFailed(
                    "Attachment \(file.name) is \(file.data.count) bytes; the backend accepts at most \(Self.maxAttachmentBytes) bytes"
                )
            }
            let uploaded: APIAttachment = try await postJSON(
                path: "api/v1/sessions/\(encoded)/attachments",
                body: APIUploadAttachmentRequest(
                    filename: file.name,
                    contentType: contentType,
                    dataBase64: file.data.base64EncodedString()
                )
            )
            attachmentIds.append(uploaded.attachmentId)
        }
        let wire: APICanonicalTurn = try await postJSON(
            path: "api/v1/sessions/\(encoded)/messages",
            body: APISendSessionMessageWithAttachmentsRequest(
                text: text,
                requestId: requestId,
                attachmentIds: attachmentIds
            )
        )
        let turn = wire.asClient()
        if turn.status == .inProgress { broadcast(.turnStarted(turn)) }
        else { broadcast(.turnCompleted(turn)) }
        return turn
    }

    public func fetchSessionAttachments(sessionId: String) async throws -> [ClientAttachment] {
        let wire: APIAttachmentListResponse = try await getJSON(
            path: "api/v1/sessions/\(Self.encodePathComponent(sessionId))/attachments"
        )
        return wire.attachments.map { $0.asClient() }
    }

    public func fetchAttachment(attachmentId: String) async throws -> ClientAttachment {
        let wire: APIAttachment = try await getJSON(
            path: "api/v1/attachments/\(Self.encodePathComponent(attachmentId))"
        )
        return wire.asClient()
    }

    public func fetchAttachmentContent(attachmentId: String) async throws -> Data {
        let request = makeRequest(
            method: "GET",
            path: "api/v1/attachments/\(Self.encodePathComponent(attachmentId))/content"
        )
        return try await performRaw(request)
    }

    public func stopSession(sessionId: String) async throws {
        try await postLifecycle(path: "api/v1/sessions/\(Self.encodePathComponent(sessionId))/stop", sessionId: sessionId, action: "stopped")
    }

    public func reviveSession(sessionId: String) async throws {
        try await postLifecycle(path: "api/v1/sessions/\(Self.encodePathComponent(sessionId))/revive", sessionId: sessionId, action: "revived")
    }

    public func fetchSessionQueue(sessionId: String) async throws -> [ClientSessionQueueItem] {
        let encoded = Self.encodePathComponent(sessionId)
        let wire: APISessionQueueListResponse = try await getJSON(path: "api/v1/sessions/\(encoded)/queue")
        return wire.items.map { $0.asClient() }
    }

    public func enqueueSessionPrompt(sessionId: String, text: String) async throws -> [ClientSessionQueueItem] {
        let encoded = Self.encodePathComponent(sessionId)
        let wire: APISessionQueueListResponse = try await postJSON(
            path: "api/v1/sessions/\(encoded)/queue",
            body: APIEnqueueSessionPromptRequest(text: text)
        )
        return wire.items.map { $0.asClient() }
    }

    public func updateSessionQueueItem(
        sessionId: String,
        itemId: String,
        text: String? = nil,
        action: ClientSessionQueueReorderAction? = nil
    ) async throws -> [ClientSessionQueueItem] {
        let sid = Self.encodePathComponent(sessionId)
        let iid = Self.encodePathComponent(itemId)
        let wire: APISessionQueueListResponse = try await patchJSON(
            path: "api/v1/sessions/\(sid)/queue/\(iid)",
            body: APIPatchSessionQueueItemRequest(text: text, action: action?.rawValue)
        )
        return wire.items.map { $0.asClient() }
    }

    public func deleteSessionQueueItem(sessionId: String, itemId: String) async throws -> [ClientSessionQueueItem] {
        let sid = Self.encodePathComponent(sessionId)
        let iid = Self.encodePathComponent(itemId)
        let wire: APISessionQueueListResponse = try await deleteJSON(
            path: "api/v1/sessions/\(sid)/queue/\(iid)"
        )
        return wire.items.map { $0.asClient() }
    }

    public func drainSessionQueue(sessionId: String) async throws -> [ClientSessionQueueItem] {
        let sid = Self.encodePathComponent(sessionId)
        let wire: APISessionQueueListResponse = try await postJSON(
            path: "api/v1/sessions/\(sid)/queue/drain",
            body: [String: String]()
        )
        return wire.items.map { $0.asClient() }
    }

    public func reconcileSessionQueueItem(sessionId: String, itemId: String, resolution: String) async throws -> [ClientSessionQueueItem] {
        let sid = Self.encodePathComponent(sessionId)
        let iid = Self.encodePathComponent(itemId)
        let wire: APISessionQueueListResponse = try await postJSON(
            path: "api/v1/sessions/\(sid)/queue/\(iid)/reconcile",
            body: ["resolution": resolution]
        )
        return wire.items.map { $0.asClient() }
    }

    public func recordSessionProviderHook(
        sessionId: String,
        provider: String? = nil,
        event: String,
        note: String? = nil
    ) async throws -> ClientProviderHookResult {
        let sid = Self.encodePathComponent(sessionId)
        let wire: APIProviderHookResponse = try await postJSON(
            path: "api/v1/sessions/\(sid)/hooks",
            body: APIProviderHookRequest(provider: provider, event: event, note: note)
        )
        return wire.asClient()
    }

    public func fetchChannelKanbanCards(channelId: String) async throws -> [ClientChannelKanbanCard] {
        let wire: APIChannelKanbanBoardResponse = try await getJSON(
            path: chatPath(.channel(channelId: channelId)) + "/kanban"
        )
        guard wire.channelId == channelId, wire.cards.allSatisfy({ $0.channelId == channelId }) else { throw wrongChatScope() }
        return wire.cards.map { $0.asClient() }
    }

    public func createChannelKanbanCard(
        channelId: String,
        title: String,
        status: String? = nil,
        assigneeMemberId: String? = nil,
        sessionId: String? = nil,
        blockerReason: String? = nil
    ) async throws -> ClientChannelKanbanCard {
        let wire: APIChannelKanbanCard = try await postJSON(
            path: chatPath(.channel(channelId: channelId)) + "/kanban",
            body: APICreateChannelKanbanCardRequest(
                title: title,
                status: status,
                assigneeMemberId: assigneeMemberId,
                sessionId: sessionId,
                blockerReason: blockerReason
            )
        )
        guard wire.channelId == channelId else { throw wrongChatScope() }
        return wire.asClient()
    }

    public func updateChannelKanbanCard(
        channelId: String,
        cardId: String,
        title: String? = nil,
        status: String? = nil,
        assigneeMemberId: String? = nil,
        sessionId: String? = nil,
        blockerReason: String? = nil,
        position: Int? = nil
    ) async throws -> ClientChannelKanbanCard {
        let wire: APIChannelKanbanCard = try await patchJSON(
            path: chatPath(.channel(channelId: channelId)) + "/kanban/" + Self.encodeChatSegment(cardId),
            body: APIUpdateChannelKanbanCardRequest(
                title: title,
                status: status,
                assigneeMemberId: assigneeMemberId,
                sessionId: sessionId,
                blockerReason: blockerReason,
                position: position
            )
        )
        guard wire.channelId == channelId, wire.cardId == cardId else { throw wrongChatScope() }
        return wire.asClient()
    }

    public func deleteChannelKanbanCard(channelId: String, cardId: String) async throws -> [ClientChannelKanbanCard] {
        let wire: APIChannelKanbanBoardResponse = try await deleteJSON(
            path: chatPath(.channel(channelId: channelId)) + "/kanban/" + Self.encodeChatSegment(cardId)
        )
        guard wire.channelId == channelId, wire.cards.allSatisfy({ $0.channelId == channelId }) else { throw wrongChatScope() }
        return wire.cards.map { $0.asClient() }
    }

    public func fetchSessionGitStatus(sessionId: String) async throws -> ClientSessionGitStatus {
        let encoded = Self.encodePathComponent(sessionId)
        let wire: APISessionGitStatus = try await getJSON(path: "api/v1/sessions/\(encoded)/git")
        return wire.asClient()
    }

    public func commitSessionGit(
        sessionId: String,
        message: String,
        stageAll: Bool = true
    ) async throws -> ClientSessionGitCommitResult {
        let encoded = Self.encodePathComponent(sessionId)
        let wire: APISessionGitCommitResponse = try await postJSON(
            path: "api/v1/sessions/\(encoded)/git/commit",
            body: APISessionGitCommitRequest(message: message, stageAll: stageAll)
        )
        return wire.asClient()
    }

    public func pushSessionGit(
        sessionId: String,
        remote: String? = nil,
        setUpstream: Bool = true
    ) async throws -> ClientSessionGitPushResult {
        let encoded = Self.encodePathComponent(sessionId)
        let wire: APISessionGitPushResponse = try await postJSON(
            path: "api/v1/sessions/\(encoded)/git/push",
            body: APISessionGitPushRequest(remote: remote, setUpstream: setUpstream)
        )
        return wire.asClient()
    }

    public func createSessionPullRequest(
        sessionId: String,
        title: String? = nil,
        body: String? = nil,
        baseBranch: String? = nil,
        draft: Bool = false
    ) async throws -> ClientSessionGitPrResult {
        let encoded = Self.encodePathComponent(sessionId)
        let wire: APISessionGitPrResponse = try await postJSON(
            path: "api/v1/sessions/\(encoded)/git/pr",
            body: APISessionGitPrRequest(title: title, body: body, baseBranch: baseBranch, draft: draft)
        )
        return wire.asClient()
    }

    public func removeSessionWorktree(
        sessionId: String,
        force: Bool = false,
        deleteBranch: Bool = false
    ) async throws -> ClientSessionWorktreeRemoveResult {
        let encoded = Self.encodePathComponent(sessionId)
        var params: [String] = []
        if force { params.append("force=true") }
        if deleteBranch { params.append("deleteBranch=true") }
        let query = params.isEmpty ? "" : "?" + params.joined(separator: "&")
        let wire: APISessionWorktreeDeleteResponse = try await deleteJSON(
            path: "api/v1/sessions/\(encoded)/worktree\(query)"
        )
        return wire.asClient()
    }

    /// POST a lifecycle route. The body (`{ok,sessionId,status}`) is decoded
    /// opportunistically: a 2xx is success unless the body explicitly says
    /// `ok:false`; a 502 `unsupportedOperation` always throws (never faked).
    private func postLifecycle(path: String, sessionId: String, action: String) async throws {
        let data = try await performRaw(makeRequest(method: "POST", path: path))
        if let response = try? decoder.decode(APISessionLifecycleResponse.self, from: data),
           response.ok == false {
            throw PharosClientError.operationFailed(
                "The backend reported that Session \(sessionId) was not \(action)"
            )
        }
    }

    // MARK: - Member settings

    /// Settings view -> member detail.
    ///
    /// `GET /api/v1/members/{id}` intentionally exposes only settings (it is not
    /// a claim that the member exists and carries no live session state), so
    /// `agent`, `machine` and `status` are empty = unknown here. They are never
    /// invented; chat members get them from the exact scoped members route.
    public func fetchMemberDetail(name: String) async throws -> ClientMemberDetail {
        let settings: APIMemberSettingsView = try await getJSON(
            path: "api/v1/members/\(Self.encodePathComponent(name))"
        )
        let memberId = settings.memberId ?? name
        return ClientMemberDetail(
            name: memberId,
            agent: "",
            machine: "",
            model: settings.model ?? "",
            mode: settings.mode ?? "",
            status: "",
            tmuxSession: nil,
            avatarSeed: settings.displayName ?? memberId,
            displayName: settings.displayName,
            avatarShape: settings.avatarShape,
            avatarColor: settings.avatarColor
        )
    }

    public func sendSessionMessage(sessionId: String, text: String) async throws -> CanonicalTurn {
        let encoded = Self.encodePathComponent(sessionId)
        let body: [String: String] = ["text": text]
        let wire: APICanonicalTurn = try await postJSON(
            path: "api/v1/sessions/\(encoded)/messages",
            body: body
        )
        let turn = wire.asClient()
        if turn.status == .inProgress { broadcast(.turnStarted(turn)) }
        else { broadcast(.turnCompleted(turn)) }
        return turn
    }

    public func steerSession(sessionId: String, text: String) async throws {
        let encoded = Self.encodePathComponent(sessionId)
        let body: [String: String] = ["text": text]
        let _: [String: Bool] = try await postJSON(
            path: "api/v1/sessions/\(encoded)/steer",
            body: body
        )
    }

    // MARK: - Approvals

    public func fetchSessionApproval(sessionId: String) async throws -> CanonicalApprovalRequest? {
        let approvals = try await pendingApprovalSnapshot(sessionId: sessionId)
        return approvals.first?.asClient()
    }

    public func fetchSessionQuestion(sessionId: String) async throws -> JSONValue? {
        var components = URLComponents(url: configuration.apiURL("api/v1/questions"), resolvingAgainstBaseURL: false)
        components?.queryItems = [URLQueryItem(name: "state", value: "pending"), URLQueryItem(name: "sessionId", value: sessionId)]
        guard let url = components?.url else { throw PharosClientError.operationFailed("Could not build question URL") }
        struct Envelope: Decodable { let questions: [JSONValue] }
        let envelope: Envelope = try await perform(URLRequest(url: url))
        return envelope.questions.first
    }

    public func fetchServerQuestions() async throws -> [JSONValue] {
        struct Envelope: Decodable { let questions: [JSONValue] }
        let envelope: Envelope = try await getJSON(path: "api/v1/questions?state=pending")
        return envelope.questions.filter { $0.objectValue?["scope"]?.objectValue?["kind"]?.stringValue == "server" }
    }

    public func resolveServerQuestion(requestId: String, choice: String, answers: [String: [String]]) async throws {
        guard let request = try await fetchServerQuestions().first(where: { $0.objectValue?["requestId"]?.stringValue == requestId })?.objectValue else {
            throw PharosClientError.operationFailed("Question is no longer active")
        }
        let mapped = Self.mapQuestionAnswers(request: request, answers: answers)
        struct Body: Encodable { let outcome: String; let answers: [APIQuestionnaireAnswer] }
        let outcome = choice == "skipped" ? "skipped" : (choice == "cancelled" || choice == "rejected" ? "cancelled" : "accepted")
        let _: [String: JSONValue] = try await postJSON(path: "api/v1/server-questions/\(Self.encodePathComponent(requestId))/resolve", body: Body(outcome: outcome, answers: mapped))
        broadcast(.questionsChanged)
    }

    public func dismissServerQuestion(requestId: String) async throws {
        let _: [String: JSONValue] = try await postJSON(path: "api/v1/server-questions/\(Self.encodePathComponent(requestId))/dismiss", body: [String: String]())
        broadcast(.questionsChanged)
    }

    public func fetchServerQuestionExternalURL(requestId: String, fieldId: String) async throws -> String {
        struct Response: Decodable { let url: String }
        let response: Response = try await getJSON(path: "api/v1/server-questions/\(Self.encodePathComponent(requestId))/external/\(Self.encodePathComponent(fieldId))")
        return response.url
    }

    public func resolveSessionQuestion(sessionId: String, requestId: String, choice: String, answers: [String: [String]]) async throws {
        let request = try await fetchSessionQuestion(sessionId: sessionId)?.objectValue
        guard request?["requestId"]?.stringValue == requestId else { throw PharosClientError.operationFailed("Question is no longer active") }
        let mapped = Self.mapQuestionAnswers(request: request ?? [:], answers: answers)
        struct Body: Encodable { let outcome: String; let answers: [APIQuestionnaireAnswer] }
        let outcome = choice == "skipped" ? "skipped" : (choice == "cancelled" || choice == "rejected" ? "cancelled" : "accepted")
        let _: [String: JSONValue] = try await postJSON(path: "api/v1/sessions/\(Self.encodePathComponent(sessionId))/questions/\(Self.encodePathComponent(requestId))/resolve", body: Body(outcome:outcome, answers:mapped))
        broadcast(.questionsChanged)
    }

    private static func mapQuestionAnswers(request: [String: JSONValue], answers: [String: [String]]) -> [APIQuestionnaireAnswer] {
        let questions = request["questions"]?.arrayValue ?? []
        let mapped: [APIQuestionnaireAnswer] = answers.compactMap { id, values in
            guard let question = questions.compactMap(\.objectValue).first(where: { $0["id"]?.stringValue == id }) else { return nil }
            let schemaType = question["valueSchema"]?.objectValue?["type"]?.stringValue
            if values == [""] && schemaType == "array" { return APIQuestionnaireAnswer(questionId:id, selected:[], text:nil) }
            if values == [""] && schemaType == "string" { return APIQuestionnaireAnswer(questionId:id, selected:[], text:"") }
            let options = (question["options"]?.arrayValue ?? []).compactMap { $0.objectValue?["label"]?.stringValue }
            let selected = values.filter { options.contains($0) }
            let custom = values.first { !options.contains($0) }
            return APIQuestionnaireAnswer(questionId: id, selected: selected, text: custom)
        }
        return mapped
    }

    public func dismissSessionQuestion(sessionId: String, requestId: String) async throws {
        let _: [String: JSONValue] = try await postJSON(path: "api/v1/sessions/\(Self.encodePathComponent(sessionId))/questions/\(Self.encodePathComponent(requestId))/dismiss", body: [String:String]())
        broadcast(.questionsChanged)
    }

    public func fetchQuestionExternalURL(sessionId: String, requestId: String, fieldId: String) async throws -> String {
        struct Response: Decodable { let url: String }
        let response: Response = try await getJSON(path: "api/v1/sessions/\(Self.encodePathComponent(sessionId))/questions/\(Self.encodePathComponent(requestId))/external/\(Self.encodePathComponent(fieldId))")
        return response.url
    }

    public func resolveSessionApproval(
        sessionId: String,
        approvalId: String,
        decision: ApprovalDecision
    ) async throws {
        let encoded = Self.encodePathComponent(sessionId)
        guard let apiDecision = decision.choice.apiDecisionValue else {
            throw PharosClientError.operationFailed("This approval choice is unavailable in the Rust API")
        }
        var answers: [APIQuestionnaireAnswer] = []
        if let rawAnswers = decision.answers, !rawAnswers.isEmpty {
            // Metadata is only needed to split selected values from free text.
            // A resolved/missing approval falls back to keeping every value in
            // `selected` (the server validates, nothing is silently dropped).
            let approval = try? await fetchSessionApproval(sessionId: sessionId)
            answers = Self.questionnaireAnswers(rawAnswers, approval: approval)
        }
        let body = APIResolveApprovalRequest(
            approvalId: approvalId,
            decision: apiDecision,
            questionnaireAnswers: answers.isEmpty ? nil : answers
        )
        let _: [String: JSONValue] = try await postJSON(
            path: "api/v1/sessions/\(encoded)/approval",
            body: body
        )
        broadcast(.approvalResolved(approvalId: approvalId, decision: decision))
    }

    // MARK: - Member administration

    public func setMemberMode(name: String, mode: String) async throws {
        let _: APIMemberSettingsView = try await patchJSON(
            path: "api/v1/members/\(Self.encodePathComponent(name))",
            body: ["mode": mode]
        )
    }

    public func setMemberModel(name: String, model: String) async throws {
        let _: APIMemberSettingsView = try await patchJSON(
            path: "api/v1/members/\(Self.encodePathComponent(name))",
            body: ["model": model]
        )
    }

    public func setMemberAvatar(name: String, avatar: ClientAvatarInfo) async throws {
        let encoded = Self.encodePathComponent(name)
        var patch: [String: String] = [:]
        if let shape = avatar.shape { patch["avatarShape"] = shape }
        if let color = avatar.color { patch["avatarColor"] = color }
        if !patch.isEmpty {
            let _: APIMemberSettingsView = try await patchJSON(
                path: "api/v1/members/\(encoded)",
                body: patch
            )
            return
        }
        if let uri = avatar.customImageUri, let image = Self.parseImageDataURI(uri) {
            let _: APIMemberSettingsView = try await putJSON(
                path: "api/v1/members/\(encoded)/avatar",
                body: APIUploadAvatarRequest(contentType: image.contentType, dataBase64: image.dataBase64)
            )
            return
        }
        throw PharosClientError.operationFailed(
            "Avatar identity requires a shape/colour or a png/jpeg data URI"
        )
    }

    public func stopMember(name: String) async throws {
        let sessionId = try await resolveSessionId(named: name, operation: "stop")
        try await stopSession(sessionId: sessionId)
    }

    public func reviveMember(name: String) async throws {
        let sessionId = try await resolveSessionId(named: name, operation: "revive")
        try await reviveSession(sessionId: sessionId)
    }

    /// Resolve a human-entered member/session name to a session id: exact
    /// session id first, then a unique title. Never guesses on ambiguity.
    private func resolveSessionId(named name: String, operation: String) async throws -> String {
        let sessions = try await fetchSessions()
        if let exact = sessions.first(where: { $0.sessionId == name }) {
            return exact.sessionId
        }
        let byTitle = sessions.filter { $0.title == name }
        switch byTitle.count {
        case 0:
            throw PharosClientError.operationFailed("No Session named \(name) on this backend")
        case 1:
            return byTitle[0].sessionId
        default:
            throw PharosClientError.operationFailed(
                "Multiple Sessions are named \(name) on this backend; \(operation) the Session by id instead"
            )
        }
    }

    public nonisolated func events() -> AsyncStream<PharosClientEvent> {
        let id = UUID()
        return AsyncStream { continuation in
            Task { [weak self] in
                await self?.registerContinuation(id: id, continuation: continuation)
                await self?.ensureWebSocket()
            }
            continuation.onTermination = { [weak self] _ in
                Task { [weak self] in
                    await self?.removeContinuation(id: id)
                }
            }
        }
    }

    /// Probe `GET /health` (used by smoke / wiring checks).
    public func fetchHealth() async throws -> (ok: Bool, contractsVersion: String, service: String) {
        let health: APIHealthResponse = try await getJSON(path: "health")
        return (health.ok, health.contractsVersion, health.service)
    }

    public func probeBackend() async -> BackendHealthProbe {
        do {
            let health: APIHealthResponse = try await getJSON(path: "health")
            return .reachable(
                BackendHealth(
                    ok: health.ok,
                    contractsVersion: health.contractsVersion,
                    service: health.service
                )
            )
        } catch {
            return .unreachable(reason: Self.describe(error))
        }
    }

    // MARK: - Internals

    private func pendingApprovalSnapshot(sessionId: String) async throws -> [APIApprovalRequest] {
        var components = URLComponents(
            url: configuration.apiURL("api/v1/approvals"),
            resolvingAgainstBaseURL: false
        )
        components?.queryItems = [
            URLQueryItem(name: "state", value: "pending"),
            URLQueryItem(name: "sessionId", value: sessionId),
        ]
        guard let url = components?.url else {
            throw PharosClientError.operationFailed("Could not build the pending-approvals URL")
        }
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        let response: APIApprovalListResponse = try await perform(request)
        return response.approvals
    }

    private func registerContinuation(
        id: UUID,
        continuation: AsyncStream<PharosClientEvent>.Continuation
    ) {
        eventContinuations[id] = continuation
    }

    private func removeContinuation(id: UUID) {
        eventContinuations.removeValue(forKey: id)
        if eventContinuations.isEmpty {
            webSocketPump?.cancel()
            webSocketPump = nil
            webSocketTask?.cancel(with: .goingAway, reason: nil)
            webSocketTask = nil
        }
    }

    private func broadcast(_ event: PharosClientEvent) {
        for continuation in eventContinuations.values {
            continuation.yield(event)
        }
    }

    private func ensureWebSocket() {
        guard webSocketTask == nil else { return }
        let task = session.webSocketTask(with: configuration.eventsWebSocketURL)
        webSocketTask = task
        task.resume()
        webSocketPump = Task { [weak self] in
            await self?.pumpWebSocket()
        }
    }

    private func pumpWebSocket() async {
        while !Task.isCancelled {
            guard let task = webSocketTask else { return }
            do {
                let message = try await task.receive()
                switch message {
                case .string(let text):
                    handleWebSocketText(text)
                case .data(let data):
                    if let text = String(data: data, encoding: .utf8) {
                        handleWebSocketText(text)
                    }
                @unknown default:
                    break
                }
            } catch {
                guard !Task.isCancelled else { return }
                broadcast(.backendError(.connectionFailed("WebSocket events closed: \(error.localizedDescription)")))
                task.cancel(with: .goingAway, reason: nil)
                do { try await Task.sleep(for: .seconds(1)) } catch { return }
                guard !Task.isCancelled, !eventContinuations.isEmpty else { return }
                let replacement = session.webSocketTask(with: configuration.eventsWebSocketURL)
                webSocketTask = replacement
                replacement.resume()
            }
        }
    }

    private func handleWebSocketText(_ text: String) {
        guard let data = text.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let eventType = object["eventType"] as? String
        else { return }

        // Ignore transport ready frames from FakeEventBus.
        if eventType == "ready" || (eventType == "memberStatusChanged" && object["memberName"] as? String == "pharos-http" && object["status"] as? String == "ws-ready") {
            broadcast(.questionsChanged)
            return
        }

        if let event = mapWireEvent(eventType: eventType, data: data) {
            broadcast(event)
        }
    }

    func mapWireEvent(eventType: String, data: Data) -> PharosClientEvent? {
        switch eventType {
        case "chatMessageReceived", "chatReceiptUpdated", "channelUpdated", "threadUpdated":
            return try? decoder.decode(PharosClientEvent.self, from: data)
        case "sessionUpdated":
            struct Envelope: Decodable { let session: APISessionSummary }
            guard let env = try? decoder.decode(Envelope.self, from: data) else { return nil }
            return .sessionUpdated(env.session.asClient())
        case "sessionConnectionRestored":
            struct Envelope: Decodable { let sessionId: String }
            guard let env = try? decoder.decode(Envelope.self, from: data) else { return nil }
            return .sessionConnectionRestored(sessionId: env.sessionId)
        case "sessionGoalUpdated":
            struct Envelope: Decodable { let sessionId: String; let goal: CanonicalSessionGoal? }
            guard let env = try? decoder.decode(Envelope.self, from: data) else { return nil }
            return .sessionGoalUpdated(sessionId: env.sessionId, goal: env.goal)
        case "sessionTodosUpdated":
            struct Envelope: Decodable { let sessionId: String; let todos: [CanonicalSessionTodo] }
            guard let env = try? decoder.decode(Envelope.self, from: data) else { return nil }
            return .sessionTodosUpdated(sessionId: env.sessionId, todos: env.todos)
        case "turnStarted":
            struct Envelope: Decodable { let turn: APICanonicalTurn }
            guard let env = try? decoder.decode(Envelope.self, from: data) else { return nil }
            return .turnStarted(env.turn.asClient())
        case "turnCompleted":
            struct Envelope: Decodable { let turn: APICanonicalTurn }
            guard let env = try? decoder.decode(Envelope.self, from: data) else { return nil }
            return .turnCompleted(env.turn.asClient())
        case "approvalRequired", "approvalUpdated":
            struct Envelope: Decodable { let approval: APIApprovalRequest }
            guard let env = try? decoder.decode(Envelope.self, from: data) else { return nil }
            return eventType == "approvalUpdated" ? .approvalUpdated(env.approval.asClient()) : .approvalRequired(env.approval.asClient())
        case "approvalWithdrawn":
            struct Envelope: Decodable { let approvalId: String }
            guard let env = try? decoder.decode(Envelope.self, from: data) else { return nil }
            return .approvalWithdrawn(approvalId: env.approvalId)
        case "question.requested", "question.resolved", "question.expired", "questionRequested", "questionResolved", "questionExpired":
            return .questionsChanged
        case "approvalResolved":
            struct Envelope: Decodable {
                let approvalId: String
                let decision: String
            }
            guard let env = try? decoder.decode(Envelope.self, from: data) else { return nil }
            let choice: ApprovalChoice
            switch env.decision {
            case "allowedAlways": choice = .allowedAlways
            case "rejected": choice = .rejected
            case "allowedOnce": choice = .allowedOnce
            case "cancelled": choice = .cancelled
            default: return nil
            }
            return .approvalResolved(approvalId: env.approvalId, decision: ApprovalDecision(choice: choice))
        case "memberStatusChanged":
            struct Envelope: Decodable {
                let memberName: String
                let status: String
            }
            guard let env = try? decoder.decode(Envelope.self, from: data) else { return nil }
            return .memberStatusChanged(name: env.memberName, status: env.status)
        case "backendError":
            struct Envelope: Decodable { let error: APIPharosError }
            guard let env = try? decoder.decode(Envelope.self, from: data) else { return nil }
            return .backendError(env.error.asClientError(fallback: "backend error"))
        default:
            return nil
        }
    }

    private func getJSON<T: Decodable>(path: String) async throws -> T {
        try await perform(makeRequest(method: "GET", path: path))
    }

    private func postJSON<Body: Encodable, T: Decodable>(path: String, body: Body) async throws -> T {
        var request = makeRequest(method: "POST", path: path)
        request.httpBody = try encoder.encode(body)
        return try await perform(request)
    }

    private func putJSON<Body: Encodable, T: Decodable>(path: String, body: Body) async throws -> T {
        var request = makeRequest(method: "PUT", path: path)
        request.httpBody = try encoder.encode(body)
        return try await perform(request)
    }

    private func patchJSON<Body: Encodable, T: Decodable>(path: String, body: Body) async throws -> T {
        var request = makeRequest(method: "PATCH", path: path)
        request.httpBody = try encoder.encode(body)
        return try await perform(request)
    }

    private func deleteJSON<T: Decodable>(path: String) async throws -> T {
        try await perform(makeRequest(method: "DELETE", path: path))
    }

    private func makeRequest(method: String, path: String) -> URLRequest {
        var request = URLRequest(url: Self.apiURL(configuration: configuration, path: path))
        request.httpMethod = method
        if method != "GET" {
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        return request
    }

    /// Performs the request, maps transport/HTTP failures to `PharosClientError`
    /// (server error bodies preserve their message text) and returns the raw body.
    private func performRaw(_ request: URLRequest) async throws -> Data {
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch {
            throw PharosClientError.connectionFailed(error.localizedDescription)
        }
        guard let http = response as? HTTPURLResponse else {
            throw PharosClientError.connectionFailed("Non-HTTP response from \(request.url?.absoluteString ?? "?")")
        }
        if !(200..<300).contains(http.statusCode) {
            if let errorBody = try? decoder.decode(APIErrorBody.self, from: data) {
                throw errorBody.error.asClientError(fallback: "HTTP \(http.statusCode)")
            }
            let text = String(data: data, encoding: .utf8) ?? ""
            throw PharosClientError.operationFailed("HTTP \(http.statusCode): \(text)")
        }
        return data
    }

    private func perform<T: Decodable>(_ request: URLRequest) async throws -> T {
        let data = try await performRaw(request)
        do {
            return try decoder.decode(T.self, from: data)
        } catch {
            throw PharosClientError.operationFailed(
                "Decode failed for \(request.url?.path ?? "?"): \(error.localizedDescription)"
            )
        }
    }

    private static func describe(_ error: Error) -> String {
        guard let clientError = error as? PharosClientError else {
            return error.localizedDescription
        }
        switch clientError {
        case .backendUnreachable(let backend, let reason):
            return "\(backend): \(reason)"
        case .sessionNotFound(let id):
            return "Session \(id) not found"
        case .threadNotFound(let id):
            return "Thread \(id) not found"
        case .approvalNotFound(let id):
            return "Approval \(id) not found"
        case .connectionFailed(let message):
            return message
        case .operationFailed(let message):
            return message
        }
    }

    /// Extension -> allowlisted content type, mirroring `webui/transport.js`.
    static func attachmentContentType(forFilename filename: String) throws -> String {
        let lowercased = filename.lowercased()
        guard lowercased.contains("."),
              let extensionName = lowercased.split(separator: ".").last.map(String.init),
              let contentType = attachmentContentTypes[extensionName] else {
            throw PharosClientError.operationFailed(
                "Unsupported attachment type for \(filename): supported extensions are txt, md, markdown, csv, json, png, jpg, jpeg, pdf"
            )
        }
        return contentType
    }

    /// `data:image/png;base64,...` / `data:image/jpeg;base64,...` -> (type, payload).
    static func parseImageDataURI(_ uri: String) -> (contentType: String, dataBase64: String)? {
        let trimmed = uri.trimmingCharacters(in: .whitespacesAndNewlines)
        let prefixes = [
            ("data:image/png;base64,", "image/png"),
            ("data:image/jpeg;base64,", "image/jpeg"),
        ]
        for (prefix, contentType) in prefixes where trimmed.lowercased().hasPrefix(prefix) {
            let payload = String(trimmed.dropFirst(prefix.count))
            guard !payload.isEmpty else { return nil }
            return (contentType, payload)
        }
        return nil
    }

    /// Split questionnaire answers into the contract's `{questionId, selected, text?}`.
    ///
    /// Uses the approval's own question metadata when available. Without
    /// metadata (e.g. the approval was already resolved) every non-empty value
    /// is kept in `selected`; the server validates it — nothing is dropped.
    static func questionnaireAnswers(
        _ answers: [String: [String]],
        approval: CanonicalApprovalRequest?
    ) -> [APIQuestionnaireAnswer] {
        let questions: [CanonicalQuestionOption] = {
            guard let approval, case let .structuredQuestionnaire(_, questions) = approval.kind else {
                return []
            }
            return questions
        }()
        var questionIds = questions.map(\.id).filter { answers[$0] != nil }
        questionIds += answers.keys.filter { !questionIds.contains($0) }.sorted()
        return questionIds.compactMap { questionId in
            guard let values = answers[questionId] else { return nil }
            let nonEmpty = values.filter { !$0.isEmpty }
            guard let question = questions.first(where: { $0.id == questionId }) else {
                return APIQuestionnaireAnswer(questionId: questionId, selected: nonEmpty, text: nil)
            }
            if question.options.isEmpty {
                return APIQuestionnaireAnswer(questionId: questionId, selected: [], text: nonEmpty.last)
            }
            // Values outside the options are kept: the server rejects them
            // explicitly instead of the client silently dropping input.
            return APIQuestionnaireAnswer(questionId: questionId, selected: nonEmpty, text: nil)
        }
    }

    private static func encodePathComponent(_ value: String) -> String {
        value.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? value
    }

    private static func encodeQueryValue(_ value: String) -> String {
        value.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? value
    }

    /// Joins a path whose dynamic components are already percent-encoded
    /// without re-encoding them (`appendingPathComponent` would turn `%20`
    /// into `%2520`).
    static func apiURL(configuration: PharosAPIConfiguration, path: String) -> URL {
        let trimmed = path.hasPrefix("/") ? String(path.dropFirst()) : path
        let base = configuration.baseURL.absoluteString
        let separator = base.hasSuffix("/") ? "" : "/"
        return URL(string: base + separator + trimmed) ?? configuration.apiURL(path)
    }
}

/// `POST /api/v1/sessions/{id}/approval` extended body.
private struct APIResolveApprovalRequest: Encodable, Sendable {
    let approvalId: String
    let decision: String
    let questionnaireAnswers: [APIQuestionnaireAnswer]?
}
