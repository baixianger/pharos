import Foundation

/// In-memory implementation of `PharosClientService` for deterministic UI testing and previews.
public actor MockPharosClientService: PharosClientService, BackendHealthReporting, HostSessionInventoryReporting, HostSessionInventorySnapshotReporting, HostProjectCheckoutReporting {
    public var sessions: [ClientSessionSummary]
    private var inventoryIssues: [ClientSessionInventoryIssue] = []
    private var hostInventory = HostSessionInventoryStatus(supportedAgents: ["codex"], unavailableAgents: [])
    private var hostCheckouts: [UUID: String]?
    public func setHostAgentInventory(_ value: HostSessionInventoryStatus) { hostInventory = value }
    public func hostAgentInventory() async throws -> HostSessionInventoryStatus { hostInventory }
    public func fetchHostSessionInventorySnapshot() async throws -> HostSessionInventorySnapshot {
        HostSessionInventorySnapshot(sessions: try await fetchSessions(), status: hostInventory)
    }
    public func setHostProjectCheckouts(_ value: [UUID: String]?) { hostCheckouts = value }
    public func fetchHostProjectCheckouts() async throws -> [UUID: String] {
        guard let hostCheckouts else { throw PharosClientError.operationFailed("Host checkout map is unavailable") }
        return hostCheckouts
    }
    private var sessionConfigurations: [String: ClientSessionConfiguration] = [:]
    public var channels: [ClientChannelSummary]
    public var threads: [ClientThreadSummary]
    public var projects: [ClientProjectSummary]
    public var sessionHistories: [String: [CanonicalTurn]]
    private var historyGate: (@Sendable () async throws -> Void)?
    public var chatMessages: [ClientConversationRef: [ClientChatMessage]]
    public var chatBindings: [ClientConversationRef: [ClientChatBinding]]
    private var chatCoordinators: [ClientConversationRef: ClientChatSuperAgent] = [:]
    private struct ChatSend: Equatable { let text: String; let targets: [String]; let reply: String? }
    private var chatSends: [ClientConversationRef: [String: (ChatSend, ClientChatMessage)]] = [:]
    public var members: [String: ClientMemberDetail]

    private var eventContinuations: [UUID: AsyncStream<PharosClientEvent>.Continuation] = [:]
    private var backendFailureOverride: (backend: String, reason: String)?

    public init(
        sessions: [ClientSessionSummary] = [],
        channels: [ClientChannelSummary] = [],
        threads: [ClientThreadSummary] = [],
        projects: [ClientProjectSummary] = [],
        sessionHistories: [String: [CanonicalTurn]] = [:],
        chatMessages: [ClientConversationRef: [ClientChatMessage]] = [:],
        chatBindings: [ClientConversationRef: [ClientChatBinding]] = [:],
        members: [String: ClientMemberDetail] = [:]
    ) {
        self.sessions = sessions
        self.channels = channels
        self.threads = threads
        self.projects = projects
        self.sessionHistories = sessionHistories
        self.chatMessages = chatMessages
        self.chatBindings = chatBindings
        self.members = members
    }

    /// Set an explicit backend failure override to test daemon unreachable handling.
    public func setBackendFailure(backend: String?, reason: String?) {
        if let b = backend, let r = reason {
            backendFailureOverride = (b, r)
        } else {
            backendFailureOverride = nil
        }
    }

    public func setInventoryIssues(_ issues: [ClientSessionInventoryIssue]) { inventoryIssues = issues }
    public func fetchSessionInventoryIssues() async -> [ClientSessionInventoryIssue] { inventoryIssues }

    public func setMockSessionConfiguration(_ configuration: ClientSessionConfiguration, sessionId: String) {
        sessionConfigurations[sessionId] = configuration
    }
    public func fetchSessionConfiguration(sessionId: String) async throws -> ClientSessionConfiguration? {
        sessionConfigurations[sessionId]
    }
    public func setSessionConfiguration(sessionId: String, configId: String, value: String) async throws -> ClientSessionConfiguration {
        guard configId == "model" || configId == "mode" else {
            throw PharosClientError.operationFailed("Unsupported Session configuration field: \(configId)")
        }
        guard !value.isEmpty else {
            throw PharosClientError.operationFailed("Choose a \(configId) value first")
        }
        let current = sessionConfigurations[sessionId] ?? ClientSessionConfiguration(
            sessionId: sessionId,
            supported: true,
            supportedFields: ["model", "mode"],
            readonly: false
        )
        let updated = current.setting(field: configId, value: value)
        sessionConfigurations[sessionId] = updated
        emitEvent(.sessionConfigurationUpdated(sessionId: sessionId))
        return updated
    }

    public func stopSession(sessionId: String) async throws {
        guard sessions.contains(where: { $0.sessionId == sessionId }) else {
            throw PharosClientError.sessionNotFound(sessionId)
        }
    }

    public func reviveSession(sessionId: String) async throws {
        guard sessions.contains(where: { $0.sessionId == sessionId }) else {
            throw PharosClientError.sessionNotFound(sessionId)
        }
    }

    public func probeBackend() async -> BackendHealthProbe {
        .reachable(
            BackendHealth(
                ok: true,
                contractsVersion: PharosAPIConfiguration.contractsVersion,
                service: "pharos-mock"
            )
        )
    }

    public func setHistoryGate(_ gate: (@Sendable () async throws -> Void)?) { historyGate = gate }

    public func setSessionHistory(_ turns: [CanonicalTurn], sessionId: String) {
        sessionHistories[sessionId] = turns
    }

    public func emitEvent(_ event: PharosClientEvent) {
        for continuation in eventContinuations.values {
            continuation.yield(event)
        }
    }

    public func fetchSessions() async throws -> [ClientSessionSummary] {
        if let failure = backendFailureOverride {
            throw PharosClientError.backendUnreachable(backend: failure.backend, reason: failure.reason)
        }
        return sessions
    }

    public func fetchProjects() async throws -> [ClientProjectSummary] {
        return projects
    }

    public func fetchSessionHistory(sessionId: String) async throws -> [CanonicalTurn] {
        if let failure = backendFailureOverride {
            throw PharosClientError.backendUnreachable(backend: failure.backend, reason: failure.reason)
        }
        guard let history = sessionHistories[sessionId] else {
            throw PharosClientError.sessionNotFound(sessionId)
        }
        if let historyGate { try await historyGate() }
        return history
    }

    public func fetchMemberDetail(name: String) async throws -> ClientMemberDetail {
        guard let member = members[name] else {
            throw PharosClientError.operationFailed("Member not found: \(name)")
        }
        return member
    }

    public func sendSessionMessage(sessionId: String, text: String) async throws -> CanonicalTurn {
        if let failure = backendFailureOverride {
            let err = PharosClientError.backendUnreachable(backend: failure.backend, reason: failure.reason)
            emitEvent(.backendError(err))
            throw err
        }
        guard sessions.contains(where: { $0.sessionId == sessionId }) else {
            throw PharosClientError.sessionNotFound(sessionId)
        }
        let history = sessionHistories[sessionId] ?? []
        let newTurn = CanonicalTurn(
            turnId: "turn_\(UUID().uuidString.prefix(8))",
            sessionId: sessionId,
            turnNumber: history.count + 1,
            status: .inProgress,
            steps: [
                CanonicalStep(
                    stepId: "step_1",
                    stepNumber: 1,
                    status: .running,
                    blocks: [
                        CanonicalBlock(
                            blockId: "blk_user",
                            kind: .userText(text)
                        )
                    ]
                )
            ]
        )
        sessionHistories[sessionId, default: []].append(newTurn)
        emitEvent(.turnStarted(newTurn))
        return newTurn
    }

    public func steerSession(sessionId: String, text: String) async throws {
        if let failure = backendFailureOverride {
            throw PharosClientError.backendUnreachable(backend: failure.backend, reason: failure.reason)
        }
        guard sessions.contains(where: { $0.sessionId == sessionId }) else {
            throw PharosClientError.sessionNotFound(sessionId)
        }
        emitEvent(.streamingDelta(CanonicalStreamingDelta(
            sessionId: sessionId,
            turnId: "current",
            deltaType: .textDelta(" [Steered: \(text)]")
        )))
    }

    public func resolveSessionApproval(sessionId: String, approvalId: String, decision: ApprovalDecision) async throws {
        emitEvent(.approvalResolved(approvalId: approvalId, decision: decision))
    }

    public func setMemberMode(name: String, mode: String) async throws {
        if var member = members[name] {
            member = ClientMemberDetail(
                name: member.name,
                agent: member.agent,
                machine: member.machine,
                model: member.model,
                mode: mode,
                status: member.status,
                tmuxSession: member.tmuxSession,
                avatarSeed: member.avatarSeed,
                displayName: member.displayName,
                avatarShape: member.avatarShape,
                avatarColor: member.avatarColor,
                sessionId: member.sessionId,
                memberId: member.memberId
            )
            members[name] = member
            emitEvent(.memberStatusChanged(name: name, status: member.status))
        }
    }

    public func setMemberModel(name: String, model: String) async throws {
        if var member = members[name] {
            member = ClientMemberDetail(
                name: member.name,
                agent: member.agent,
                machine: member.machine,
                model: model,
                mode: member.mode,
                status: member.status,
                tmuxSession: member.tmuxSession,
                avatarSeed: member.avatarSeed,
                displayName: member.displayName,
                avatarShape: member.avatarShape,
                avatarColor: member.avatarColor,
                sessionId: member.sessionId,
                memberId: member.memberId
            )
            members[name] = member
        }
    }

    public func setMemberAvatar(name: String, avatar: ClientAvatarInfo) async throws {
        if var member = members[name] {
            member = ClientMemberDetail(
                name: member.name,
                agent: member.agent,
                machine: member.machine,
                model: member.model,
                mode: member.mode,
                status: member.status,
                tmuxSession: member.tmuxSession,
                avatarSeed: avatar.seed,
                displayName: member.displayName,
                avatarShape: avatar.shape ?? member.avatarShape,
                avatarColor: avatar.color ?? member.avatarColor,
                sessionId: member.sessionId,
                memberId: member.memberId
            )
            members[name] = member
        }
    }

    public func stopMember(name: String) async throws {
        if var member = members[name] {
            member = ClientMemberDetail(
                name: member.name,
                agent: member.agent,
                machine: member.machine,
                model: member.model,
                mode: member.mode,
                status: "stopped",
                tmuxSession: member.tmuxSession,
                avatarSeed: member.avatarSeed,
                displayName: member.displayName,
                avatarShape: member.avatarShape,
                avatarColor: member.avatarColor,
                sessionId: member.sessionId,
                memberId: member.memberId
            )
            members[name] = member
            emitEvent(.memberStatusChanged(name: name, status: "stopped"))
        }
    }

    public func reviveMember(name: String) async throws {
        if var member = members[name] {
            member = ClientMemberDetail(
                name: member.name,
                agent: member.agent,
                machine: member.machine,
                model: member.model,
                mode: member.mode,
                status: "active",
                tmuxSession: member.tmuxSession,
                avatarSeed: member.avatarSeed,
                displayName: member.displayName,
                avatarShape: member.avatarShape,
                avatarColor: member.avatarColor,
                sessionId: member.sessionId,
                memberId: member.memberId
            )
            members[name] = member
            emitEvent(.memberStatusChanged(name: name, status: "active"))
        }
    }

    public nonisolated func events() -> AsyncStream<PharosClientEvent> {
        let id = UUID()
        return AsyncStream { continuation in
            Task { [weak self, id] in
                await self?.registerContinuation(id: id, continuation: continuation)
            }
            continuation.onTermination = { [weak self, id] _ in
                Task { [weak self, id] in
                    await self?.removeContinuation(id: id)
                }
            }
        }
    }

    private func registerContinuation(id: UUID, continuation: AsyncStream<PharosClientEvent>.Continuation) {
        eventContinuations[id] = continuation
    }

    private func removeContinuation(id: UUID) {
        eventContinuations.removeValue(forKey: id)
    }
}

