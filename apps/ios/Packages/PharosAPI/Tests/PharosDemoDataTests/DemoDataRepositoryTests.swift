import PharosDemoData
import XCTest

final class DemoDataRepositoryTests: XCTestCase {
    func testSeededChannelsAndSessions() async throws {
        let repo = DemoDataRepository()
        let channels = try await repo.listChannels()
        XCTAssertFalse(channels.isEmpty)

        let sessions = try await repo.listSessions()
        XCTAssertEqual(sessions.count, 2)
        XCTAssertEqual(sessions[0].contextFill, 0.42, accuracy: 0.001)
    }

    func testDecideApprovalRemovesItem() async throws {
        let repo = DemoDataRepository()
        let before = try await repo.listApprovals()
        XCTAssertEqual(before.count, 1)
        try await repo.decideApproval(id: before[0].id, approve: true)
        let after = try await repo.listApprovals()
        XCTAssertTrue(after.isEmpty)
    }

    func testSendMessageAppends() async throws {
        let repo = DemoDataRepository()
        let channels = try await repo.listChannels()
        let id = channels[0].id
        _ = try await repo.sendMessage(conversationId: id, text: "hello")
        let messages = try await repo.listMessages(conversationId: id)
        XCTAssertEqual(messages.last?.text, "hello")
    }
}
