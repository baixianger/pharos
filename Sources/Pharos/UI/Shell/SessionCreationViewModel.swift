import Foundation
import Combine
import PharosClientKit

/// State for the existing WebCanvas dialog; the backend owns filesystem and agent operations.
@MainActor
final class SessionCreationViewModel: ObservableObject {
    struct Agent: Encodable, Equatable {
        var provider: String
        var installed: Bool
        var loggedIn: Bool?
        var displayName: String
    }

    struct Modal: Encodable, Equatable {
        var open = true
        var hosts: [ClientHostDescriptor] = []
        var selectedHostId = "local"
        var agents: [Agent] = []
        var selectedProvider = ""
        var targetKind = "directory"
        var currentDir = ""
        var dirCrumbs: [JSONValue] = []
        var dirEntries: [JSONValue] = []
        var worktrees: [JSONValue] = []
        var repoPath = ""
        var baseBranch = ""
        var branchName = ""
        var permissionPreset = "safe"
        var loading = false
        var error: String?
    }

    @Published private(set) var modal: Modal?
    private let clientService: PharosClientService
    private var revision = 0

    init(clientService: PharosClientService) { self.clientService = clientService }

    func handle(_ action: String, payload: [String: Any] = [:]) async -> ClientSessionSummary? {
        if action == "closeNewSessionModal" {
            revision += 1
            modal = nil
            return nil
        }
        if action == "selectNewSessionAgent" {
            if let provider = payload["provider"] as? String,
               modal?.loading == false,
               modal?.agents.contains(where: { $0.provider == provider && $0.installed && $0.loggedIn != false }) == true {
                modal?.selectedProvider = provider
            }
            return nil
        }
        if action == "setNewSessionTargetKind" {
            modal?.targetKind = payload["targetKind"] as? String == "worktree" ? "worktree" : "directory"
            return nil
        }
        guard action == "openNewSessionModal" || modal != nil else { return nil }
        if action == "createNewSession", modal?.loading != false { return nil }
        revision += 1
        let currentRevision = revision
        if action == "openNewSessionModal" { modal = Modal() }
        modal?.loading = true
        modal?.error = nil
        defer { if currentRevision == revision { modal?.loading = false } }
        do {
            switch action {
            case "openNewSessionModal":
                let hosts = try await clientService.fetchHosts()
                guard currentRevision == revision else { return nil }
                guard let host = hosts.first(where: { $0.isThisHost && $0.reachable }) ?? hosts.first(where: \.reachable) else {
                    throw PharosClientError.operationFailed("No reachable machine is available")
                }
                modal?.hosts = hosts
                modal?.selectedHostId = host.hostId
                try await loadHost(host.hostId, revision: currentRevision)
            case "selectNewSessionHost":
                guard let hostId = payload["hostId"] as? String,
                      modal?.hosts.contains(where: { $0.hostId == hostId && $0.reachable }) == true else {
                    throw PharosClientError.operationFailed("Choose a reachable machine")
                }
                modal?.selectedHostId = hostId
                modal?.agents = []
                modal?.selectedProvider = ""
                modal?.currentDir = ""
                modal?.dirEntries = []
                modal?.dirCrumbs = []
                modal?.worktrees = []
                modal?.repoPath = ""
                modal?.baseBranch = ""
                modal?.branchName = ""
                try await loadHost(hostId, revision: currentRevision)
            case "browseNewSessionDir", "mkdirNewSessionDir":
                guard let state = modal else { return nil }
                var path = payload["path"] as? String
                if action == "mkdirNewSessionDir" {
                    guard let name = payload["name"] as? String else { return nil }
                    path = try await clientService.createHostDirectory(hostId: state.selectedHostId, parentPath: state.currentDir, name: name)
                }
                let listing = try await clientService.fetchHostDirectory(hostId: state.selectedHostId, path: path)
                guard currentRevision == revision else { return nil }
                try applyDirectory(listing)
            case "loadNewSessionWorktrees":
                guard let state = modal else { return nil }
                let repo = payload["repoPath"] as? String ?? state.currentDir
                let worktrees = try await clientService.fetchHostWorktrees(hostId: state.selectedHostId, repoPath: repo)
                guard currentRevision == revision else { return nil }
                modal?.repoPath = repo
                modal?.worktrees = worktrees
                modal?.baseBranch = worktrees.first?.objectValue?["branch"]?.stringValue ?? ""
            case "createNewSession":
                guard let state = modal,
                      state.agents.contains(where: { $0.provider == state.selectedProvider && $0.installed && $0.loggedIn != false }) else {
                    throw PharosClientError.operationFailed("Choose an available Agent")
                }
                let parts = state.selectedProvider.split(separator: ":", maxSplits: 1).map(String.init)
                let named = parts.count == 2 && ["acp", "opencode"].contains(parts[0])
                var target: [String: JSONValue]
                if state.targetKind == "worktree" {
                    target = ["kind": .string("worktree"), "repo": .string(payload["repoPath"] as? String ?? (state.repoPath.isEmpty ? state.currentDir : state.repoPath))]
                    for key in ["baseBranch", "branchName"] {
                        let value = payload[key] as? String ?? (key == "baseBranch" ? state.baseBranch : state.branchName)
                        if !value.isEmpty { target[key] = .string(value) }
                    }
                } else {
                    target = ["kind": .string("directory"), "path": .string(state.currentDir)]
                }
                let permissions = payload["permissionPreset"] as? String ?? state.permissionPreset
                guard ["safe", "yolo"].contains(permissions) else {
                    throw PharosClientError.operationFailed("Choose a permission preset")
                }
                modal?.permissionPreset = permissions
                let created = try await clientService.createSession(hostId: state.selectedHostId, provider: named ? parts[0] : state.selectedProvider, providerInstanceId: named ? parts[1] : nil, target: .object(target), permissionPreset: permissions, model: payload["model"] as? String)
                if currentRevision == revision { modal = nil }
                return created
            default: break
            }
        } catch {
            if currentRevision == revision {
                switch error {
                case PharosClientError.operationFailed(let message), PharosClientError.connectionFailed(let message): modal?.error = message
                case PharosClientError.backendUnreachable(_, let reason): modal?.error = reason
                default: modal?.error = String(describing: error)
                }
            }
        }
        return nil
    }

