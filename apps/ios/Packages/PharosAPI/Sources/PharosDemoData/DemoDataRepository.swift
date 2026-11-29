import Foundation

/// In-memory fixtures for UI work. Not wire-compatible; replace call sites with
/// generated-client services as typed OpenAPI schemas land.
public actor DemoDataRepository: PharosDataProviding {
    private var channels: [DemoChannel]
    private var threads: [DemoThread]
    private var messages: [String: [DemoChatMessage]]
    private var sessions: [DemoSession]
    private var machines: [DemoMachine]
    private var members: [DemoMember]
    private var approvals: [DemoApproval]
    private var superAgents: [String: DemoSuperAgentState]

    public init(seed: Bool = true) {
        if seed {
            let channel = DemoChannel(id: "ch_demo", title: "Pharos Lab", unreadCount: 2)
            let thread = DemoThread(id: "th_demo", channelId: channel.id, title: "Ship iOS client")
            self.channels = [channel]
            self.threads = [thread]
            self.messages = [
                channel.id: [
                    DemoChatMessage(
                        id: "m1",
                        conversationId: channel.id,
                        senderName: "Pai",
                        text: "Let's scaffold the iOS app with a generated OpenAPI client.",
                        isFromCurrentUser: true
                    ),
                    DemoChatMessage(
                        id: "m2",
                        conversationId: channel.id,
                        senderName: "Super Agent",
                        text: "Acknowledged. I'll coordinate Sessions on the Node once schemas are typed.",
                        isFromCurrentUser: false
                    ),
                ],
                thread.id: [
                    DemoChatMessage(
                        id: "tm1",
                        conversationId: thread.id,
                        senderName: "Pai",
                        text: "Thread for the iOS v1 checklist.",
                        isFromCurrentUser: true
                    ),
                ],
            ]
            self.sessions = [
                DemoSession(
                    id: "sess_1",
                    title: "Refactor OpenAPI sync",
                    agentName: "codex",
                    status: .running,
                    contextFill: 0.42
                ),
                DemoSession(
                    id: "sess_2",
                    title: "Waiting on approval",
                    agentName: "claude",
                    status: .needsHuman,
                    contextFill: 0.78
                ),
            ]
            self.machines = [
                DemoMachine(
                    id: "host_local",
                    displayName: "This Mac",
                    reachable: true,
                    platform: "macos",
                    hostname: "localhost"
                ),
                DemoMachine(
                    id: "host_air",
                    displayName: "MacBook Air",
                    reachable: false,
                    platform: "macos",
                    hostname: "mac-air"
                ),
            ]
            self.members = [
                DemoMember(
                    id: "mem_sa",
                    displayName: "Super Agent",
                    role: "superagent",
                    model: "hosted",
                    status: .idle,
                    contextFill: 0.31
                ),
                DemoMember(
                    id: "mem_codex",
                    displayName: "codex",
                    role: "agent",
                    model: "gpt",
                    status: .running,
                    contextFill: 0.42
                ),
            ]
            self.approvals = [
                DemoApproval(
                    id: "appr_1",
                    sessionId: "sess_2",
                    summary: "Allow git commit",
                    detail: "claude requests permission to run `git commit` in the workspace."
                ),
            ]
            self.superAgents = [
                channel.id: DemoSuperAgentState(
                    channelId: channel.id,
                    displayName: "Super Agent",
                    contextFill: 0.31,
                    compactionSupported: false,
                    messages: [
                        DemoChatMessage(
                            id: "sa1",
                            conversationId: channel.id,
                            senderName: "Pai",
                            text: "Status on the iOS client?",
                            isFromCurrentUser: true
                        ),
                        DemoChatMessage(
                            id: "sa2",
                            conversationId: channel.id,
                            senderName: "Super Agent",
                            text: "Plan committed; scaffolding PharosAPI next. Compact API not yet available.",
                            isFromCurrentUser: false
                        ),
                    ]
                ),
            ]
        } else {
            self.channels = []
            self.threads = []
            self.messages = [:]
            self.sessions = []
            self.machines = []
            self.members = []
            self.approvals = []
            self.superAgents = [:]
        }
    }

    public func listChannels() async throws -> [DemoChannel] { channels }

    public func listThreads(channelId: String) async throws -> [DemoThread] {
        threads.filter { $0.channelId == channelId }
    }

    public func listMessages(conversationId: String) async throws -> [DemoChatMessage] {
        messages[conversationId] ?? []
    }

    public func sendMessage(conversationId: String, text: String) async throws -> DemoChatMessage {
        let msg = DemoChatMessage(
            id: "m_\(UUID().uuidString)",
            conversationId: conversationId,
            senderName: "You",
            text: text,
            isFromCurrentUser: true
        )
        messages[conversationId, default: []].append(msg)
        return msg
    }

    public func listSessions() async throws -> [DemoSession] { sessions }

    public func listMachines() async throws -> [DemoMachine] { machines }

    public func memberDetail(id: String) async throws -> DemoMember {
        if let member = members.first(where: { $0.id == id }) {
            return member
        }
        throw DemoDataError.notFound(id)
    }

    public func listApprovals() async throws -> [DemoApproval] { approvals }

    public func decideApproval(id: String, approve: Bool) async throws {
        _ = approve
        approvals.removeAll { $0.id == id }
    }

    public func superAgentState(channelId: String) async throws -> DemoSuperAgentState {
        if let state = superAgents[channelId] {
            return state
        }
        throw DemoDataError.notFound(channelId)
    }

    public func sendSuperAgentMessage(channelId: String, text: String) async throws -> DemoChatMessage {
        let msg = DemoChatMessage(
            id: "sa_\(UUID().uuidString)",
            conversationId: channelId,
            senderName: "You",
            text: text,
            isFromCurrentUser: true
        )
        guard var state = superAgents[channelId] else {
            throw DemoDataError.notFound(channelId)
        }
        state.messages.append(msg)
        superAgents[channelId] = state
        return msg
    }
}

public enum DemoDataError: Error, Sendable, Equatable {
    case notFound(String)
}
