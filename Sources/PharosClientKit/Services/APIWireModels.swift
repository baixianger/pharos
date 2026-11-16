import Foundation

/// Wire DTOs mirroring `pharos-api` CONTRACTS_VERSION 0.1.0 JSON (camelCase).
/// Mapped into the richer ClientKit presentation models used by SwiftUI.

struct APIErrorBody: Decodable, Sendable {
    let error: APIPharosError
    let contractsVersion: String?
}

struct APIPharosError: Decodable, Sendable {
    let code: String?
    let backend: String?
    let reason: String?
    let id: String?
    let message: String?

    func asClientError(fallback: String) -> PharosClientError {
        switch code {
        case "backendUnreachable":
            return .backendUnreachable(backend: backend ?? "unknown", reason: reason ?? fallback)
        case "sessionNotFound":
            return .sessionNotFound(id ?? fallback)
        case "threadNotFound":
            return .threadNotFound(id ?? fallback)
        case "approvalNotFound":
            return .approvalNotFound(id ?? fallback)
        case "connectionFailed":
            return .connectionFailed(message ?? fallback)
        case "operationFailed", "invalidRequest", "conflict":
            return .operationFailed(message ?? fallback)
        default:
            return .operationFailed(message ?? fallback)
        }
    }
}

struct APIHealthResponse: Decodable, Sendable {
    let ok: Bool
    let contractsVersion: String
    let service: String
}

struct APISessionSummary: Decodable, Sendable {
    let sessionId: String
    let machineId: String
    let agentType: String
    let workspacePath: String
    let title: String
    let status: String
    let latestMessagePreview: String?
    let updatedAt: String
    let avatarSeed: String
    let inventoryStale: Bool?
    let connectionRoute: String?
    let archived: Bool?
    let archivedAt: String?
    let provenance: String?
    let nativeId: String?
    let resumeCommand: String?

    func asClient() -> ClientSessionSummary {
        ClientSessionSummary(
            sessionId: sessionId,
            machineId: machineId,
            agentType: agentType,
            workspacePath: workspacePath,
            title: title,
            status: SessionActivityStatus(apiValue: status),
            latestMessagePreview: latestMessagePreview,
            updatedAt: APIDate.parse(updatedAt),
            avatarSeed: avatarSeed,
            inventoryStale: inventoryStale,
            connectionRoute: connectionRoute,
            archived: archived ?? false,
            archivedAt: archivedAt,
            provenance: provenance,
            nativeId: nativeId,
            resumeCommand: resumeCommand
        )
    }
}

struct APIAgentPresence: Decodable, Sendable {
    let provider: String
    let installed: Bool
    let version: String?
    let loggedIn: Bool
    let authMethod: String?
    let capabilities: [String]?
    let probe: String
    let detail: String?

    func asClient() -> ClientAgentPresence {
        ClientAgentPresence(
            provider: provider,
            installed: installed,
            version: version,
            loggedIn: loggedIn,
            authMethod: authMethod,
            capabilities: capabilities ?? [],
            probe: probe,
            detail: detail
        )
    }
}

struct APIHostDescriptor: Decodable, Sendable {
    let hostId: String
    let displayName: String
    let hostname: String?
    let platform: String?
    let arch: String?
    let roles: [String]?
    let reachable: Bool
    let lastSeenAt: String?
    let isThisHost: Bool?
    let agents: [APIAgentPresence]?

    func asClient() -> ClientHostDescriptor {
        ClientHostDescriptor(
            hostId: hostId,
            displayName: displayName,
            hostname: hostname,
            platform: platform,
            arch: arch,
            roles: roles ?? [],
            reachable: reachable,
            lastSeenAt: lastSeenAt,
            isThisHost: isThisHost ?? false,
            agents: (agents ?? []).map { $0.asClient() }
        )
    }
}

struct APIHostsResponse: Decodable, Sendable {
    let hosts: [APIHostDescriptor]
}

struct APIMachineUsageWindow: Decodable, Sendable {
    let label: String
    let group: String?
    let usedPercent: Double
    let resetsAt: String?

    func asClient() -> ClientMachineUsageWindow {
        ClientMachineUsageWindow(
            label: label,
            group: group,
            usedPercent: usedPercent,
            resetsAt: resetsAt
        )
    }
}

