import Foundation

/// Explicit suite for all Pharos preferences so `swift run` (unbundled
/// binary) and packaged `Pharos.app` share settings instead of falling back
/// to disparate domains.
enum PharosPrefs {
    static let appDomain = "me.pai.pharos"
    static let shared: UserDefaults = UserDefaults(suiteName: appDomain) ?? .standard
}

/// Resolves the active data folder (defaulting to
/// `~/Library/Application Support/Pharos`, overrideable via `UserDefaults`).
enum DataLocation {
    private static let key = "pharos.dataFolderPath"

    /// Canonical Application Support directory for Pharos.
    static var appSupportDirectory: URL {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first!
        return base.appendingPathComponent("Pharos", isDirectory: true)
    }

    static var current: URL {
        if let custom = PharosPrefs.shared.string(forKey: key), !custom.isEmpty {
            return URL(fileURLWithPath: (custom as NSString).expandingTildeInPath, isDirectory: true)
        }
        return appSupportDirectory
    }
}
