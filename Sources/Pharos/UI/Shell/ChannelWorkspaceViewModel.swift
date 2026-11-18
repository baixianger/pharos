import Foundation
import Observation
import PharosClientKit

/// Native owner of chat navigation and captured actions; WebKit only renders it.
@MainActor @Observable
public final class ChannelWorkspaceViewModel {
    public struct NewChannelModal: Encodable, Equatable {
        public let open = true
        public let kind: String
        public let conversation: ClientConversationRef?
        public var title = ""
        public let idempotencyKey = UUID().uuidString
        public var selectedSessionIds: [String] = []
        public var availableSessions: [ClientSessionSummary] = []
        public var submitting = false
        public var error: String?
    }

    public let clientService: PharosClientService
    public private(set) var channels: [ClientChannelSummary] = []
    public private(set) var children: [String: [ClientThreadSummary]] = [:]
    public private(set) var selectedConversation: ClientConversationRef?
    public private(set) var models: [ClientConversationRef: ChatConversationViewModel] = [:]
    public private(set) var collapsedChannels: Set<String> = []
    public private(set) var newChannelModal: NewChannelModal?
    public private(set) var submissionResults: [String: ChatSubmissionResult] = [:]
    public private(set) var superAgentSubmissionResults: [String: ChatSubmissionResult] = [:]
    public private(set) var bindingInFlight: Set<ClientConversationRef> = []
    public private(set) var superAgentInFlight: Set<ClientConversationRef> = []
    public private(set) var kanbanCards: [String: [ClientChannelKanbanCard]] = [:]
    public private(set) var joinPrompts: [ClientConversationRef: String] = [:]
    public var activeError: PharosClientError?
    private var navigationRevision = 0

    public init(clientService: PharosClientService) { self.clientService = clientService }
    public var selectedModel: ChatConversationViewModel? { selectedConversation.flatMap { models[$0] } }
    public var visibleConversations: [ClientConversationRef] {
        channels.flatMap { channel in
            [channel.conversation] + (collapsedChannels.contains(channel.channelId) ? [] : (children[channel.channelId] ?? []).map(\.conversation))
        }
    }

    public func refreshNavigation() async throws {
        navigationRevision += 1
        let revision = navigationRevision
        let values = try await clientService.fetchChannels()
        var loaded: [String: [ClientThreadSummary]] = [:]
        for channel in values {
            let threads = try await clientService.fetchThreads(channelId: channel.channelId)
            guard threads.allSatisfy({ $0.channelId == channel.channelId }) else { throw invalidScope() }
            loaded[channel.channelId] = threads
        }
        guard !Task.isCancelled, revision == navigationRevision else { return }
        channels = values; children = loaded
        if !visibleConversations.contains(where: { $0 == selectedConversation }) {
            selectedConversation = visibleConversations.first
        }
        if let scope = selectedConversation { _ = model(for: scope) }
    }

    public func select(_ scope: ClientConversationRef) throws {
        guard visibleConversations.contains(scope) else { throw invalidScope() }
        selectedConversation = scope
        _ = model(for: scope)
    }

    public func activateSelected() async {
        deactivate()
        guard let scope = selectedConversation else { return }
        let viewModel = model(for: scope)
        await viewModel.loadChatData()
        guard !Task.isCancelled, selectedConversation == scope else { viewModel.deactivate(); return }
        do { kanbanCards[scope.channelId] = try await clientService.fetchChannelKanbanCards(channelId: scope.channelId) }
        catch { viewModel.activeError = asClientError(error) }
        guard !Task.isCancelled, selectedConversation == scope else { return }
        await viewModel.acknowledgeVisibleMessages()
    }

    public func deactivate() { for viewModel in models.values { viewModel.deactivate() } }

    private func model(for scope: ClientConversationRef) -> ChatConversationViewModel {
        if let existing = models[scope] { return existing }
        let viewModel = ChatConversationViewModel(conversation: scope, clientService: clientService)
        if let channel = channels.first(where: { $0.channelId == scope.channelId }) { viewModel.handleClientEvent(.channelUpdated(channel)) }
        if let child = children[scope.channelId]?.first(where: { $0.conversation == scope }) { viewModel.handleClientEvent(.threadUpdated(child)) }
        models[scope] = viewModel
        return viewModel
    }

    private func capture(_ payload: [String: Any]) throws -> ClientConversationRef {
        guard payload["tab"] == nil || payload["tab"] as? String == "channels",
              let raw = payload["conversation"], JSONSerialization.isValidJSONObject(raw),
              let scope = try? JSONDecoder().decode(ClientConversationRef.self, from: JSONSerialization.data(withJSONObject: raw)),
              payload["id"] as? String == scope.selectionKey,
              channels.contains(where: { $0.channelId == scope.channelId }),
              scope.threadId == nil || children[scope.channelId]?.contains(where: { $0.conversation == scope }) == true else { throw invalidScope() }
        return scope
    }

