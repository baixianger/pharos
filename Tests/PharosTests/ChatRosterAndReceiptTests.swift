import Foundation
import XCTest
import PharosClientKit
@testable import Pharos

@MainActor
final class ChatRosterAndReceiptTests: XCTestCase {
    func testOnlyActualHumanIsImplicitAndNicknameCannotHideAnAgent() async throws {
        let channel = ClientChannelSummary(channelId: "channel", title: "Channel", memberIds: ["human", "tester", "worker"])
        let tester = ClientMemberDetail(name: "Human", agent: "codex", machine: "peer", model: "", mode: "safe", status: "idle", avatarSeed: "tester-session", memberId: "tester")
        let service = MockPharosClientService(channels: [channel], members: ["tester":tester])
        let model = ChatConversationViewModel(conversation: channel.conversation, clientService: service)
        try await model.refreshChatData()
        XCTAssertEqual(model.rosterMembers.map(\.memberId), ["tester", "worker"])
        XCTAssertTrue(model.rosterMembers.contains { $0.name == "Human" && $0.memberId == "tester" })
        let sent = await model.sendMessage(text: "Human message", targetMemberIds: [], requestID: "human-send")
        XCTAssertTrue(sent.accepted)
        XCTAssertEqual(model.messages.first?.senderId, "human")
        XCTAssertEqual(model.messages.first?.receipt, .stored)
    }

    func testPlainChatPreservesVerifiedAuthorAndReplyWithoutSessionSteps() {
        let scope = ClientConversationRef.thread(channelId: "parent", threadId: "child")
        let model = ChatConversationViewModel(conversation: scope, clientService: MockPharosClientService())
        let message = ClientChatMessage(id: "reply", conversation: scope, senderId: "agent-id", senderName: "A display name", text: "Explicit reply", receipt: .delivered,
                                      replyTo: .init(messageId: "root", senderName: "Human", preview: "Requested work"))
        model.handleClientEvent(.chatMessageReceived(message))
        XCTAssertEqual(model.messages.first?.senderId, "agent-id")
        XCTAssertEqual(model.messages.first?.replyTo?.messageId, "root")
        XCTAssertEqual(model.messages.first?.text, "Explicit reply")
    }

    func testCanonicalReceiptStatesKeepUncertaintyAndRejectForeignScope() {
        let scope = ClientConversationRef.channel(channelId: "channel")
        let model = ChatConversationViewModel(conversation: scope, clientService: MockPharosClientService())
        model.handleClientEvent(.chatMessageReceived(.init(id: "message", conversation: scope, senderId: "human", senderName: "Owner", text: "Message")))
        for receipt: DeliveryReceiptState in [.stored, .pending, .delivered, .consumed, .unverifiedFallback, .deliveryUncertain, .deliveryRejected, .deliveryMixed] {
            model.handleClientEvent(.chatReceiptUpdated(conversation: scope, messageId: "message", receipt: receipt))
            XCTAssertEqual(model.messages.first?.receipt, receipt)
        }
        model.handleClientEvent(.chatReceiptUpdated(conversation: .thread(channelId: "channel", threadId: "child"), messageId: "message", receipt: .pending))
        XCTAssertEqual(model.messages.first?.receipt, .deliveryMixed)
    }

    func testReadFailureSurfacesErrorWithoutAnInventedRoster() async {
        let service = MockPharosClientService(channels: [.init(channelId: "channel", title: "Channel", memberIds: ["agent"])])
        await service.setBackendFailure(backend: "owned-fixture", reason: "Inventory unavailable")
        let model = ChatConversationViewModel(conversation: .channel(channelId: "channel"), clientService: service)
        await model.loadChatData()
        model.deactivate()
        XCTAssertNotNil(model.activeError)
        XCTAssertTrue(model.rosterMembers.isEmpty)
        XCTAssertFalse(model.canSend)
    }
}
