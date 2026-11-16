import Foundation

public struct SessionFileUpload: Sendable, Equatable {
    public let name: String
    public let data: Data
    public init(name: String, data: Data) { self.name = name; self.data = data }
}

/// Errors surfaced by the Pharos client service to presentation consumers.
public enum PharosClientError: Error, Sendable, Codable, Equatable {
    /// Explicit error surfaced when a vendor backend daemon is unreachable or restarted.
    /// In compliance with GOAL.md 16:18, messages are never silently dropped.
    case backendUnreachable(backend: String, reason: String)
    case sessionNotFound(String)
    case threadNotFound(String)
    case approvalNotFound(String)
    case connectionFailed(String)
    case operationFailed(String)

    private enum CodingKeys: String, CodingKey {
        case code, backend, reason, id, message
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let code = try container.decode(String.self, forKey: .code)
        switch code {
        case "backendUnreachable":
            let b = try container.decode(String.self, forKey: .backend)
            let r = try container.decode(String.self, forKey: .reason)
            self = .backendUnreachable(backend: b, reason: r)
        case "sessionNotFound":
            let id = try container.decode(String.self, forKey: .id)
            self = .sessionNotFound(id)
        case "threadNotFound":
            let id = try container.decode(String.self, forKey: .id)
            self = .threadNotFound(id)
        case "approvalNotFound":
            let id = try container.decode(String.self, forKey: .id)
            self = .approvalNotFound(id)
        case "connectionFailed":
            let msg = try container.decode(String.self, forKey: .message)
            self = .connectionFailed(msg)
        case "operationFailed":
            let msg = try container.decode(String.self, forKey: .message)
            self = .operationFailed(msg)
        default:
            throw DecodingError.dataCorruptedError(
                forKey: .code,
                in: container,
                debugDescription: "Unknown error code: \(code)"
            )
        }
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .backendUnreachable(let backend, let reason):
            try container.encode("backendUnreachable", forKey: .code)
            try container.encode(backend, forKey: .backend)
            try container.encode(reason, forKey: .reason)
        case .sessionNotFound(let id):
            try container.encode("sessionNotFound", forKey: .code)
            try container.encode(id, forKey: .id)
        case .threadNotFound(let id):
            try container.encode("threadNotFound", forKey: .code)
            try container.encode(id, forKey: .id)
        case .approvalNotFound(let id):
            try container.encode("approvalNotFound", forKey: .code)
            try container.encode(id, forKey: .id)
        case .connectionFailed(let message):
            try container.encode("connectionFailed", forKey: .code)
            try container.encode(message, forKey: .message)
        case .operationFailed(let message):
            try container.encode("operationFailed", forKey: .code)
            try container.encode(message, forKey: .message)
        }
    }
}

public struct SessionCommandResult: Sendable, Equatable {
    public let text: String
    public init(text: String) { self.text = text }
}

// MARK: - Backend health

/// `GET /health` payload of the Rust backend.
public struct BackendHealth: Sendable, Codable, Equatable {
    public let ok: Bool
    public let contractsVersion: String
    public let service: String

    public init(ok: Bool, contractsVersion: String, service: String) {
        self.ok = ok
        self.contractsVersion = contractsVersion
        self.service = service
    }
}

/// Outcome of probing the configured backend: either its health payload or the
/// explicit reason it could not be reached (never a silent "empty" success).
public enum BackendHealthProbe: Sendable, Equatable {
    case reachable(BackendHealth)
    case unreachable(reason: String)
}

/// Optional capability: report whether the configured API endpoint is a healthy
/// Pharos backend (used for the wrong-service diagnosis when another app answers at the configured URL).
public protocol BackendHealthReporting: Sendable {
    func probeBackend() async -> BackendHealthProbe
}