struct APIMachineProviderUsage: Decodable, Sendable {
    let id: String
    let name: String
    let accountLabel: String?
    let plan: String?
    let installed: Bool
    let loggedIn: Bool
    let status: String
    let windows: [APIMachineUsageWindow]?
    let sessionCount: Int?
    let tokensUsed: UInt64?
    let error: String?

    func asClient() -> ClientMachineProviderUsage {
        ClientMachineProviderUsage(
            id: id,
            name: name,
            accountLabel: accountLabel,
            plan: plan,
            installed: installed,
            loggedIn: loggedIn,
            status: status,
            windows: (windows ?? []).map { $0.asClient() },
            sessionCount: sessionCount ?? 0,
            tokensUsed: tokensUsed,
            error: error
        )
    }
}

struct APIMachineSystemMetrics: Decodable, Sendable {
    let cpuPercent: Double?
    let gpuPercent: Double?
    let memoryUsedBytes: UInt64?
    let memoryTotalBytes: UInt64?
    let memoryPercent: Double?
    let diskUsedBytes: UInt64?
    let diskTotalBytes: UInt64?
    let diskPercent: Double?
    let sampledAt: String

    func asClient() -> ClientMachineSystemMetrics {
        ClientMachineSystemMetrics(
            cpuPercent: cpuPercent,
            gpuPercent: gpuPercent,
            memoryUsedBytes: memoryUsedBytes,
            memoryTotalBytes: memoryTotalBytes,
            memoryPercent: memoryPercent,
            diskUsedBytes: diskUsedBytes,
            diskTotalBytes: diskTotalBytes,
            diskPercent: diskPercent,
            sampledAt: sampledAt
        )
    }
}

struct APIMachineUsageSnapshot: Decodable, Sendable {
    let machineId: String
    let displayName: String
    let reachable: Bool
    let updatedAt: String
    let providers: [APIMachineProviderUsage]?
    let systemMetrics: APIMachineSystemMetrics?

    func asClient() -> ClientMachineUsageSnapshot {
        ClientMachineUsageSnapshot(
            machineId: machineId,
            displayName: displayName,
            reachable: reachable,
            updatedAt: updatedAt,
            providers: (providers ?? []).map { $0.asClient() },
            systemMetrics: systemMetrics?.asClient()
        )
    }
}

struct APIMachineSessionsResponse: Decodable, Sendable {
    let machineId: String
    let inventoryStale: Bool?
    let staleProviders: [String]?
    let sessions: [APISessionSummary]

    func asClient() -> ClientMachineSessionsSnapshot {
        ClientMachineSessionsSnapshot(
            machineId: machineId,
            inventoryStale: inventoryStale ?? false,
            staleProviders: staleProviders ?? [],
            sessions: sessions.map { $0.asClient() }
        )
    }
}

struct APIThreadSummary: Decodable, Sendable {
    let threadId: String
    let title: String
    let memberIds: [String]
    let unreadCount: UInt32
    let lastActivityAt: String

    func asClient() -> ClientThreadSummary {
        ClientThreadSummary(
            threadId: threadId,
            title: title,
            memberIds: memberIds,
            unreadCount: Int(unreadCount),
            lastActivityAt: APIDate.parse(lastActivityAt)
        )
    }
}

struct APIProjectSummary: Decodable, Sendable {
    let projectId: String?
    let projectPath: String
    let name: String
    let trackedDevices: [String]
    let activeSessionsCount: UInt32
    let relatedSessionIds: [String]?

    func asClient() -> ClientProjectSummary {
        ClientProjectSummary(
            projectPath: projectPath,
            name: name,
            trackedDevices: trackedDevices,
            activeSessionsCount: Int(activeSessionsCount), projectId: projectId, relatedSessionIds: relatedSessionIds
        )
    }
}

struct APIThreadMessage: Decodable, Sendable {
    let id: String
    let threadId: String
    let senderId: String
    let senderName: String
    let senderAvatarSeed: String?
    let text: String
    let timestamp: String
    let receipt: String
    let targetMemberIds: [String]?
    let replyTo: APIThreadReply?

    func asClient() -> ClientThreadMessage {
        ClientThreadMessage(
            id: id,
            threadId: threadId,
            senderId: senderId,
            senderName: senderName,
            senderAvatarSeed: senderAvatarSeed,
            text: text,
            timestamp: APIDate.parse(timestamp),
            receipt: DeliveryReceiptState(apiValue: receipt),
            replyTo: replyTo.map { ClientThreadReply(messageId: $0.messageId, senderName: $0.senderName, preview: $0.preview) }
        )
    }
}

