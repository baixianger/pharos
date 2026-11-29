import Foundation

/// App-level data protocol. Live implementations wrap generated OpenAPI clients;
/// `DemoDataRepository` backs UI while Node schemas / live hosts are incomplete.
public protocol PharosDataProviding: Sendable {
    func listChannels() async throws -> [DemoChannel]
    func listThreads(channelId: String) async throws -> [DemoThread]
    func listMessages(conversationId: String) async throws -> [DemoChatMessage]
    func sendMessage(conversationId: String, text: String) async throws -> DemoChatMessage

    func listSessions() async throws -> [DemoSession]
    func sessionTranscript(sessionId: String) async throws -> DemoSessionTranscript
    func memberDetail(id: String) async throws -> DemoMember
    func listMachines() async throws -> [DemoMachine]

    func listApprovals() async throws -> [DemoApproval]
    func decideApproval(id: String, approve: Bool) async throws

    func superAgentState(channelId: String) async throws -> DemoSuperAgentState
    func sendSuperAgentMessage(channelId: String, text: String) async throws -> DemoChatMessage
}