    /// Returns a requested clipboard value only after a real successful read.
    @discardableResult
    public func handle(_ action: String, payload: [String: Any], sessions: [ClientSessionSummary]) async -> String? {
        var captured: ClientConversationRef?
        do {
            switch action {
            case "openNewChannelModal": newChannelModal = NewChannelModal(kind: "channel", conversation: nil, availableSessions: sessions)
            case "closeNewChannelModal": newChannelModal = nil
            case "toggleNewChannelSession":
                guard var modal = newChannelModal, !modal.submitting, modal.kind == "channel",
                      let id = payload["sessionId"] as? String, modal.availableSessions.contains(where: { $0.sessionId == id }) else { return nil }
                if modal.selectedSessionIds.contains(id) { modal.selectedSessionIds.removeAll { $0 == id } }
                else { modal.selectedSessionIds.append(id) }
                if let title = payload["title"] as? String { modal.title = title }
                modal.error = nil; newChannelModal = modal
            case "createNewChannel": try await create(payload)
            default:
                let scope = try capture(payload)
                captured = scope
                let viewModel = model(for: scope)
                switch action {
                case "selectRow": try select(scope)
                case "toggleChannel":
                    guard scope.threadId == nil else { throw invalidScope() }
                    if collapsedChannels.remove(scope.channelId) == nil {
                        collapsedChannels.insert(scope.channelId)
                        if selectedConversation?.channelId == scope.channelId { try select(scope) }
                    }
                case "openNewThreadModal": newChannelModal = NewChannelModal(kind: "thread", conversation: .channel(channelId: scope.channelId))
                case "send":
                    guard let text = payload["text"] as? String, let key = payload["requestID"] as? String,
                          let targets = payload["targetMemberIds"] as? [String], payload["steer"] as? Bool != true,
                          (payload["files"] as? [Any] ?? []).isEmpty else { throw PharosClientError.operationFailed("Chat requires explicit recipients and a stable request ID") }
                    let result = await viewModel.sendMessage(text: text, targetMemberIds: targets, requestID: key)
                    submissionResults[scope.selectionKey] = result
                case "assignThread": try await viewModel.assign(memberId: (payload["memberId"] as? String).flatMap { $0.isEmpty ? nil : $0 })
                case "archiveThread", "reopenThread": try await viewModel.setArchived(action == "archiveThread")
                case "bindChannelSession":
                    guard !bindingInFlight.contains(scope), let sid = payload["sessionId"] as? String,
                          sessions.contains(where: { $0.sessionId == sid }), let member = payload["nickname"] as? String,
                          !member.isEmpty, member != "human" else { throw PharosClientError.operationFailed("Choose a Session and its explicit member ID") }
                    if scope.threadId != nil, channels.first(where: { $0.channelId == scope.channelId })?.memberIds.contains(member) != true { throw PharosClientError.operationFailed("A child binding requires an existing Channel member") }
                    bindingInFlight.insert(scope); defer { bindingInFlight.remove(scope) }
                    _ = try await clientService.bindChatSession(conversation: scope, memberId: member, sessionId: sid)
                    try await refreshNavigation()
                    try await viewModel.refreshChatData()
                case "unbindChannelSession":
                    guard let member = payload["memberId"] as? String else { throw invalidScope() }
                    try await clientService.unbindChatSession(conversation: scope, memberId: member)
                    try await viewModel.refreshChatData()
                case "dispatchSuperAgent":
                    guard payload["maxRounds"] == nil, let objective = payload["objective"] as? String,
                          let key = payload["idempotencyKey"] as? String, !key.isEmpty,
                          !superAgentInFlight.contains(scope) else { throw PharosClientError.operationFailed("An objective requires its original retry ID and automatic-delivery budget") }
                    superAgentInFlight.insert(scope); defer { superAgentInFlight.remove(scope) }
                    do {
                        let result = try await clientService.dispatchChatSuperAgent(conversation: scope, objective: objective,
                            maxAutomaticDeliveries: min(6, max(1, payload["maxAutomaticDeliveries"] as? Int ?? 6)), tasks: payload["tasks"] as? [String] ?? [], idempotencyKey: key)
                        guard result.conversation == scope, result.message.conversation == scope else { throw invalidScope() }
                        superAgentSubmissionResults[scope.selectionKey] = ChatSubmissionResult(requestID: key, accepted: true, conversation: scope, messageId: result.messageId, receipt: result.message.receipt)
                        viewModel.handleClientEvent(.chatMessageReceived(result.message))
                    } catch {
                        superAgentSubmissionResults[scope.selectionKey] = ChatSubmissionResult(requestID: key, accepted: false, conversation: scope, messageId: nil, receipt: nil)
                        throw error
                    }
                case "setChannelSuperAgent":
                    _ = try await clientService.setChatSuperAgent(conversation: scope, mode: payload["mode"] as? String ?? "none", memberId: payload["memberId"] as? String)
                    try await viewModel.refreshChatData()
                case "copyChannelJoinPrompt":
                    let result = try await clientService.fetchChatJoinPrompt(conversation: scope, memberId: payload["memberId"] as? String ?? "external-agent")
                    joinPrompts[scope] = result.prompt
                    return result.prompt
                case "reconcileChannelDelivery":
                    guard let message = payload["messageId"] as? String, let member = payload["memberId"] as? String,
                          let state = payload["state"] as? String else { throw invalidScope() }
                    try await clientService.reconcileChatDelivery(conversation: scope, messageId: message, memberId: member, state: state, error: payload["error"] as? String)
                    try await viewModel.refreshHistory()
                case "createKanbanCard", "updateKanbanCard", "deleteKanbanCard":
                    if action == "createKanbanCard", let title = payload["title"] as? String {
                        _ = try await clientService.createChannelKanbanCard(channelId: scope.channelId, title: title, status: payload["status"] as? String, assigneeMemberId: payload["assigneeMemberId"] as? String, sessionId: payload["sessionId"] as? String, blockerReason: payload["blockerReason"] as? String)
                    } else if let card = payload["cardId"] as? String {
                        if action == "deleteKanbanCard" { _ = try await clientService.deleteChannelKanbanCard(channelId: scope.channelId, cardId: card) }
                        else { _ = try await clientService.updateChannelKanbanCard(channelId: scope.channelId, cardId: card, title: payload["title"] as? String, status: payload["status"] as? String, assigneeMemberId: payload["assigneeMemberId"] as? String, sessionId: payload["sessionId"] as? String, blockerReason: payload["blockerReason"] as? String, position: payload["position"] as? Int) }
                    } else { throw invalidScope() }
                    kanbanCards[scope.channelId] = try await clientService.fetchChannelKanbanCards(channelId: scope.channelId)
                case "bindChannelGitHubRepo":
                    guard let id = payload["repoId"] as? String, let name = payload["fullName"] as? String else { throw invalidScope() }
                    _ = try await clientService.bindChannelRepository(channelId: scope.channelId, githubHost: payload["githubHost"] as? String ?? "github.com", repoId: id, fullName: name, allowedEvents: payload["allowedEvents"] as? [String] ?? [])
                case "unbindChannelGitHubRepo":
                    guard let id = payload["repoId"] as? String else { throw invalidScope() }
                    try await clientService.unbindChannelRepository(channelId: scope.channelId, githubHost: payload["githubHost"] as? String ?? "github.com", repoId: id)
                default: throw PharosClientError.operationFailed("Unknown Channel action")
                }
            }
        } catch {
            if let captured { model(for: captured).activeError = asClientError(error) }
            else { activeError = asClientError(error) }
        }
        return nil
    }