struct APIThreadReply: Decodable, Sendable {
    let messageId: String
    let senderName: String
    let preview: String
}

/// Compact turn DTO from pharos-api (assistantText[], no full block tree yet).
struct APICanonicalTurn: Decodable, Sendable {
    let turnId: String
    let sessionId: String
    let turnNumber: UInt32
    let status: String
    let createdAt: String
    let completedAt: String?
    let assistantText: [String]?

    func asClient() -> CanonicalTurn {
        let texts = assistantText ?? []
        let blocks: [CanonicalBlock] = texts.enumerated().map { index, text in
            CanonicalBlock(blockId: "\(turnId)-a\(index)", kind: .assistantText(text))
        }
        let steps: [CanonicalStep]
        if blocks.isEmpty {
            steps = []
        } else {
            steps = [
                CanonicalStep(
                    stepId: "\(turnId)-step1",
                    stepNumber: 1,
                    status: .completed,
                    blocks: blocks
                ),
            ]
        }
        return CanonicalTurn(
            turnId: turnId,
            sessionId: sessionId,
            turnNumber: Int(turnNumber),
            status: TurnStatus(apiValue: status),
            createdAt: APIDate.parse(createdAt),
            completedAt: completedAt.map(APIDate.parse),
            steps: steps
        )
    }
}

struct APIApprovalRequest: Decodable, Sendable {
    let approvalId: String
    let sessionId: String
    let kind: APIApprovalKind
    let availableChoices: [String]?

    func asClient() -> CanonicalApprovalRequest {
        CanonicalApprovalRequest(
            approvalId: approvalId,
            sessionId: sessionId,
            kind: kind.asClient(),
            availableChoices: availableChoices.map { $0.compactMap { value in
                switch value {
                case "allowedOnce": return .allowedOnce
                case "allowedAlways": return .allowedAlways
                default: return ApprovalChoice(rawValue: value)
                }
            } }
        )
    }
}

struct APIApprovalKind: Decodable, Sendable {
    let type: String
    let toolName: String?
    let params: [String: JSONValue]?
    let explanation: String?
    let intent: String?
    let questions: [APIQuestionOption]?

    func asClient() -> ApprovalKind {
        switch type {
        case "toolPermission":
            return .toolPermission(
                toolName: toolName ?? "tool",
                params: params ?? [:],
                explanation: explanation
            )
        case "structuredQuestionnaire":
            return .structuredQuestionnaire(
                intent: intent ?? "questionnaire",
                questions: (questions ?? []).map { $0.asClient() }
            )
        default:
            return .toolPermission(toolName: type, params: [:], explanation: explanation)
        }
    }
}

struct APIQuestionOption: Decodable, Sendable {
    let id: String
    let question: String
    let options: [String]
    let isMultiSelect: Bool

    func asClient() -> CanonicalQuestionOption {
        CanonicalQuestionOption(
            id: id,
            question: question,
            options: options,
            isMultiSelect: isMultiSelect
        )
    }
}

enum APIDate {
    static func parse(_ raw: String) -> Date {
        let withFractional = ISO8601DateFormatter()
        withFractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let date = withFractional.date(from: raw) {
            return date
        }
        let basic = ISO8601DateFormatter()
        basic.formatOptions = [.withInternetDateTime]
        return basic.date(from: raw) ?? Date()
    }
}

// MARK: - Wave-2 web endpoints (docs/2026-11-11_web-endpoints-api.md)

/// `GET/PATCH /api/v1/sessions/{id}/config` response.
struct APISessionConfig: Decodable, Sendable {
    struct Mode: Decodable, Sendable {
        let value: String
        let name: String
    }

    struct Capabilities: Decodable, Sendable {
        let attachments: Bool
        let commands: Bool
        let stop: Bool
        let revive: Bool
    }

    let sessionId: String
    let supported: Bool
    let supportedFields: [String]
    let model: String?
    let mode: String?
    let models: [String]
    let modes: [Mode]
    let capabilities: Capabilities
    let readonly: Bool

