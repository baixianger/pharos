import Foundation

/// Per-agent CLI presence on a mesh host (mirrors `AgentPresence` in `pharos-protocol`).
public struct ClientAgentPresence: Sendable, Codable, Equatable {
    public let provider: String
    public let installed: Bool
    public let version: String?
    public let loggedIn: Bool
    public let authMethod: String?
    public let capabilities: [String]
    public let probe: String
    public let detail: String?

    public init(
        provider: String,
        installed: Bool,
        version: String? = nil,
        loggedIn: Bool,
        authMethod: String? = nil,
        capabilities: [String] = [],
        probe: String,
        detail: String? = nil
    ) {
        self.provider = provider
        self.installed = installed
        self.version = version
        self.loggedIn = loggedIn
        self.authMethod = authMethod
        self.capabilities = capabilities
        self.probe = probe
        self.detail = detail
    }
}

/// Mesh host descriptor returned by `GET /api/v1/hosts`.
public struct ClientHostDescriptor: Sendable, Codable, Equatable, Identifiable {
    public var id: String { hostId }
    public let hostId: String
    public let displayName: String
    public let hostname: String?
    public let platform: String?
    public let arch: String?
    public let roles: [String]
    public let reachable: Bool
    public let lastSeenAt: String?
    public let isThisHost: Bool
    public let agents: [ClientAgentPresence]

    public init(
        hostId: String,
        displayName: String,
        hostname: String? = nil,
        platform: String? = nil,
        arch: String? = nil,
        roles: [String] = [],
        reachable: Bool = true,
        lastSeenAt: String? = nil,
        isThisHost: Bool = false,
        agents: [ClientAgentPresence] = []
    ) {
        self.hostId = hostId
        self.displayName = displayName
        self.hostname = hostname
        self.platform = platform
        self.arch = arch
        self.roles = roles
        self.reachable = reachable
        self.lastSeenAt = lastSeenAt
        self.isThisHost = isThisHost
        self.agents = agents
    }
}

/// Quota window inside `GET /api/v1/machines/{hostId}/usage`.
public struct ClientMachineUsageWindow: Sendable, Codable, Equatable {
    public let label: String
    public let group: String?
    public let usedPercent: Double
    public let resetsAt: String?

    public init(
        label: String,
        group: String? = nil,
        usedPercent: Double,
        resetsAt: String? = nil
    ) {
        self.label = label
        self.group = group
        self.usedPercent = usedPercent
        self.resetsAt = resetsAt
    }

    public func asQuotaWindow() -> QuotaWindow {
        QuotaWindow(
            label: label,
            group: group,
            usedPercent: usedPercent,
            resetsAt: parseQuotaISO8601Date(resetsAt)
        )
    }
}

/// Per-platform account usage on a specific machine (never contains raw credentials).
public struct ClientMachineProviderUsage: Sendable, Codable, Equatable, Identifiable {
    public let id: String
    public let name: String
    public let accountLabel: String?
    public let plan: String?
    public let installed: Bool
    public let loggedIn: Bool
    public let status: String
    public let windows: [ClientMachineUsageWindow]
    public let sessionCount: Int
    public let tokensUsed: UInt64?
    public let error: String?

    public init(
        id: String,
        name: String,
        accountLabel: String? = nil,
        plan: String? = nil,
        installed: Bool,
        loggedIn: Bool,
        status: String,
        windows: [ClientMachineUsageWindow] = [],
        sessionCount: Int = 0,
        tokensUsed: UInt64? = nil,
        error: String? = nil
    ) {
        self.id = id
        self.name = name
        self.accountLabel = accountLabel
        self.plan = plan
        self.installed = installed
        self.loggedIn = loggedIn
        self.status = status
        self.windows = windows
        self.sessionCount = sessionCount
        self.tokensUsed = tokensUsed
        self.error = error
    }

    public func asQuotaProvider() -> QuotaProvider {
        QuotaProvider(
            id: id,
            name: name,
            accountLabel: accountLabel,
            plan: plan,
            windows: windows.map { $0.asQuotaWindow() },
            sessionCount: sessionCount,
            tokensUsed: tokensUsed,
            error: error
        )
    }
}

