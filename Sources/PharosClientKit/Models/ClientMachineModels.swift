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

/// Response model for `GET /api/v1/machines/{hostId}/usage`.
public struct ClientMachineUsageSnapshot: Sendable, Codable, Equatable {
    public let machineId: String
    public let displayName: String
    public let reachable: Bool
    public let updatedAt: String
    public let providers: [ClientMachineProviderUsage]

    public init(
        machineId: String,
        displayName: String,
        reachable: Bool,
        updatedAt: String,
        providers: [ClientMachineProviderUsage]
    ) {
        self.machineId = machineId
        self.displayName = displayName
        self.reachable = reachable
        self.updatedAt = updatedAt
        self.providers = providers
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