    private enum CodingKeys: String, CodingKey {
        case sessionId, supported, supportedFields, model, mode, models, modes, capabilities, readonly
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        sessionId = try container.decodeIfPresent(String.self, forKey: .sessionId) ?? ""
        supported = try container.decodeIfPresent(Bool.self, forKey: .supported) ?? false
        supportedFields = try container.decodeIfPresent([String].self, forKey: .supportedFields) ?? []
        model = try container.decodeIfPresent(String.self, forKey: .model)
        mode = try container.decodeIfPresent(String.self, forKey: .mode)
        models = try container.decodeIfPresent([String].self, forKey: .models) ?? []
        modes = try container.decodeIfPresent([Mode].self, forKey: .modes) ?? []
        capabilities = try container.decodeIfPresent(Capabilities.self, forKey: .capabilities)
            ?? Capabilities(attachments: false, commands: false, stop: false, revive: false)
        readonly = try container.decodeIfPresent(Bool.self, forKey: .readonly) ?? true
    }

    func asClient() -> ClientSessionConfiguration {
        ClientSessionConfiguration(
            sessionId: sessionId,
            supported: supported,
            supportedFields: supportedFields,
            model: model,
            mode: mode,
            models: models,
            modes: modes.map { ClientSessionConfiguration.Mode(value: $0.value, name: $0.name) },
            capabilities: ClientSessionConfiguration.Capabilities(
                attachments: capabilities.attachments,
                commands: capabilities.commands,
                stop: capabilities.stop,
                revive: capabilities.revive
            ),
            readonly: readonly
        )
    }
}

/// `POST /api/v1/sessions/{id}/stop|revive` response (decoded but not required).
struct APISessionLifecycleResponse: Decodable, Sendable {
    let ok: Bool?
    let sessionId: String?
    let status: String?
}

/// `GET/PATCH /api/v1/members/{id}` and `PUT /members/{id}/avatar` response.
struct APIMemberSettingsView: Decodable, Sendable {
    struct Avatar: Decodable, Sendable {
        let avatarId: String?
        let contentType: String?
        let sizeBytes: Int?
        let sha256: String?
    }

    let memberId: String?
    let displayName: String?
    let model: String?
    let mode: String?
    let avatarShape: String?
    let avatarColor: String?
    let avatar: Avatar?
}

/// `GET /api/v1/threads/{id}/members` one member.
struct APIThreadMember: Decodable, Sendable {
    let memberId: String
    let nick: String?
    let agentType: String?
    let machineId: String?
    let status: String?
    let sessionId: String?
    let settings: APIMemberSettingsView?

    func asClient() -> ClientMemberDetail {
        let name = nick ?? memberId
        let displayName = settings?.displayName
        return ClientMemberDetail(
            name: name,
            agent: agentType ?? "",
            machine: machineId ?? "",
            model: settings?.model ?? "",
            mode: settings?.mode ?? "",
            status: status ?? "",
            tmuxSession: nil,
            avatarSeed: displayName ?? nick ?? memberId,
            displayName: displayName,
            avatarShape: settings?.avatarShape,
            avatarColor: settings?.avatarColor,
            sessionId: sessionId
        )
    }
}

/// One attachment metadata item (`POST` upload / `GET` attachment/list).
struct APIAttachment: Decodable, Sendable {
    let attachmentId: String
    let sessionId: String
    let filename: String
    let contentType: String
    let sizeBytes: Int
    let sha256: String
    let createdAt: String

    func asClient() -> ClientAttachment {
        ClientAttachment(
            attachmentId: attachmentId,
            sessionId: sessionId,
            filename: filename,
            contentType: contentType,
            sizeBytes: sizeBytes,
            sha256: sha256,
            createdAt: APIDate.parse(createdAt)
        )
    }
}

/// `GET /api/v1/sessions/{id}/attachments` response.
struct APIAttachmentListResponse: Decodable, Sendable {
    let attachments: [APIAttachment]
}

/// `POST /api/v1/sessions/{id}/attachments` request body.
struct APIUploadAttachmentRequest: Encodable, Sendable {
    let filename: String
    let contentType: String
    let dataBase64: String
}

/// `POST /api/v1/sessions/{id}/messages` body superset with `attachmentIds`.
struct APISendSessionMessageWithAttachmentsRequest: Encodable, Sendable {
    let text: String
    let requestId: String?
    let attachmentIds: [String]
}

