import Foundation
import XCTest
import PharosClientKit
@testable import Pharos

@MainActor
final class ChatConversationTests: XCTestCase {
    private let a = ClientConversationRef.thread(channelId: "parent", threadId: "a")
    private let b = ClientConversationRef.thread(channelId: "parent", threadId: "b")

    func testDelayedSendAndEarlierReceiptStayWithOriginalChildAndPreserveNewerDraft() async throws {
        let gate = ChatRequestGate()
        let service = nativeChatHTTPClient { _, response in gate.hold(response) }
        let first = ChatConversationViewModel(conversation: a, clientService: service)
        let second = ChatConversationViewModel(conversation: b, clientService: service)
        first.draft = "Send from A"
        first.targetMemberIds = ["agent"]
        let pending = Task { await first.sendMessage(text: "Send from A", targetMemberIds: ["agent"], requestID: "a-retry") }
        try await gate.waitUntilReached()
        second.draft = "B draft"
        first.draft = "Newer A draft"
        let message = ClientChatMessage(id: "accepted-a", conversation: a, senderId: "human", senderName: "Owner", text: "Send from A", receipt: .stored)
        first.handleClientEvent(.chatMessageReceived(message))
        first.handleClientEvent(.chatReceiptUpdated(conversation: a, messageId: message.id, receipt: .consumed))
        gate.release(try JSONEncoder().encode(message))
        let result = await pending.value
        XCTAssertTrue(result.accepted)
        XCTAssertEqual(result.conversation, a)
        XCTAssertEqual(first.messages.map(\.id), ["accepted-a"])
        XCTAssertEqual(first.messages.first?.receipt, .consumed)
        XCTAssertEqual(first.draft, "Newer A draft")
        XCTAssertEqual(first.targetMemberIds, ["agent"])
        XCTAssertTrue(second.messages.isEmpty)
        XCTAssertEqual(second.draft, "B draft")
        XCTAssertNil(second.activeError)
    }

    func testReceiptDuringInitialHistoryReadMergesWithoutInventingPending() async throws {
        let gate = ChatRequestGate()
        let service = nativeChatHTTPClient { _, response in gate.hold(response) }
        let model = ChatConversationViewModel(conversation: a, clientService: service)
        let loading = Task { try await model.refreshHistory() }
        try await gate.waitUntilReached()
        model.handleClientEvent(.chatReceiptUpdated(conversation: a, messageId: "historical", receipt: .deliveryUncertain))
        let message = ClientChatMessage(id: "historical", conversation: a, senderId: "human", senderName: "Owner", text: "History", receipt: .stored)
        gate.release(Data(#"{"messages":["#.utf8) + (try JSONEncoder().encode(message)) + Data("]}".utf8))
        try await loading.value
        XCTAssertEqual(model.messages.map(\.id), ["historical"])
        XCTAssertEqual(model.messages.first?.receipt, .deliveryUncertain)
    }

    func testLateHistoryDoesNotEraseNewEventOrReplaceItsReceipt() async throws {
        let gate = ChatRequestGate()
        let service = nativeChatHTTPClient { _, response in gate.hold(response) }
        let model = ChatConversationViewModel(conversation: a, clientService: service)
        let loading = Task { try await model.refreshHistory() }
        try await gate.waitUntilReached()
        let event = ClientChatMessage(id: "event", conversation: a, senderId: "agent", senderName: "An Agent", text: "Arrived during history", receipt: .delivered)
        model.handleClientEvent(.chatMessageReceived(event))
        gate.release(Data(#"{"messages":[]}"#.utf8))
        try await loading.value
        XCTAssertEqual(model.messages, [event])
    }

    func testWrongParentAndOtherChildEventsCannotChangeVisibleMessage() {
        let model = ChatConversationViewModel(conversation: a, clientService: MockPharosClientService())
        let message = ClientChatMessage(id: "same-id", conversation: a, senderId: "human", senderName: "Owner", text: "A", receipt: .stored)
        model.handleClientEvent(.chatMessageReceived(message))
        model.handleClientEvent(.chatReceiptUpdated(conversation: b, messageId: "same-id", receipt: .deliveryRejected))
        model.handleClientEvent(.chatMessageReceived(ClientChatMessage(id: "same-id", conversation: .thread(channelId: "wrong-parent", threadId: "a"), senderId: "human", senderName: "Owner", text: "Foreign")))
        XCTAssertEqual(model.messages, [message])
    }

    func testChildComposerRequiresItsOwnOpenStateAndAssignment() throws {
        let model = ChatConversationViewModel(conversation: a, clientService: MockPharosClientService())
        model.handleClientEvent(.channelUpdated(ClientChannelSummary(channelId: "parent", title: "Channel", memberIds: ["human", "agent"])))
        XCTAssertFalse(model.canSend)
        let child = try JSONDecoder().decode(ClientThreadSummary.self, from: Data(#"{"threadId":"a","channelId":"parent","title":"A","rootMessageId":null,"projectIds":[],"participantIds":["agent"],"defaultAssigneeMemberId":"agent","status":"archived","unreadCount":0,"lastActivityAt":null}"#.utf8))
        model.handleClientEvent(.threadUpdated(child))
        XCTAssertFalse(model.canSend)
        XCTAssertEqual(model.threadSummary?.defaultAssigneeMemberId, "agent")
        let reopened = try JSONDecoder().decode(ClientThreadSummary.self, from: JSONEncoder().encode(child).replacingASCII("archived", with: "open"))
        model.handleClientEvent(.threadUpdated(reopened))
        XCTAssertTrue(model.canSend)
    }

    func testFailedSendKeepsDraftAndRejectsChangedPayloadUnderSameRetryID() async {
        let service = nativeChatHTTPClient { _, response in
            response.respond(Data(#"{"error":{"code":"operationFailed","message":"Owned send failure"}}"#.utf8), status: 503)
        }
        let model = ChatConversationViewModel(conversation: a, clientService: service)
        model.draft = "Preserve original"
        let result = await model.sendMessage(text: "Preserve original", targetMemberIds: [], requestID: "retry")
        XCTAssertFalse(result.accepted)
        XCTAssertEqual(result.conversation, a)
        XCTAssertEqual(model.draft, "Preserve original")
        XCTAssertTrue(model.messages.isEmpty)
        let changed = await model.sendMessage(text: "Changed payload", targetMemberIds: ["other"], requestID: "retry")
        XCTAssertFalse(changed.accepted)
        XCTAssertEqual(ChatTestURLProtocol.requestCount, 1, "changing a retry payload must reject before another network request")
        XCTAssertEqual(model.draft, "Preserve original")
        XCTAssertNotNil(model.activeError)
    }
}

private extension Data {
    func replacingASCII(_ target: String, with value: String) -> Data {
        Data(String(decoding: self, as: UTF8.self).replacingOccurrences(of: target, with: value).utf8)
    }
}