/// Passively sampled local hardware utilization metrics for one host (`GET /api/v1/machines/{hostId}/usage`).
public struct ClientMachineSystemMetrics: Sendable, Codable, Equatable {
    public let cpuPercent: Double?
    public let gpuPercent: Double?
    public let memoryUsedBytes: UInt64?
    public let memoryTotalBytes: UInt64?
    public let memoryPercent: Double?
    public let diskUsedBytes: UInt64?
    public let diskTotalBytes: UInt64?
    public let diskPercent: Double?
    public let sampledAt: String

    public init(
        cpuPercent: Double? = nil,
        gpuPercent: Double? = nil,
        memoryUsedBytes: UInt64? = nil,
        memoryTotalBytes: UInt64? = nil,
        memoryPercent: Double? = nil,
        diskUsedBytes: UInt64? = nil,
        diskTotalBytes: UInt64? = nil,
        diskPercent: Double? = nil,
        sampledAt: String
    ) {
        self.cpuPercent = cpuPercent
        self.gpuPercent = gpuPercent
        self.memoryUsedBytes = memoryUsedBytes
        self.memoryTotalBytes = memoryTotalBytes
        self.memoryPercent = memoryPercent
        self.diskUsedBytes = diskUsedBytes
        self.diskTotalBytes = diskTotalBytes
        self.diskPercent = diskPercent
        self.sampledAt = sampledAt
    }
}

/// Response model for `GET /api/v1/machines/{hostId}/usage`.
public struct ClientMachineUsageSnapshot: Sendable, Codable, Equatable {
    public let machineId: String
    public let displayName: String
    public let reachable: Bool
    public let updatedAt: String
    public let providers: [ClientMachineProviderUsage]
    public let systemMetrics: ClientMachineSystemMetrics?

    public init(
        machineId: String,
        displayName: String,
        reachable: Bool,
        updatedAt: String,
        providers: [ClientMachineProviderUsage],
        systemMetrics: ClientMachineSystemMetrics? = nil
    ) {
        self.machineId = machineId
        self.displayName = displayName
        self.reachable = reachable
        self.updatedAt = updatedAt
        self.providers = providers
        self.systemMetrics = systemMetrics
    }

    public func asQuotaSnapshot() -> QuotaSnapshot {
        QuotaSnapshot(
            machineId: machineId,
            displayName: displayName,
            updatedAt: parseQuotaISO8601Date(updatedAt) ?? Date(),
            providers: providers.map { $0.asQuotaProvider() }
        )
    }
}

/// Response model for `GET /api/v1/machines/{hostId}/sessions`.
public struct ClientMachineSessionsSnapshot: Sendable, Codable, Equatable {
    public let machineId: String
    public let inventoryStale: Bool
    public let staleProviders: [String]
    public let sessions: [ClientSessionSummary]

    public init(
        machineId: String,
        inventoryStale: Bool = false,
        staleProviders: [String] = [],
        sessions: [ClientSessionSummary]
    ) {
        self.machineId = machineId
        self.inventoryStale = inventoryStale
        self.staleProviders = staleProviders
        self.sessions = sessions
    }
}

/// Durable follow-up queue item returned by `/api/v1/sessions/{id}/queue*`.
public struct ClientSessionQueueItem: Sendable, Codable, Equatable, Identifiable {
    public var id: String { itemId }
    public let itemId: String
    public let sessionId: String
    public let text: String
    public let position: Int
    public let createdAtMs: Int64
    public let updatedAtMs: Int64
    public let state: String?

    public init(
        itemId: String,
        sessionId: String,
        text: String,
        position: Int,
        createdAtMs: Int64 = 0,
        updatedAtMs: Int64 = 0,
        state: String? = nil
    ) {
        self.itemId = itemId
        self.sessionId = sessionId
        self.text = text
        self.position = position
        self.createdAtMs = createdAtMs
        self.updatedAtMs = updatedAtMs
        self.state = state
    }
}

/// Reorder action supported by `PATCH /api/v1/sessions/{id}/queue/{itemId}`.
public enum ClientSessionQueueReorderAction: String, Sendable, Codable, Equatable {
    case moveUp
    case moveDown
}