// Canonical in-memory fixtures only. No provider execution, delivery scheduler,
// automatic Agent reply, or claimed network receipt is simulated here.
extension MockPharosClientService {
    private func checkChatBackend() throws {
        if let failure = backendFailureOverride { throw PharosClientError.backendUnreachable(backend: failure.backend, reason: failure.reason) }
    }
    private func requireChat(_ scope: ClientConversationRef) throws -> (ClientChannelSummary, ClientThreadSummary?) {
        try checkChatBackend(); try scope.validate()
        guard let channel = channels.first(where: { $0.channelId == scope.channelId }) else { throw PharosClientError.operationFailed("Channel not found") }
        if scope.threadId != nil {
            guard let child = threads.first(where: { $0.conversation == scope }) else { throw PharosClientError.threadNotFound(scope.threadId!) }
            return (channel, child)
        }
        return (channel, nil)
    }
    public func fetchChannels() async throws -> [ClientChannelSummary] { try checkChatBackend(); return channels }
    public func fetchChannel(channelId: String) async throws -> ClientChannelSummary { try requireChat(.channel(channelId: channelId)).0 }
    public func fetchThreads(channelId: String) async throws -> [ClientThreadSummary] {
        _ = try requireChat(.channel(channelId: channelId)); return threads.filter { $0.channelId == channelId }
    }
    public func fetchThread(conversation: ClientConversationRef) async throws -> ClientThreadSummary {
        guard let child = try requireChat(conversation).1 else { throw PharosClientError.operationFailed("A child Thread is required") }; return child
    }
    public func fetchChatMessages(conversation: ClientConversationRef, since: String? = nil, limit: Int? = nil) async throws -> [ClientChatMessage] {
        _ = try requireChat(conversation)
        var result = chatMessages[conversation] ?? []
        guard result.allSatisfy({ $0.conversation == conversation }) else { throw PharosClientError.operationFailed("Fixture message belongs to another conversation") }
        if let since {
            guard let index = result.firstIndex(where: { $0.id == since }) else { throw PharosClientError.operationFailed("Message cursor not found in this conversation") }
            result = Array(result.dropFirst(index + 1))
        }
        if let limit { result = Array(result.prefix(max(0, limit))) }
        return result
    }
    public func fetchChatMembers(conversation: ClientConversationRef) async throws -> [ClientMemberDetail] {
        let (channel, child) = try requireChat(conversation)
        var seen = Set<String>()
        return try (["human"] + (child?.participantIds ?? channel.memberIds)).filter { seen.insert($0).inserted }.map { id in
            if let member = members[id] {
                guard member.memberId == id else { throw PharosClientError.operationFailed("Fixture member identity differs from its membership ID") }
                return member
            }
            return ClientMemberDetail(name: id, agent: "", machine: "", model: "", mode: "", status: "unknown", avatarSeed: id, memberId: id)
        }
    }
    public func fetchChatBindings(conversation: ClientConversationRef) async throws -> [ClientChatBinding] {
        _ = try requireChat(conversation)
        let bindings = chatBindings[conversation] ?? []
        guard bindings.allSatisfy({ $0.conversation == conversation }) else { throw PharosClientError.operationFailed("Fixture binding belongs to another conversation") }
        return bindings
    }
    public func fetchChatSuperAgent(conversation: ClientConversationRef) async throws -> ClientChatSuperAgent {
        _ = try requireChat(conversation)
        return chatCoordinators[conversation] ?? ClientChatSuperAgent(conversation: conversation, mode: "none", memberId: nil, sessionId: nil, hostId: nil, status: "unconfigured", updatedAt: ChatWireDate.string(Date()))
    }
    public func fetchChannelKanbanCards(channelId: String) async throws -> [ClientChannelKanbanCard] {
        _ = try requireChat(.channel(channelId: channelId)); return []
    }
    public func sendChatMessage(conversation: ClientConversationRef, text: String, targetMemberIds: [String], replyToMessageId: String? = nil, idempotencyKey: String) async throws -> ClientChatMessage {
        let (_, child) = try requireChat(conversation)
        let payload = ChatSend(text: text, targets: targetMemberIds, reply: replyToMessageId)
        guard !idempotencyKey.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw PharosClientError.operationFailed("Text and a stable retry ID are required") }
        if let (original, message) = chatSends[conversation]?[idempotencyKey] {
            guard original == payload else { throw PharosClientError.operationFailed("Retry payload conflicts with the original message") }; return message
        }
        guard child?.status != .archived else { throw PharosClientError.operationFailed("Thread is archived") }
        let targets = targetMemberIds.isEmpty ? child?.defaultAssigneeMemberId.map { [$0] } ?? [] : targetMemberIds
        for target in targets where chatBindings[conversation]?.contains(where: { $0.conversation == conversation && $0.memberId == target }) != true {
            throw PharosClientError.operationFailed("Recipient has no explicit binding in this conversation: \(target)")
        }
        let reply: ClientChatReply?
        if let id = replyToMessageId {
            guard let original = chatMessages[conversation]?.first(where: { $0.id == id }) else { throw PharosClientError.operationFailed("Reply reference belongs to another conversation") }
            reply = ClientChatReply(messageId: id, senderName: original.senderName, preview: original.text)
        } else { reply = nil }
        let message = ClientChatMessage(id: UUID().uuidString, conversation: conversation, senderId: "human", senderName: members["human"]?.displayName ?? members["human"]?.name ?? "Human", text: text, receipt: .stored, targetMemberIds: targets, replyTo: reply)
        chatMessages[conversation, default: []].append(message)
        chatSends[conversation, default: [:]][idempotencyKey] = (payload, message)
        emitEvent(.chatMessageReceived(message))
        return message
    }
    private func replaceChild(_ old: ClientThreadSummary, title: String? = nil, projects: [String]? = nil, status: ClientThreadStatus? = nil, assignee: String?? = nil, participants: [String]? = nil) -> ClientThreadSummary {
        let value = ClientThreadSummary(threadId: old.threadId, channelId: old.channelId, title: title ?? old.title, rootMessageId: old.rootMessageId, projectIds: projects ?? old.projectIds, participantIds: participants ?? old.participantIds, defaultAssigneeMemberId: assignee ?? old.defaultAssigneeMemberId, status: status ?? old.status, unreadCount: old.unreadCount, lastActivityAt: old.lastActivityAt)
        threads[threads.firstIndex(where: { $0.conversation == old.conversation })!] = value
        emitEvent(.threadUpdated(value)); return value
    }
    public func updateThread(conversation: ClientConversationRef, title: String?, projectIds: [String]?, status: ClientThreadStatus?) async throws -> ClientThreadSummary {
        guard let old = try requireChat(conversation).1 else { throw PharosClientError.operationFailed("A child Thread is required") }
        return replaceChild(old, title: title, projects: projectIds, status: status)
    }
    public func assignThread(conversation: ClientConversationRef, memberId: String?) async throws -> ClientThreadSummary {
        guard let old = try requireChat(conversation).1 else { throw PharosClientError.operationFailed("A child Thread is required") }
        if let memberId, chatBindings[conversation]?.contains(where: { $0.memberId == memberId }) != true { throw PharosClientError.operationFailed("Assignment requires an explicit child binding") }
        return replaceChild(old, assignee: .some(memberId))
    }
    public func bindChatSession(conversation: ClientConversationRef, memberId: String, sessionId: String) async throws -> ClientChatBinding {
        let (channel, child) = try requireChat(conversation)
        guard memberId != "human", !memberId.isEmpty, let session = sessions.first(where: { $0.sessionId == sessionId }),
              child == nil || channel.memberIds.contains(memberId) else { throw PharosClientError.operationFailed("Binding requires a known Session and an eligible member") }
        let oldVersion = chatBindings[conversation]?.first(where: { $0.memberId == memberId })?.version ?? 0
        let binding = ClientChatBinding(conversation: conversation, memberId: memberId, hostId: session.machineId, provider: session.agentType, sessionId: sessionId, version: oldVersion + 1, updatedAt: ChatWireDate.string(Date()))
        chatBindings[conversation, default: []].removeAll { $0.memberId == memberId }
        chatBindings[conversation, default: []].append(binding)
        if let child, !child.participantIds.contains(memberId) { _ = replaceChild(child, participants: child.participantIds + [memberId]) }
        if child == nil, !channel.memberIds.contains(memberId), let index = channels.firstIndex(where: { $0.channelId == channel.channelId }) {
            channels[index] = ClientChannelSummary(channelId: channel.channelId, title: channel.title, projectIds: channel.projectIds, memberIds: channel.memberIds + [memberId], unreadCount: channel.unreadCount, lastActivityAt: channel.lastActivityAt)
        }
        return binding
    }
    public func unbindChatSession(conversation: ClientConversationRef, memberId: String) async throws {
        let (_, child) = try requireChat(conversation)
        guard chatBindings[conversation]?.contains(where: { $0.memberId == memberId }) == true else { throw PharosClientError.operationFailed("Binding not found") }
        chatBindings[conversation]?.removeAll { $0.memberId == memberId }
        if let child, child.defaultAssigneeMemberId == memberId { _ = replaceChild(child, assignee: .some(nil)) }
    }
    public func acknowledgeChatRead(conversation: ClientConversationRef, upToMessageId: String?) async throws -> ClientChatReadResult {
        _ = try requireChat(conversation)
        let messages = chatMessages[conversation] ?? []
        if let upToMessageId, !messages.contains(where: { $0.id == upToMessageId }) { throw PharosClientError.operationFailed("Read cursor belongs to another conversation") }
        // No delivery engine exists in this fixture service, so it cannot
        // report consumption of an Agent delivery or advance its receipt.
        return ClientChatReadResult(conversation: conversation, memberId: "human", consumed: 0)
    }
}