    private func create(_ payload: [String: Any]) async throws {
        guard var modal = newChannelModal, !modal.submitting else { return }
        modal.title = payload["title"] as? String ?? modal.title
        modal.submitting = true; modal.error = nil; newChannelModal = modal
        do {
            let scope: ClientConversationRef
            if modal.kind == "thread", let parent = modal.conversation {
                let title = modal.title.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !title.isEmpty else { throw PharosClientError.operationFailed("Enter a Thread title") }
                scope = try await clientService.createThread(channelId: parent.channelId, title: title, rootMessageId: nil, projectIds: [], idempotencyKey: modal.idempotencyKey).conversation
            } else {
                let requested = payload["sessionIds"] as? [String] ?? modal.selectedSessionIds
                guard Set(requested).count == requested.count, requested.allSatisfy({ id in modal.availableSessions.contains(where: { $0.sessionId == id }) }) else { throw PharosClientError.operationFailed("Choose Sessions from the available inventory") }
                var used: Set<String> = ["human"]
                let bindings = requested.map { id -> (String, String) in
                    let item = modal.availableSessions.first { $0.sessionId == id }!
                    let seed = String((item.agentType + "@" + item.machineId).unicodeScalars.map { CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_@.-").contains($0) ? Character(String($0)) : "-" }.prefix(34))
                    var member = seed.isEmpty ? "agent" : seed
                    var index = 2
                    while !used.insert(member).inserted { member = seed + "-\(index)"; index += 1 }
                    return (member, id)
                }
                let title = modal.title.trimmingCharacters(in: .whitespacesAndNewlines)
                scope = try await clientService.createChannel(title: title.isEmpty ? "New Channel" : title, projectIds: [], memberIds: bindings.map(\.0), idempotencyKey: modal.idempotencyKey).conversation
                for (member, session) in bindings { _ = try await clientService.bindChatSession(conversation: scope, memberId: member, sessionId: session) }
            }
            collapsedChannels.remove(scope.channelId)
            try await refreshNavigation()
            if newChannelModal?.idempotencyKey == modal.idempotencyKey {
                try select(scope); newChannelModal = nil
            }
        } catch {
            if newChannelModal?.idempotencyKey == modal.idempotencyKey { modal.submitting = false; modal.error = String(describing: error); newChannelModal = modal }
            throw error
        }
    }

    private func invalidScope() -> PharosClientError { .operationFailed("Choose an exact Channel or child Thread destination") }
    private func asClientError(_ error: Error) -> PharosClientError { (error as? PharosClientError) ?? .operationFailed(error.localizedDescription) }
}
