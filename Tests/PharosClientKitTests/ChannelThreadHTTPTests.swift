import Foundation
import XCTest
@testable import PharosClientKit

final class ChannelThreadHTTPTests: XCTestCase {
    private let child = ClientConversationRef.thread(channelId: "parent /&%2F", threadId: "child /&%2F")

    private func client(_ handler: @escaping StubURLProtocol.Handler) -> HttpPharosClientService {
        StubURLProtocol.install(handler)
        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [StubURLProtocol.self]
        return HttpPharosClientService(configuration: .init(baseURL: URL(string: "http://stub.test")!), session: URLSession(configuration: config))
    }

    private func message(_ scope: ClientConversationRef) throws -> Data {
        try JSONEncoder().encode(ClientChatMessage(id: "sent", conversation: scope, senderId: "human", senderName: "Human", text: "@name is text", receipt: .stored))
    }

    func testMainAndChildRequestsEscapeIdentityOnceAndKeepExplicitTargets() async throws {
        let service = client { request in
            let path = URLComponents(url: request.url, resolvingAgainstBaseURL: false)!.percentEncodedPath
            let body = try XCTUnwrap(request.jsonBody())
            XCTAssertEqual(body["targetMemberIds"] as? [String], [])
            XCTAssertEqual(body["idempotencyKey"] as? String, "stable-retry")
            XCTAssertNil(body["senderId"])
            XCTAssertFalse(path.hasPrefix("/api/v1/threads"))
            let scope: ClientConversationRef = path.contains("/threads/") ? self.child : .channel(channelId: self.child.channelId)
            return (200, try self.message(scope))
        }
        _ = try await service.sendChatMessage(conversation: child, text: "@name is text", targetMemberIds: [], idempotencyKey: "stable-retry")
        _ = try await service.sendChatMessage(conversation: .channel(channelId: child.channelId), text: "@name is text", targetMemberIds: [], idempotencyKey: "stable-retry")
        let paths = StubURLProtocol.recordedRequests().map { URLComponents(url: $0.url, resolvingAgainstBaseURL: false)!.percentEncodedPath }
        XCTAssertEqual(paths, ["/api/v1/channels/parent%20%2F%26%252F/threads/child%20%2F%26%252F/messages", "/api/v1/channels/parent%20%2F%26%252F/messages"])
    }

    func testWrongScopeSuccessCannotBecomeAChildSendOrHistory() async throws {
        let main = ClientConversationRef.channel(channelId: child.channelId)
        let service = client { request in
            let data = try self.message(main)
            if request.method == "POST" { return (200, data) }
            return (200, Data(#"{"messages":["#.utf8) + data + Data("]}".utf8))
        }
        do {
            _ = try await service.sendChatMessage(conversation: child, text: "text", targetMemberIds: [], idempotencyKey: "stable")
            XCTFail("a main-stream response cannot acknowledge a child send")
        } catch { XCTAssertEqual(error as? PharosClientError, .operationFailed("Backend response belongs to another conversation")) }
        do {
            _ = try await service.fetchChatMessages(conversation: child)
            XCTFail("mixed history must not be displayed")
        } catch { XCTAssertEqual(error as? PharosClientError, .operationFailed("Backend response belongs to another conversation")) }
    }

    func testClearAssignmentIsExplicitNullAndMainRejectsBeforeIO() async throws {
        let json = #"{"threadId":"child /&%2F","channelId":"parent /&%2F","title":"Display","rootMessageId":null,"projectIds":[],"participantIds":[],"defaultAssigneeMemberId":null,"status":"archived","unreadCount":0,"lastActivityAt":null}"#
        let service = client { request in
            XCTAssertEqual(request.method, "PATCH")
            let body = try XCTUnwrap(request.jsonBody())
            XCTAssertTrue(body["defaultAssigneeMemberId"] is NSNull)
            XCTAssertEqual(body.count, 1)
            return (200, Data(json.utf8))
        }
        let result = try await service.assignThread(conversation: child, memberId: nil)
        XCTAssertEqual(result.status, .archived)
        do {
            _ = try await service.assignThread(conversation: .channel(channelId: child.channelId), memberId: "agent")
            XCTFail("main streams do not have child assignment")
        } catch { XCTAssertEqual(StubURLProtocol.recordedRequests().count, 1) }
    }

    func testManualWebSocketMapperRejectsRetiredAndUnknownReceipts() async {
        let service = client { _ in (500, Data()) }
        let canonical = #"{"eventType":"chatReceiptUpdated","conversation":{"kind":"thread","channelId":"parent","threadId":"child"},"messageId":"message","receipt":"deliveryUncertain"}"#
        let event = await service.mapWireEvent(eventType: "chatReceiptUpdated", data: Data(canonical.utf8))
        XCTAssertEqual(event, .chatReceiptUpdated(conversation: .thread(channelId: "parent", threadId: "child"), messageId: "message", receipt: .deliveryUncertain))
        let unknown = await service.mapWireEvent(eventType: "chatReceiptUpdated", data: Data(canonical.replacingOccurrences(of: "deliveryUncertain", with: "unknown").utf8))
        XCTAssertNil(unknown)
        let old = #"{"eventType":"threadReceiptUpdated","threadId":"parent","messageId":"message","receipt":"pending"}"#
        let retired = await service.mapWireEvent(eventType: "threadReceiptUpdated", data: Data(old.utf8))
        XCTAssertNil(retired)
    }
}