/// Git repository & worktree status returned by `GET /api/v1/sessions/{id}/git`.
public struct ClientSessionGitStatus: Sendable, Codable, Equatable {
    public let workspacePath: String
    public let isGitRepo: Bool
    public let isLinkedWorktree: Bool
    public let mainRepositoryRoot: String?
    public let branch: String?
    public let baseBranch: String?
    public let headSha: String?
    public let upstream: String?
    public let ahead: Int
    public let behind: Int
    public let stagedCount: Int
    public let modifiedCount: Int
    public let untrackedCount: Int
    public let dirty: Bool
    public let remoteUrl: String?
    public let ghAvailable: Bool
    public let compareUrl: String?

    public init(
        workspacePath: String,
        isGitRepo: Bool,
        isLinkedWorktree: Bool = false,
        mainRepositoryRoot: String? = nil,
        branch: String? = nil,
        baseBranch: String? = nil,
        headSha: String? = nil,
        upstream: String? = nil,
        ahead: Int = 0,
        behind: Int = 0,
        stagedCount: Int = 0,
        modifiedCount: Int = 0,
        untrackedCount: Int = 0,
        dirty: Bool = false,
        remoteUrl: String? = nil,
        ghAvailable: Bool = false,
        compareUrl: String? = nil
    ) {
        self.workspacePath = workspacePath
        self.isGitRepo = isGitRepo
        self.isLinkedWorktree = isLinkedWorktree
        self.mainRepositoryRoot = mainRepositoryRoot
        self.branch = branch
        self.baseBranch = baseBranch
        self.headSha = headSha
        self.upstream = upstream
        self.ahead = ahead
        self.behind = behind
        self.stagedCount = stagedCount
        self.modifiedCount = modifiedCount
        self.untrackedCount = untrackedCount
        self.dirty = dirty
        self.remoteUrl = remoteUrl
        self.ghAvailable = ghAvailable
        self.compareUrl = compareUrl
    }
}

/// Response from `POST /api/v1/sessions/{id}/git/commit`.
public struct ClientSessionGitCommitResult: Sendable, Codable, Equatable {
    public let ok: Bool
    public let commitSha: String?
    public let branch: String?
    public let message: String
}

/// Response from `POST /api/v1/sessions/{id}/git/push`.
public struct ClientSessionGitPushResult: Sendable, Codable, Equatable {
    public let ok: Bool
    public let remote: String
    public let branch: String
}

/// Response from `POST /api/v1/sessions/{id}/git/pr`.
public struct ClientSessionGitPrResult: Sendable, Codable, Equatable {
    public let ok: Bool
    public let created: Bool
    public let method: String
    public let url: String?
    public let compareUrl: String?
    public let detail: String?
}

/// Response from `DELETE /api/v1/sessions/{id}/worktree`.
public struct ClientSessionWorktreeRemoveResult: Sendable, Codable, Equatable {
    public let ok: Bool
    public let removedPath: String
    public let branch: String?
    public let branchDeleted: Bool
}

/// Response from `POST /api/v1/sessions/{id}/hooks`.
public struct ClientProviderHookResult: Sendable, Codable, Equatable {
    public let sessionId: String
    public let provider: String?
    public let event: String
    public let status: SessionActivityStatus
    public let session: ClientSessionSummary
}

/// One durable Kanban card inside a Thread (`GET/POST/PATCH /api/v1/threads/{id}/kanban`).
public struct ClientThreadKanbanCard: Sendable, Codable, Equatable, Identifiable {
    public let cardId: String
    public let threadId: String
    public let title: String
    public let status: String
    public let assigneeMemberId: String?
    public let sessionId: String?
    public let blockerReason: String?
    public let position: Int
    public let createdAtMs: Int64
    public let updatedAtMs: Int64

    public var id: String { cardId }
}

/// Response from `POST /api/v1/threads/{id}/superagent/dispatch`.
public struct ClientSuperAgentDispatchResult: Sendable, Codable, Equatable {
    public let threadId: String
    public let objective: String
    public let maxRounds: Int
    public let roundsExecuted: Int
    public let summaryMessageId: String
    public let cards: [ClientThreadKanbanCard]
}