    private func loadHost(_ hostId: String, revision requestRevision: Int) async throws {
        async let agents = clientService.fetchHostAgents(hostId: hostId)
        async let directory = clientService.fetchHostDirectory(hostId: hostId, path: nil)
        let isLocal = modal?.hosts.contains(where: { $0.hostId == hostId && $0.isThisHost }) == true
        let instances = isLocal ? try await clientService.fetchAgentInstances() : []
        let (presence, listing) = try await (agents, directory)
        guard requestRevision == revision else { return }
        var choices = presence.map { Agent(provider: $0.provider, installed: $0.installed, loggedIn: $0.loggedIn, displayName: $0.provider) }
        for instance in instances {
            guard let value = instance.objectValue, let provider = value["provider"]?.stringValue,
                  ["acp", "opencode"].contains(provider), let id = value["id"]?.stringValue else { continue }
            choices.append(Agent(provider: "\(provider):\(id)", installed: true, loggedIn: nil, displayName: "\(provider == "acp" ? "ACP" : "OpenCode") · \(id)"))
        }
        modal?.agents = choices
        modal?.selectedProvider = choices.first(where: { $0.installed && $0.loggedIn != false })?.provider ?? ""
        try applyDirectory(listing)
    }

    private func applyDirectory(_ listing: JSONValue) throws {
        guard let value = listing.objectValue, let path = value["path"]?.stringValue else {
            throw PharosClientError.operationFailed("The machine returned an invalid directory listing")
        }
        modal?.currentDir = path
        modal?.dirCrumbs = value["crumbs"]?.arrayValue ?? []
        modal?.dirEntries = value["entries"]?.arrayValue ?? []
    }
}
