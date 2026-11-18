import Foundation
import Observation
import PharosClientKit

public struct ChatSubmissionResult: Sendable, Encodable, Equatable {
    public let requestID: String
    public let accepted: Bool
    public let conversation: ClientConversationRef
    public let messageId: String?
    public let receipt: DeliveryReceiptState?
}

/// Owns one immutable destination. A selection change cannot retarget its work.
@MainActor
@Observable
public final class ChatConversationViewModel {
    public let conversation: ClientConversationRef
    public let clientService: PharosClientService
    public private(set) var channelSummary: ClientChannelSummary?
    public private(set) var threadSummary: ClientThreadSummary?
    public private(set) var messages: [ClientChatMessage] = []
    public private(set) var rosterMembers: [ClientMemberDetail] = []
    public private(set) var bindings: [ClientChatBinding] = []
    public private(set) var superAgent: ClientChatSuperAgent?
    public var activeError: PharosClientError?
    public var draft = "" { didSet { draftRevision += 1 } }
    public var targetMemberIds: [String] = [] { didSet { draftRevision += 1 } }
    public private(set) var submissionResult: ChatSubmissionResult?
    public private(set) var isSending = false
    public var canSend: Bool {
        channelSummary != nil && (conversation.threadId == nil || threadSummary?.status == .open) && !isSending
    }

    private struct SendPayload: Equatable { let text: String; let recipients: [String] }
    private var sendPayloads: [String: SendPayload] = [:]
    private var pendingRequests: Set<String> = []
    private var draftRevision = 0
    private var messageRevision = 0
    private var messageVersions: [String: Int] = [:]
    private var receiptEvents: [String: (version: Int, receipt: DeliveryReceiptState)] = [:]
    private var eventTask: Task<Void, Never>?
    private var refreshTask: Task<Void, Never>?
    private var activationGeneration = 0

    public init(conversation: ClientConversationRef, clientService: PharosClientService) {
        self.conversation = conversation
        self.clientService = clientService
    }

    isolated deinit { eventTask?.cancel(); refreshTask?.cancel() }

