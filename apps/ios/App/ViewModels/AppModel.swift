import Foundation
import Observation
import PharosDemoData
import SwiftUI

enum NavSection: String, CaseIterable, Identifiable, Sendable {
    case sessions
    case channels
    case machines

    var id: String { rawValue }

    var titleKey: LocalizedStringResource {
        switch self {
        case .sessions: "nav.sessions"
        case .channels: "nav.channels"
        case .machines: "nav.machines"
        }
    }
}

enum RightPanelContent: Equatable, Sendable {
    case none
    case thread(id: String)
    case member(id: String)
    case superAgent(channelId: String)
    case kanban(channelId: String)
    case files(channelId: String)
    case sessionDetail(id: String)
    case machineDetail(id: String)
}

@Observable
@MainActor
final class AppModel {
    var isSignedIn: Bool = false
    var serverURLString: String = "http://127.0.0.1:8788"
    var usesDemoData: Bool = true
    var data: any PharosDataProviding

    // Navigation shell
    var section: NavSection = .channels
    var leftOpen: Bool = false
    var rightOpen: Bool = false
    var lastSessionId: String?
    var lastChannelId: String?
    var lastMachineId: String?
    var rightContent: RightPanelContent = .none
    var showSettings: Bool = false

    // Cached lists (DemoData / live)
    var channels: [DemoChannel] = []
    var sessions: [DemoSession] = []
    var machines: [DemoMachine] = []
    var approvals: [DemoApproval] = []
    var threads: [DemoThread] = []

    init(data: (any PharosDataProviding)? = nil) {
        self.data = data ?? DemoDataRepository()
        applyLaunchArguments(ProcessInfo.processInfo.arguments)
    }

    /// Simulator screenshot / UI-test launch flags (no secrets).
    func applyLaunchArguments(_ arguments: [String]) {
        if arguments.contains("-PharosDemoSignedIn") {
            usesDemoData = true
            isSignedIn = true
        }
        if arguments.contains("-PharosOpenLeftDrawer") {
            leftOpen = true
            rightOpen = false
        }
        if arguments.contains("-PharosOpenRightDrawer") {
            rightOpen = true
            leftOpen = false
            if case .none = rightContent {
                rightContent = .superAgent(channelId: lastChannelId ?? "ch_demo")
            }
        }
        if arguments.contains("-PharosSectionSessions") {
            section = .sessions
        }
        if arguments.contains("-PharosSectionChannels") {
            section = .channels
        }
    }

    var selectedChannel: DemoChannel? {
        channels.first { $0.id == lastChannelId } ?? channels.first
    }

    var selectedSession: DemoSession? {
        sessions.first { $0.id == lastSessionId } ?? sessions.first
    }

    var selectedMachine: DemoMachine? {
        machines.first { $0.id == lastMachineId } ?? machines.first
    }

    var pendingApprovalCount: Int { approvals.count }

    func signInDemo() {
        usesDemoData = true
        isSignedIn = true
        Task { await reloadAll() }
    }

    func signOut() {
        isSignedIn = false
        leftOpen = false
        rightOpen = false
        rightContent = .none
    }

    func reloadAll() async {
        channels = (try? await data.listChannels()) ?? []
        sessions = (try? await data.listSessions()) ?? []
        machines = (try? await data.listMachines()) ?? []
        approvals = (try? await data.listApprovals()) ?? []
        if lastChannelId == nil { lastChannelId = channels.first?.id }
        if lastSessionId == nil { lastSessionId = sessions.first?.id }
        if lastMachineId == nil { lastMachineId = machines.first?.id }
        if let channelId = lastChannelId {
            threads = (try? await data.listThreads(channelId: channelId)) ?? []
        }
    }

    func selectSection(_ next: NavSection) {
        section = next
        // Restore last item for section (web parity); close left overlay after pick of section switch stays open until item tap on phone — keep open while browsing lists.
    }

    func selectChannel(_ id: String) {
        lastChannelId = id
        section = .channels
        leftOpen = false
        Task {
            threads = (try? await data.listThreads(channelId: id)) ?? []
        }
    }

    func selectSession(_ id: String) {
        lastSessionId = id
        section = .sessions
        leftOpen = false
    }

    func selectMachine(_ id: String) {
        lastMachineId = id
        section = .machines
        leftOpen = false
    }

    func openRight(_ content: RightPanelContent) {
        rightContent = content
        rightOpen = true
        leftOpen = false
    }

    func closeRight() {
        rightOpen = false
        rightContent = .none
    }

    func decideApproval(id: String, approve: Bool) async {
        try? await data.decideApproval(id: id, approve: approve)
        approvals = (try? await data.listApprovals()) ?? []
    }
}
