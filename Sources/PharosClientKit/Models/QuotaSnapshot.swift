import Foundation

/// Threshold buckets shared between Pharos WebUI, native client, and WidgetKit extension.
/// Mirrors Ad Libitum (`..<60` ok, `..<85` warning, `85...` critical).
public enum QuotaThresholdLevel: String, Codable, Sendable, Equatable {
    case ok
    case warning
    case critical

    public static func from(percent: Double) -> QuotaThresholdLevel {
        switch percent {
        case ..<60: return .ok
        case ..<85: return .warning
        default: return .critical
        }
    }
}

/// One time-bounded or rolling quota window for a platform account (e.g. `5h`, `Week`).
public struct QuotaWindow: Codable, Sendable, Equatable, Identifiable {
    public var label: String
    public var group: String?
    public var usedPercent: Double
    public var resetsAt: Date?

    public init(
        label: String,
        group: String? = nil,
        usedPercent: Double,
        resetsAt: Date? = nil
    ) {
        self.label = label
        self.group = group
        self.usedPercent = usedPercent
        self.resetsAt = resetsAt
    }

    public var id: String { "\(group ?? "")|\(label)" }
    public var fraction: Double { min(1, max(0, usedPercent / 100)) }
    public var title: String { group.map { "\($0) · \(label)" } ?? label }
    public var level: QuotaThresholdLevel { .from(percent: usedPercent) }
}

/// One AI agent platform/account quota state inside a widget snapshot.
public struct QuotaProvider: Codable, Sendable, Equatable, Identifiable {
    public var id: String
    public var name: String
    public var accountLabel: String?
    public var plan: String?
    public var windows: [QuotaWindow]
    public var sessionCount: Int
    public var tokensUsed: UInt64?
    public var error: String?

    public init(
        id: String,
        name: String,
        accountLabel: String? = nil,
        plan: String? = nil,
        windows: [QuotaWindow],
        sessionCount: Int = 0,
        tokensUsed: UInt64? = nil,
        error: String? = nil
    ) {
        self.id = id
        self.name = name
        self.accountLabel = accountLabel
        self.plan = plan
        self.windows = windows
        self.sessionCount = sessionCount
        self.tokensUsed = tokensUsed
        self.error = error
    }

    /// The window closest to its limit — what a glance should show.
    public var hottest: QuotaWindow? { windows.max { $0.usedPercent < $1.usedPercent } }
    public var connected: Bool { !windows.isEmpty }
}

/// Snapshot persisted by Pharos.app and read read-only by the PharosWidget extension.
/// Never contains raw tokens or credentials.
public struct QuotaSnapshot: Codable, Sendable, Equatable {
    public var machineId: String
    public var displayName: String?
    public var updatedAt: Date
    public var providers: [QuotaProvider]

    public init(
        machineId: String = "local",
        displayName: String? = nil,
        updatedAt: Date = Date(),
        providers: [QuotaProvider]
    ) {
        self.machineId = machineId
        self.displayName = displayName
        self.updatedAt = updatedAt
        self.providers = providers
    }

    public var connectedProviders: [QuotaProvider] {
        providers.filter(\.connected)
    }
}

/// One unit, never two: days while there is a day left, then hours, then minutes.
/// Zero-padded to two digits (`03h`, `11d`, `05m`) so columns align in monospaced text.
public func compactQuotaReset(_ date: Date?, now: Date = .now) -> String {
    guard let date, date > now else { return "" }
    let seconds = Int(date.timeIntervalSince(now))
    if seconds >= 86_400 { return String(format: "%02dd", seconds / 86_400) }
    if seconds >= 3_600 { return String(format: "%02dh", seconds / 3_600) }
    return String(format: "%02dm", max(1, seconds / 60))
}

/// Parses RFC-3339 / ISO-8601 timestamps with or without fractional seconds.
public func parseQuotaISO8601Date(_ raw: String?) -> Date? {
    guard let raw, !raw.isEmpty else { return nil }
    let fractional = ISO8601DateFormatter()
    fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    if let parsed = fractional.date(from: raw) {
        return parsed
    }
    let standard = ISO8601DateFormatter()
    standard.formatOptions = [.withInternetDateTime]
    return standard.date(from: raw)
}

/// Disk store for `~/Library/Application Support/Pharos/quota-snapshot.json`.
/// Uses `getpwuid` so both the unsandboxed Pharos host app and the sandboxed
/// WidgetKit extension (with home-relative read-only exception) agree on path.
public enum QuotaSnapshotStore {
    public static var supportDirectory: URL {
        #if os(macOS) || os(Linux)
        if let pw = getpwuid(getuid()), let dir = pw.pointee.pw_dir {
            let home = String(cString: dir)
            return URL(fileURLWithPath: home, isDirectory: true)
                .appendingPathComponent("Library/Application Support/Pharos", isDirectory: true)
        }
        #endif
        return FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/Pharos", isDirectory: true)
    }

    public static var defaultFileURL: URL {
        supportDirectory.appendingPathComponent("quota-snapshot.json", isDirectory: false)
    }

    public static func load(from url: URL = defaultFileURL) -> QuotaSnapshot? {
        guard let data = try? Data(contentsOf: url) else { return nil }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .custom { decoder in
            let container = try decoder.singleValueContainer()
            let raw = try container.decode(String.self)
            if let date = parseQuotaISO8601Date(raw) {
                return date
            }
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "Expected ISO-8601 date string, got \(raw)"
            )
        }
        return try? decoder.decode(QuotaSnapshot.self, from: data)
    }

    public static func save(_ snapshot: QuotaSnapshot, to url: URL = defaultFileURL) throws {
        let dir = url.deletingLastPathComponent()
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        let data = try encoder.encode(snapshot)
        try data.write(to: url, options: .atomic)
    }
}