    public func loadChatData() async {
        activationGeneration += 1
        let generation = activationGeneration
        startListeningToEvents()
        do { try await refreshChatData() }
        catch { activeError = clientError(error) }
        guard !Task.isCancelled, activationGeneration == generation else { return }
        refreshTask?.cancel()
        refreshTask = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(3)) } catch { return }
                guard let self, !Task.isCancelled else { return }
                do { try await self.refreshChatData() }
                catch { if !Task.isCancelled { self.activeError = self.clientError(error) } }
            }
        }
    }

    /// Retain drafts/submission identity while suspending an inactive view's polling.
    public func deactivate() {
        activationGeneration += 1
        eventTask?.cancel(); eventTask = nil
        refreshTask?.cancel(); refreshTask = nil
    }

    public func refreshChatData() async throws {
        let channel = try await clientService.fetchChannel(channelId: conversation.channelId)
        guard channel.conversation == .channel(channelId: conversation.channelId) else { throw wrongScope() }
        let child: ClientThreadSummary?
        if conversation.threadId != nil {
            let value = try await clientService.fetchThread(conversation: conversation)
            guard value.conversation == conversation else { throw wrongScope() }
            child = value
        } else { child = nil }
        let roster = try await clientService.fetchChatMembers(conversation: conversation)
        let scopeBindings = try await clientService.fetchChatBindings(conversation: conversation)
        guard scopeBindings.allSatisfy({ $0.conversation == conversation }) else { throw wrongScope() }
        let coordinator = try await clientService.fetchChatSuperAgent(conversation: conversation)
        guard coordinator.conversation == conversation else { throw wrongScope() }
        guard !Task.isCancelled else { return }
        channelSummary = channel; threadSummary = child
        // Only the actual human owner is implicit. A nickname is never identity.
        rosterMembers = roster.filter { $0.memberId != "human" }
        bindings = scopeBindings; superAgent = coordinator
        try await refreshHistory()
    }

    public func refreshHistory() async throws {
        let revision = messageRevision
        let history = try await clientService.fetchChatMessages(conversation: conversation, since: nil, limit: nil)
        guard history.allSatisfy({ $0.conversation == conversation }) else { throw wrongScope() }
        guard !Task.isCancelled else { return }
        // Merge changes newer than this read, including receipts whose message
        // was not loaded when the event arrived. Unrelated history still loads.
        let current = Dictionary(messages.map { ($0.id, $0) }, uniquingKeysWith: { _, newer in newer })
        var seen = Set<String>()
        var merged = history.filter { seen.insert($0.id).inserted }.map { message in
            if (messageVersions[message.id] ?? -1) > revision, let newer = current[message.id] { return newer }
            if let event = receiptEvents[message.id], event.version > revision { return withReceipt(message, event.receipt) }
            return message
        }
        merged += messages.filter { (messageVersions[$0.id] ?? -1) > revision && seen.insert($0.id).inserted }
        messages = merged
        messageRevision += 1
        messageVersions = Dictionary(uniqueKeysWithValues: messages.map { ($0.id, messageRevision) })
        receiptEvents = receiptEvents.filter { !seen.contains($0.key) && $0.value.version > revision }
    }

    public func acknowledgeVisibleMessages() async {
        guard let last = messages.last else { return }
        do { _ = try await clientService.acknowledgeChatRead(conversation: conversation, upToMessageId: last.id) }
        catch { activeError = clientError(error) }
    }

    public func startListeningToEvents() {
        eventTask?.cancel()
        eventTask = Task { [weak self, clientService] in
            for await event in clientService.events() {
                guard let self, !Task.isCancelled else { return }
                self.handleClientEvent(event)
            }
        }
    }

    public func handleClientEvent(_ event: PharosClientEvent) {
        switch event {
        case .chatMessageReceived(let message):
            guard message.conversation == conversation else { return }
            upsert(message)
        case .chatReceiptUpdated(let scope, let id, let receipt):
            guard scope == conversation else { return }
            messageRevision += 1
            receiptEvents[id] = (messageRevision, receipt)
            if let index = messages.firstIndex(where: { $0.id == id }) {
                messages[index] = withReceipt(messages[index], receipt)
                messageVersions[id] = messageRevision
            }
        case .channelUpdated(let channel):
            guard channel.channelId == conversation.channelId else { return }
            channelSummary = channel
        case .threadUpdated(let child):
            guard child.conversation == conversation else { return }
            threadSummary = child
        case .backendError(let error): activeError = error
        default: break
        }
    }

    @discardableResult
    public func sendMessage(text: String, targetMemberIds: [String], requestID: String) async -> ChatSubmissionResult {
        let failure = ChatSubmissionResult(requestID: requestID, accepted: false, conversation: conversation, messageId: nil, receipt: nil)
        let payload = SendPayload(text: text, recipients: targetMemberIds)
        guard !requestID.isEmpty, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              threadSummary?.status != .archived,
              sendPayloads[requestID].map({ $0 == payload }) ?? true else {
            activeError = .operationFailed("Choose an open conversation and preserve the original text, recipients and retry ID")
            submissionResult = failure
            return failure
        }
        guard pendingRequests.insert(requestID).inserted else { return failure }
        sendPayloads[requestID] = payload
        isSending = true
        let revision = draftRevision
        defer { pendingRequests.remove(requestID); isSending = !pendingRequests.isEmpty }
        do {
            let message = try await clientService.sendChatMessage(conversation: conversation, text: text, targetMemberIds: targetMemberIds, replyToMessageId: nil, idempotencyKey: requestID)
            guard message.conversation == conversation else { throw wrongScope() }
            // WS may already carry a newer receipt than this request's response.
            if !messages.contains(where: { $0.id == message.id }) { upsert(message) }
            let result = ChatSubmissionResult(requestID: requestID, accepted: true, conversation: conversation, messageId: message.id, receipt: messages.first(where: { $0.id == message.id })?.receipt ?? message.receipt)
            if draftRevision == revision, draft == text, self.targetMemberIds == targetMemberIds {
                draft = ""; self.targetMemberIds = []
            }
            submissionResult = result
            activeError = nil
            return result
        } catch {
            activeError = clientError(error)
            submissionResult = failure
            return failure
        }
    }

    public func assign(memberId: String?) async throws {
        let child = try await clientService.assignThread(conversation: conversation, memberId: memberId)
        guard child.conversation == conversation else { throw wrongScope() }
        threadSummary = child
    }

    public func setArchived(_ archived: Bool) async throws {
        let child = try await clientService.updateThread(conversation: conversation, title: nil, projectIds: nil, status: archived ? .archived : .open)
        guard child.conversation == conversation else { throw wrongScope() }
        threadSummary = child
    }

    public func dismissError() { activeError = nil }
    private func upsert(_ message: ClientChatMessage) {
        let value = receiptEvents.removeValue(forKey: message.id).map { withReceipt(message, $0.receipt) } ?? message
        if let index = messages.firstIndex(where: { $0.id == message.id }) { messages[index] = value }
        else { messages.append(value) }
        messageRevision += 1
        messageVersions[message.id] = messageRevision
    }
    private func withReceipt(_ message: ClientChatMessage, _ receipt: DeliveryReceiptState) -> ClientChatMessage {
        ClientChatMessage(id: message.id, conversation: message.conversation, senderId: message.senderId, senderName: message.senderName,
                          senderAvatarSeed: message.senderAvatarSeed, text: message.text, timestamp: message.timestamp,
                          receipt: receipt, targetMemberIds: message.targetMemberIds, replyTo: message.replyTo)
    }
    private func wrongScope() -> PharosClientError { .operationFailed("Backend response belongs to another conversation") }
    private func clientError(_ error: Error) -> PharosClientError { (error as? PharosClientError) ?? .operationFailed(error.localizedDescription) }
}
