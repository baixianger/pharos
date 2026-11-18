import Foundation

public enum NavigationTab: String, CaseIterable, Identifiable {
    case sessions = "Sessions"
    case channels = "Channels"
    case machines = "Machines"

    public var id: String { rawValue }

    public var iconName: String {
        switch self {
        case .sessions: return "person.2.wave.2"
        case .channels: return "bubble.left.and.bubble.right"
        case .machines: return "desktopcomputer"
        }
    }

    public static var enabledCases: [NavigationTab] { allCases }
}