/// Pure guidance for a failed/suspicious backend probe.
///
/// Turns a probe into an actionable message naming the URL that was tried,
/// what answered there (if anything), and the `PHAROS_API_BASE_URL` override.
/// The Pharos API default is `http://127.0.0.1:18790`.
public enum PharosBackendDiagnostics {
    /// `nil` only when the endpoint is reachable, healthy, a Pharos service and
    /// speaking the contracts version this client was built against.
    public static func guidance(baseURL: URL, probe: BackendHealthProbe) -> String? {
        let url = baseURL.absoluteString
        let override = "PHAROS_API_BASE_URL"
        switch probe {
        case .unreachable(let reason):
            return "No Pharos backend answered at \(url) (\(reason)). The default Pharos API is http://127.0.0.1:18790; start pharos-web on this address or set \(override) to the backend's URL."
        case .reachable(let health):
            guard health.ok else {
                return "The service at \(url) (\(health.service)) reports an unhealthy Pharos backend (ok=false, contracts \(health.contractsVersion)). Check the backend logs, or set \(override) if this is not the instance you meant."
            }
            guard health.service.hasPrefix("pharos") else {
                return "The endpoint at \(url) reports itself as \"\(health.service)\", not Pharos. Set \(override) to the pharos-web address (default http://127.0.0.1:18790)."
            }
            guard health.contractsVersion == PharosAPIConfiguration.contractsVersion else {
                return "The Pharos backend at \(url) (\(health.service)) speaks contracts \(health.contractsVersion); this client expects \(PharosAPIConfiguration.contractsVersion). Update the client/backend or set \(override) to a matching backend."
            }
            return nil
        }
    }
}

/// Optional capability of a Host-backed client, separate from thread/project APIs.
public protocol HostSessionInventoryReporting: Sendable {
    func hostAgentInventory() async throws -> HostSessionInventoryStatus
}

public protocol HostSessionInventorySnapshotReporting: Sendable {
    func fetchHostSessionInventorySnapshot() async throws -> HostSessionInventorySnapshot
}

/// Host-local project UUID to checkout path; identity is supplied by the
/// authenticated peer transport, not by paths or machine display names.
public protocol HostProjectCheckoutReporting: Sendable {
    func fetchHostProjectCheckouts() async throws -> [UUID: String]
}

/// The unified versioned client service contract powering the Pharos desktop UI.
/// Pure presentation components communicate exclusively through this protocol.
public protocol PharosClientService: Sendable {
    func fetchSessions() async throws -> [ClientSessionSummary]
    func fetchSessionInventoryIssues() async -> [ClientSessionInventoryIssue]
    func fetchThreads() async throws -> [ClientThreadSummary]
    func supportsThreadSessionBinding() async -> Bool
    func threadSessionBindingCandidates() async -> [ClientSessionSummary]
    func bindThreadSession(threadId: String, sessionId: String, nickname: String) async throws
    func fetchProjects() async throws -> [ClientProjectSummary]
    func fetchHosts() async throws -> [ClientHostDescriptor]
    func fetchMachineUsage(machineId: String) async throws -> ClientMachineUsageSnapshot
    func fetchMachineUsage(machineId: String, refresh: Bool) async throws -> ClientMachineUsageSnapshot
    func fetchMachineSessions(machineId: String) async throws -> ClientMachineSessionsSnapshot
    func fetchSessionHistory(sessionId: String) async throws -> [CanonicalTurn]
    func fetchSessionConfiguration(sessionId: String) async throws -> ClientSessionConfiguration?
    func supportsSessionTextAttachments(sessionId: String) async -> Bool
    func setSessionConfiguration(sessionId: String, configId: String, value: String) async throws -> ClientSessionConfiguration
    func fetchSessionProgress(sessionId: String) async throws -> CanonicalSessionProgress?
    func fetchSessionApproval(sessionId: String) async throws -> CanonicalApprovalRequest?
    func fetchThreadMessages(threadId: String) async throws -> [ClientThreadMessage]
    func fetchMemberDetail(name: String) async throws -> ClientMemberDetail