/// `PUT /api/v1/threads/{id}/bindings/{member}` body.
struct APIBindThreadSessionRequest: Encodable, Sendable {
    let sessionId: String
}

/// `GET /api/v1/approvals?state=pending` snapshot response.
struct APIApprovalListResponse: Decodable, Sendable {
    /// Flat pending-approval items carry more fields (`state`, `createdAt`,
    /// `expiresAt`); they are ignored by this DTO.
    let approvals: [APIApprovalRequest]
}

/// `POST /api/v1/sessions/{id}/approval` questionnaire answer item.
struct APIQuestionnaireAnswer: Encodable, Sendable, Equatable {
    let questionId: String
    let selected: [String]
    let text: String?
}

/// `PUT /api/v1/members/{id}/avatar` body.
struct APIUploadAvatarRequest: Encodable, Sendable {
    let contentType: String
    let dataBase64: String
}

/// Queue item DTO inside `GET/POST/PATCH/DELETE /api/v1/sessions/{id}/queue*`.
struct APISessionQueueItem: Decodable, Sendable {
    let itemId: String
    let sessionId: String
    let text: String
    let position: Int
    let createdAtMs: Int64
    let updatedAtMs: Int64
    let state: String?

    func asClient() -> ClientSessionQueueItem {
        ClientSessionQueueItem(
            itemId: itemId,
            sessionId: sessionId,
            text: text,
            position: position,
            createdAtMs: createdAtMs,
            updatedAtMs: updatedAtMs,
            state: state
        )
    }
}

struct APISessionQueueListResponse: Decodable, Sendable {
    let sessionId: String
    let items: [APISessionQueueItem]
}

struct APIEnqueueSessionPromptRequest: Encodable, Sendable {
    let text: String
}

struct APIPatchSessionQueueItemRequest: Encodable, Sendable {
    let text: String?
    let action: String?
}

struct APIProviderHookRequest: Encodable, Sendable {
    let provider: String?
    let event: String
    let note: String?
}

struct APIProviderHookResponse: Decodable, Sendable {
    let sessionId: String
    let provider: String?
    let event: String
    let status: String
    let session: APISessionSummary

    func asClient() -> ClientProviderHookResult {
        ClientProviderHookResult(
            sessionId: sessionId,
            provider: provider,
            event: event,
            status: SessionActivityStatus(apiValue: status),
            session: session.asClient()
        )
    }
}

struct APIThreadKanbanCard: Decodable, Sendable {
    let cardId: String
    let threadId: String
    let title: String
    let status: String
    let assigneeMemberId: String?
    let sessionId: String?
    let blockerReason: String?
    let position: Int
    let createdAtMs: Int64
    let updatedAtMs: Int64

    func asClient() -> ClientThreadKanbanCard {
        ClientThreadKanbanCard(
            cardId: cardId,
            threadId: threadId,
            title: title,
            status: status,
            assigneeMemberId: assigneeMemberId,
            sessionId: sessionId,
            blockerReason: blockerReason,
            position: position,
            createdAtMs: createdAtMs,
            updatedAtMs: updatedAtMs
        )
    }
}

struct APIThreadKanbanBoardResponse: Decodable, Sendable {
    let threadId: String
    let cards: [APIThreadKanbanCard]
}

struct APICreateThreadKanbanCardRequest: Encodable, Sendable {
    let title: String
    let status: String?
    let assigneeMemberId: String?
    let sessionId: String?
    let blockerReason: String?
}

struct APIUpdateThreadKanbanCardRequest: Encodable, Sendable {
    let title: String?
    let status: String?
    let assigneeMemberId: String?
    let sessionId: String?
    let blockerReason: String?
    let position: Int?
}

struct APISuperAgentDispatchRequest: Encodable, Sendable {
    let objective: String
    let maxRounds: Int
    let tasks: [String]?
}

struct APISuperAgentDispatchResponse: Decodable, Sendable {
    let threadId: String
    let objective: String
    let maxRounds: Int
    let roundsExecuted: Int
    let summaryMessageId: String
    let cards: [APIThreadKanbanCard]

    func asClient() -> ClientSuperAgentDispatchResult {
        ClientSuperAgentDispatchResult(
            threadId: threadId,
            objective: objective,
            maxRounds: maxRounds,
            roundsExecuted: roundsExecuted,
            summaryMessageId: summaryMessageId,
            cards: cards.map { $0.asClient() }
        )
    }
}

