import Foundation
import XCTest
import PharosClientKit
@testable import Pharos

@MainActor
final class ChannelWorkspaceTests: XCTestCase {
    private func service() -> HttpPharosClientService {
        nativeChatHTTPClient { request, response in
            if request.url!.path == "/api/v1/channels" {
                response.respond(Data(#"{"channels":[{"channelId":"parent","title":"Display","projectIds":[],"memberIds":["human"],"unreadCount":0,"lastActivityAt":null}]}"#.utf8))
            } else if request.url!.path == "/api/v1/channels/parent/threads" {
                response.respond(Data(#"{"threads":[{"threadId":"child","channelId":"parent","title":"Subject","rootMessageId":null,"projectIds":[],"participantIds":[],"defaultAssigneeMemberId":null,"status":"open","unreadCount":0,"lastActivityAt":null}]}"#.utf8))
            } else { response.respond(Data("{}".utf8), status: 500) }
        }
    }

    func testTypedSelectionCollapseAndChildCreationParent() async throws {
        let workspace = ChannelWorkspaceViewModel(clientService: service())
        try await workspace.refreshNavigation()
        let main = ClientConversationRef.channel(channelId: "parent")
        let child = ClientConversationRef.thread(channelId: "parent", threadId: "child")
        XCTAssertEqual(workspace.visibleConversations, [main, child])
        try workspace.select(child)
        await workspace.handle("toggleChannel", payload: ["id":main.selectionKey,"conversation":["kind":"channel","channelId":"parent"]], sessions: [])
        XCTAssertEqual(workspace.selectedConversation, main)
        XCTAssertEqual(workspace.visibleConversations, [main])
        await workspace.handle("openNewThreadModal", payload: ["id":main.selectionKey,"conversation":["kind":"channel","channelId":"parent"]], sessions: [])
        XCTAssertEqual(workspace.newChannelModal?.conversation, main)
        XCTAssertEqual(workspace.newChannelModal?.kind, "thread")
    }

    func testMixedOrBarePayloadNeverSendsToSessionOrChat() async throws {
        let workspace = ChannelWorkspaceViewModel(clientService: service())
        try await workspace.refreshNavigation()
        let count = ChatTestURLProtocol.requestCount
        for payload: [String:Any] in [
            ["tab":"sessions","id":#"["thread","parent","child"]"#,"conversation":["kind":"thread","channelId":"parent","threadId":"child"],"text":"mixed","targetMemberIds":[],"requestID":"mixed"],
            ["tab":"channels","id":"bare-child","conversation":["kind":"thread","channelId":"parent","threadId":"child"],"text":"bare","targetMemberIds":[],"requestID":"bare"],
        ] { await workspace.handle("send", payload: payload, sessions: []) }
        XCTAssertEqual(ChatTestURLProtocol.requestCount, count)
        XCTAssertTrue(workspace.submissionResults.isEmpty)
    }

    func testNativeWebMemberIdentityUsesMemberIdAndKeepsSession() throws {
        let member = ClientMemberDetail(name: "Friendly nickname", agent: "codex", machine: "peer", model: "", mode: "safe", status: "idle", avatarSeed: "peer/session", sessionId: "peer/session", memberId: "actual-member")
        let wire = try JSONSerialization.jsonObject(with: JSONEncoder().encode(WorkspaceWebState.Member(member))) as! [String:Any]
        XCTAssertEqual(wire["id"] as? String, "actual-member")
        XCTAssertEqual(wire["name"] as? String, "Friendly nickname")
        XCTAssertEqual(wire["sessionId"] as? String, "peer/session")
    }
}
