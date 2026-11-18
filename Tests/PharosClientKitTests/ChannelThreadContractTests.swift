import Foundation
import XCTest
@testable import PharosClientKit

final class ChannelThreadContractTests: XCTestCase {
    func testCanonicalChatEventPreservesExactParentAndUncertaintyReceipt() throws {
        let json = #"{"eventType":"chatMessageReceived","chatMessage":{"id":"message","conversation":{"kind":"thread","channelId":"parent /&","threadId":"child %2F"},"senderId":"human","senderName":"Human","senderAvatarSeed":null,"text":"Scoped message","timestamp":"2026-11-17T20:00:00.123456789Z","receipt":"deliveryUncertain","targetMemberIds":["agent"],"replyTo":null}}"#
        let event = try JSONDecoder().decode(PharosClientEvent.self, from: Data(json.utf8))
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        let value = try XCTUnwrap(JSONSerialization.jsonObject(with: encoder.encode(event)) as? [String: Any])
        XCTAssertEqual(value["eventType"] as? String, "chatMessageReceived")
        let message = try XCTUnwrap(value["chatMessage"] as? [String: Any])
        XCTAssertEqual(message["receipt"] as? String, "deliveryUncertain")
        XCTAssertEqual(message["targetMemberIds"] as? [String], ["agent"])
        let scope = try XCTUnwrap(message["conversation"] as? [String: String])
        XCTAssertEqual(scope, ["kind":"thread", "channelId":"parent /&", "threadId":"child %2F"])
        XCTAssertNil(message["threadId"], "a bare old group ID must not substitute for the destination")
    }

    func testRetiredGroupEventsDoNotDecodeAsCanonicalChat() {
        let legacy = #"{"eventType":"threadMessageReceived","threadMessage":{"id":"old","threadId":"old-group","senderId":"human","senderName":"Human","text":"Old group","timestamp":0,"receipt":"pending","attachments":[]}}"#
        XCTAssertThrowsError(try JSONDecoder().decode(PharosClientEvent.self, from: Data(legacy.utf8)))
    }

    func testChildSummaryCarriesItsParentAssignmentAndArchiveState() throws {
        let json = #"{"threadId":"child","channelId":"parent","title":"Child title","rootMessageId":null,"projectIds":["project"],"participantIds":["agent"],"defaultAssigneeMemberId":"agent","status":"archived","unreadCount":2,"lastActivityAt":null}"#
        let child = try JSONDecoder().decode(ClientThreadSummary.self, from: Data(json.utf8))
        let value = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(child)) as? [String: Any])
        XCTAssertEqual(value["channelId"] as? String, "parent")
        XCTAssertEqual(value["participantIds"] as? [String], ["agent"])
        XCTAssertEqual(value["status"] as? String, "archived")
        XCTAssertEqual(value["defaultAssigneeMemberId"] as? String, "agent")
    }

    func testProjectLocationsRetainOwnerHostAndDoNotInferALocalWorkspace() throws {
        let json = #"{"projectId":"project","projectPath":"/display-only","name":"Remote folder","trackedDevices":["peer"],"activeSessionsCount":0,"relatedSessionIds":[],"locations":[{"hostId":"peer","path":"/remote/work"}],"repositoryUrl":"https://github.com/pai/example"}"#
        let project = try JSONDecoder().decode(ClientProjectSummary.self, from: Data(json.utf8))
        let value = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(project)) as? [String: Any])
        XCTAssertEqual(value["locations"] as? [[String: String]], [["hostId":"peer", "path":"/remote/work"]])
        XCTAssertEqual(value["projectPath"] as? String, "/display-only")
    }

    func testUnregisteredBarePathsCannotBecomeProjectIdentity() {
        let json = #"{"projectPath":"/same/path/on/many/hosts","name":"Unknown identity","trackedDevices":[],"activeSessionsCount":0}"#
        XCTAssertThrowsError(try JSONDecoder().decode(ClientProjectSummary.self, from: Data(json.utf8)))
    }

    func testScopeRejectsMissingParentAndAmbiguousKindsAndKeepsWebKeys() throws {
        for json in [#"{"kind":"thread","threadId":"child"}"#, #"{"kind":"channel","channelId":"parent","threadId":"child"}"#, #"{"kind":"thread","channelId":"parent","threadId":""}"#, #"{"kind":"thread","channelId":"parent","threadId":"child","room":"alias"}"#] {
            XCTAssertThrowsError(try JSONDecoder().decode(ClientConversationRef.self, from: Data(json.utf8)))
        }
        XCTAssertEqual(ClientConversationRef.thread(channelId: "parent /&", threadId: "child %2F").selectionKey, #"["thread","parent /&","child %2F"]"#)
        XCTAssertThrowsError(try JSONDecoder().decode(DeliveryReceiptState.self, from: Data(#""future-unknown""#.utf8)))
    }
}