struct APISessionGitStatus: Decodable, Sendable {
    let workspacePath: String
    let isGitRepo: Bool
    let isLinkedWorktree: Bool
    let mainRepositoryRoot: String?
    let branch: String?
    let baseBranch: String?
    let headSha: String?
    let upstream: String?
    let ahead: Int
    let behind: Int
    let stagedCount: Int
    let modifiedCount: Int
    let untrackedCount: Int
    let dirty: Bool
    let remoteUrl: String?
    let ghAvailable: Bool
    let compareUrl: String?

    func asClient() -> ClientSessionGitStatus {
        ClientSessionGitStatus(
            workspacePath: workspacePath,
            isGitRepo: isGitRepo,
            isLinkedWorktree: isLinkedWorktree,
            mainRepositoryRoot: mainRepositoryRoot,
            branch: branch,
            baseBranch: baseBranch,
            headSha: headSha,
            upstream: upstream,
            ahead: ahead,
            behind: behind,
            stagedCount: stagedCount,
            modifiedCount: modifiedCount,
            untrackedCount: untrackedCount,
            dirty: dirty,
            remoteUrl: remoteUrl,
            ghAvailable: ghAvailable,
            compareUrl: compareUrl
        )
    }
}

struct APISessionGitCommitRequest: Encodable, Sendable {
    let message: String
    let stageAll: Bool
}

struct APISessionGitCommitResponse: Decodable, Sendable {
    let ok: Bool
    let commitSha: String?
    let branch: String?
    let message: String

    func asClient() -> ClientSessionGitCommitResult {
        ClientSessionGitCommitResult(ok: ok, commitSha: commitSha, branch: branch, message: message)
    }
}

struct APISessionGitPushRequest: Encodable, Sendable {
    let remote: String?
    let setUpstream: Bool
}

struct APISessionGitPushResponse: Decodable, Sendable {
    let ok: Bool
    let remote: String
    let branch: String

    func asClient() -> ClientSessionGitPushResult {
        ClientSessionGitPushResult(ok: ok, remote: remote, branch: branch)
    }
}

struct APISessionGitPrRequest: Encodable, Sendable {
    let title: String?
    let body: String?
    let baseBranch: String?
    let draft: Bool
}

struct APISessionGitPrResponse: Decodable, Sendable {
    let ok: Bool
    let created: Bool
    let method: String
    let url: String?
    let compareUrl: String?
    let detail: String?

    func asClient() -> ClientSessionGitPrResult {
        ClientSessionGitPrResult(
            ok: ok,
            created: created,
            method: method,
            url: url,
            compareUrl: compareUrl,
            detail: detail
        )
    }
}

struct APISessionWorktreeDeleteResponse: Decodable, Sendable {
    let ok: Bool
    let removedPath: String
    let branch: String?
    let branchDeleted: Bool

    func asClient() -> ClientSessionWorktreeRemoveResult {
        ClientSessionWorktreeRemoveResult(
            ok: ok,
            removedPath: removedPath,
            branch: branch,
            branchDeleted: branchDeleted
        )
    }
}

extension SessionActivityStatus {
    init(apiValue: String) {
        switch apiValue {
        case "idle": self = .idle
        case "working": self = .working
        case "needs_human": self = .needsHuman
        case "stopped": self = .stopped
        default: self = .unknown
        }
    }
}

extension TurnStatus {
    init(apiValue: String) {
        switch apiValue {
        case "in_progress": self = .inProgress
        case "completed": self = .completed
        case "failed": self = .failed
        case "cancelled": self = .cancelled
        case "needs_human": self = .needsHuman
        default: self = .completed
        }
    }
}

extension DeliveryReceiptState {
    init(apiValue: String) {
        switch apiValue {
        case "pending": self = .pending
        case "delivered": self = .delivered
        case "consumed": self = .consumed
        case "unverified_fallback": self = .unverifiedFallback
        default: self = .pending
        }
    }
}

extension ApprovalChoice {
    /// pharos-api `ApprovalDecision` serializes as camelCase variant names.
    var apiDecisionValue: String? {
        switch self {
        case .allowedOnce: return "allowedOnce"
        case .allowedAlways: return "allowedAlways"
        case .rejected: return "rejected"
        case .cancelled: return "cancelled"
        }
    }
}