    // 1:1 Session actions (live streaming, steering, approvals)
    func executeSessionCommand(sessionId: String, line: String) async throws -> SessionCommandResult?
    func sendSessionMessage(sessionId: String, text: String) async throws -> CanonicalTurn
    func sendSessionMessage(sessionId: String, text: String, files: [SessionFileUpload], requestId: String) async throws -> CanonicalTurn
    func steerSession(sessionId: String, text: String) async throws
    func stopSession(sessionId: String) async throws
    func reviveSession(sessionId: String) async throws
    func fetchSessionQueue(sessionId: String) async throws -> [ClientSessionQueueItem]
    func enqueueSessionPrompt(sessionId: String, text: String) async throws -> [ClientSessionQueueItem]
    func updateSessionQueueItem(
        sessionId: String,
        itemId: String,
        text: String?,
        action: ClientSessionQueueReorderAction?
    ) async throws -> [ClientSessionQueueItem]
    func deleteSessionQueueItem(sessionId: String, itemId: String) async throws -> [ClientSessionQueueItem]
    func drainSessionQueue(sessionId: String) async throws -> [ClientSessionQueueItem]
    func reconcileSessionQueueItem(sessionId: String, itemId: String, resolution: String) async throws -> [ClientSessionQueueItem]
    func recordSessionProviderHook(
        sessionId: String,
        provider: String?,
        event: String,
        note: String?
    ) async throws -> ClientProviderHookResult
    func fetchThreadKanbanCards(threadId: String) async throws -> [ClientThreadKanbanCard]
    func createThreadKanbanCard(
        threadId: String,
        title: String,
        status: String?,
        assigneeMemberId: String?,
        sessionId: String?,
        blockerReason: String?
    ) async throws -> ClientThreadKanbanCard
    func updateThreadKanbanCard(
        threadId: String,
        cardId: String,
        title: String?,
        status: String?,
        assigneeMemberId: String?,
        sessionId: String?,
        blockerReason: String?,
        position: Int?
    ) async throws -> ClientThreadKanbanCard
    func deleteThreadKanbanCard(threadId: String, cardId: String) async throws -> [ClientThreadKanbanCard]
    func dispatchThreadSuperAgent(
        threadId: String,
        objective: String,
        maxRounds: Int,
        tasks: [String]?
    ) async throws -> ClientSuperAgentDispatchResult
    func fetchSessionGitStatus(sessionId: String) async throws -> ClientSessionGitStatus
    func commitSessionGit(sessionId: String, message: String, stageAll: Bool) async throws -> ClientSessionGitCommitResult
    func pushSessionGit(sessionId: String, remote: String?, setUpstream: Bool) async throws -> ClientSessionGitPushResult
    func createSessionPullRequest(
        sessionId: String,
        title: String?,
        body: String?,
        baseBranch: String?,
        draft: Bool
    ) async throws -> ClientSessionGitPrResult
    func removeSessionWorktree(
        sessionId: String,
        force: Bool,
        deleteBranch: Bool
    ) async throws -> ClientSessionWorktreeRemoveResult
    func fetchSessionAttachments(sessionId: String) async throws -> [ClientAttachment]
    func fetchAttachment(attachmentId: String) async throws -> ClientAttachment
    func fetchAttachmentContent(attachmentId: String) async throws -> Data
    func resolveSessionApproval(sessionId: String, approvalId: String, decision: ApprovalDecision) async throws

    // Thread Roster actions (reliable delivery, fanout, receipts)
    func sendThreadMessage(threadId: String, text: String, idempotencyKey: String?) async throws -> ClientThreadMessage
    func unbindThreadSession(threadId: String, member: String) async throws
    func fetchThreadMembers(threadId: String) async throws -> [ClientMemberDetail]

    // Member administration
    func setMemberMode(name: String, mode: String) async throws
    func setMemberModel(name: String, model: String) async throws
    func setMemberAvatar(name: String, avatar: ClientAvatarInfo) async throws
    func stopMember(name: String) async throws
    func reviveMember(name: String) async throws

    /// Async stream of real-time client events.
    func events() -> AsyncStream<PharosClientEvent>
}

public extension PharosClientService {
    func sendThreadMessage(threadId: String, text: String) async throws -> ClientThreadMessage {
        try await sendThreadMessage(threadId: threadId, text: text, idempotencyKey: nil)
    }
}

public extension PharosClientService {
    func supportsThreadSessionBinding() async -> Bool { false }
    func threadSessionBindingCandidates() async -> [ClientSessionSummary] { [] }
    func bindThreadSession(threadId: String, sessionId: String, nickname: String) async throws {
        throw PharosClientError.operationFailed("Adding a Session to this Thread is unavailable")
    }
    func unbindThreadSession(threadId: String, member: String) async throws {
        throw PharosClientError.operationFailed("Unbinding a Session from this Thread is unavailable")
    }
    func fetchThreadMembers(threadId: String) async throws -> [ClientMemberDetail] {
        throw PharosClientError.operationFailed("Thread members are unavailable")
    }
    func supportsSessionTextAttachments(sessionId: String) async -> Bool { false }
    func sendSessionMessage(sessionId: String, text: String, files: [SessionFileUpload], requestId: String) async throws -> CanonicalTurn {
        guard files.isEmpty else { throw PharosClientError.operationFailed("Attachments are unavailable for this agent") }
        return try await sendSessionMessage(sessionId: sessionId, text: text)
    }
    func fetchSessionConfiguration(sessionId: String) async throws -> ClientSessionConfiguration? { nil }
    func setSessionConfiguration(sessionId: String, configId: String, value: String) async throws -> ClientSessionConfiguration {
        throw PharosClientError.operationFailed("Session configuration is unavailable")
    }
    func stopSession(sessionId: String) async throws {
        throw PharosClientError.operationFailed("Stopping this Session is unavailable")
    }
    func reviveSession(sessionId: String) async throws {
        throw PharosClientError.operationFailed("Reviving this Session is unavailable")
    }
    func fetchSessionQueue(sessionId: String) async throws -> [ClientSessionQueueItem] { [] }
    func enqueueSessionPrompt(sessionId: String, text: String) async throws -> [ClientSessionQueueItem] {
        throw PharosClientError.operationFailed("Session queue is unavailable")
    }
    func updateSessionQueueItem(
        sessionId: String,
        itemId: String,
        text: String? = nil,
        action: ClientSessionQueueReorderAction? = nil
    ) async throws -> [ClientSessionQueueItem] {
        throw PharosClientError.operationFailed("Session queue is unavailable")
    }
    func deleteSessionQueueItem(sessionId: String, itemId: String) async throws -> [ClientSessionQueueItem] {
        throw PharosClientError.operationFailed("Session queue is unavailable")
    }
    func drainSessionQueue(sessionId: String) async throws -> [ClientSessionQueueItem] {
        throw PharosClientError.operationFailed("Session queue is unavailable")
    }
    func reconcileSessionQueueItem(sessionId: String, itemId: String, resolution: String) async throws -> [ClientSessionQueueItem] {
        throw PharosClientError.operationFailed("Queue reconciliation is unavailable")
    }
    func recordSessionProviderHook(
        sessionId: String,
        provider: String? = nil,
        event: String,
        note: String? = nil
    ) async throws -> ClientProviderHookResult {
        throw PharosClientError.operationFailed("Provider hooks are unavailable")
    }
    func fetchThreadKanbanCards(threadId: String) async throws -> [ClientThreadKanbanCard] { [] }
    func createThreadKanbanCard(
        threadId: String,
        title: String,
        status: String? = nil,
        assigneeMemberId: String? = nil,
        sessionId: String? = nil,
        blockerReason: String? = nil
    ) async throws -> ClientThreadKanbanCard {
        throw PharosClientError.operationFailed("Thread kanban board is unavailable")
    }
    func updateThreadKanbanCard(
        threadId: String,
        cardId: String,
        title: String? = nil,
        status: String? = nil,
        assigneeMemberId: String? = nil,
        sessionId: String? = nil,
        blockerReason: String? = nil,
        position: Int? = nil
    ) async throws -> ClientThreadKanbanCard {
        throw PharosClientError.operationFailed("Thread kanban board is unavailable")
    }
    func deleteThreadKanbanCard(threadId: String, cardId: String) async throws -> [ClientThreadKanbanCard] {
        throw PharosClientError.operationFailed("Thread kanban board is unavailable")
    }
    func dispatchThreadSuperAgent(
        threadId: String,
        objective: String,
        maxRounds: Int = 2,
        tasks: [String]? = nil
    ) async throws -> ClientSuperAgentDispatchResult {
        throw PharosClientError.operationFailed("Thread SuperAgent dispatch is unavailable")
    }
    func fetchSessionGitStatus(sessionId: String) async throws -> ClientSessionGitStatus {
        throw PharosClientError.operationFailed("Session git status is unavailable")
    }
    func commitSessionGit(
        sessionId: String,
        message: String,
        stageAll: Bool = true
    ) async throws -> ClientSessionGitCommitResult {
        throw PharosClientError.operationFailed("Session git commit is unavailable")
    }
    func pushSessionGit(
        sessionId: String,
        remote: String? = nil,
        setUpstream: Bool = true
    ) async throws -> ClientSessionGitPushResult {
        throw PharosClientError.operationFailed("Session git push is unavailable")
    }
    func createSessionPullRequest(
        sessionId: String,
        title: String? = nil,
        body: String? = nil,
        baseBranch: String? = nil,
        draft: Bool = false
    ) async throws -> ClientSessionGitPrResult {
        throw PharosClientError.operationFailed("Session pull requests are unavailable")
    }
    func removeSessionWorktree(
        sessionId: String,
        force: Bool = false,
        deleteBranch: Bool = false
    ) async throws -> ClientSessionWorktreeRemoveResult {
        throw PharosClientError.operationFailed("Worktree cleanup is unavailable")
    }
    func fetchSessionAttachments(sessionId: String) async throws -> [ClientAttachment] {
        throw PharosClientError.operationFailed("Session attachments are unavailable")
    }
    func fetchAttachment(attachmentId: String) async throws -> ClientAttachment {
        throw PharosClientError.operationFailed("Attachment metadata is unavailable")
    }
    func fetchAttachmentContent(attachmentId: String) async throws -> Data {
        throw PharosClientError.operationFailed("Attachment content is unavailable")
    }
    func fetchSessionInventoryIssues() async -> [ClientSessionInventoryIssue] { [] }
    func fetchHosts() async throws -> [ClientHostDescriptor] { [] }
    func fetchMachineUsage(machineId: String, refresh: Bool) async throws -> ClientMachineUsageSnapshot {
        try await fetchMachineUsage(machineId: machineId)
    }
    func fetchMachineUsage(machineId: String) async throws -> ClientMachineUsageSnapshot {
        ClientMachineUsageSnapshot(
            machineId: machineId,
            displayName: machineId,
            reachable: true,
            updatedAt: ISO8601DateFormatter().string(from: Date()),
            providers: []
        )
    }
    func fetchMachineSessions(machineId: String) async throws -> ClientMachineSessionsSnapshot {
        let all = (try? await fetchSessions()) ?? []
        return ClientMachineSessionsSnapshot(
            machineId: machineId,
            inventoryStale: false,
            staleProviders: [],
            sessions: all.filter { $0.machineId == machineId }
        )
    }
    func executeSessionCommand(sessionId: String, line: String) async throws -> SessionCommandResult? {
        throw PharosClientError.operationFailed(
            "Session commands are unavailable: the Rust API exposes no command endpoint"
        )
    }
    func fetchSessionProgress(sessionId: String) async throws -> CanonicalSessionProgress? { nil }
    func fetchSessionApproval(sessionId: String) async throws -> CanonicalApprovalRequest? { nil }
}
