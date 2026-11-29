import Foundation

/// In-memory fixtures for UI work. Not wire-compatible; replace call sites with
/// generated-client services as typed OpenAPI schemas land.
public actor DemoDataRepository: PharosDataProviding {
    private var channels: [DemoChannel]
    private var threads: [DemoThread]
    private var messages: [String: [DemoChatMessage]]
    private var sessions: [DemoSession]
    private var transcripts: [String: DemoSessionTranscript]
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
            let t0 = Date().addingTimeInterval(-3600)
            self.messages = [
                channel.id: [
                    DemoChatMessage(
                        id: "m1",
                        conversationId: channel.id,
                        senderName: "Pai",
                        text: "Let's scaffold the iOS app with a generated OpenAPI client. cc @codex",
                        isFromCurrentUser: true,
                        createdAt: t0,
                        senderMemberId: "mem_pai",
                        senderRole: "human",
                        replyCount: 2,
                        threadId: thread.id,
                        reactionSummaries: [
                            DemoReactionSummary(emoji: "🎉", count: 2, reactedByMe: true),
                            DemoReactionSummary(emoji: "👍", count: 1),
                        ]
                    ),
                    DemoChatMessage(
                        id: "m1b",
                        conversationId: channel.id,
                        senderName: "Pai",
                        text: "Also keep Super Agent and Sessions visually distinct.",
                        isFromCurrentUser: true,
                        createdAt: t0.addingTimeInterval(40),
                        senderMemberId: "mem_pai",
                        senderRole: "human"
                    ),
                    DemoChatMessage(
                        id: "m2",
                        conversationId: channel.id,
                        senderName: "Super Agent",
                        text: "Acknowledged @Pai — I'll coordinate Sessions on the Node once schemas are typed.",
                        isFromCurrentUser: false,
                        createdAt: t0.addingTimeInterval(120),
                        senderMemberId: "mem_sa",
                        senderRole: "superagent",
                        reactionSummaries: [
                            DemoReactionSummary(emoji: "✅", count: 2, reactedByMe: true),
                            DemoReactionSummary(emoji: "👏", count: 1),
                        ],
                        attachment: DemoMessageAttachment(
                            kind: .event,
                            title: "iOS sync review",
                            subtitle: "Today · 14:00–14:30",
                            accentHex: 0x2BAC76
                        )
                    ),
                    DemoChatMessage(
                        id: "m3",
                        conversationId: channel.id,
                        senderName: "codex",
                        text: "OpenAPI sync script is ready; next I'll map Node turn parts.",
                        isFromCurrentUser: false,
                        createdAt: t0.addingTimeInterval(300),
                        senderMemberId: "mem_codex",
                        senderRole: "agent",
                        reactionSummaries: [
                            DemoReactionSummary(emoji: "❤️", count: 3),
                        ],
                        attachment: DemoMessageAttachment(
                            kind: .file,
                            title: "openapi-sync.md",
                            subtitle: "Last edited just now",
                            accentHex: 0x1264A3
                        )
                    ),
                ],
                thread.id: [
                    DemoChatMessage(
                        id: "tm1",
                        conversationId: thread.id,
                        senderName: "Pai",
                        text: "Thread for the iOS v1 checklist.",
                        isFromCurrentUser: true,
                        senderMemberId: "mem_pai",
                        senderRole: "human"
                    ),
                    DemoChatMessage(
                        id: "tm2",
                        conversationId: thread.id,
                        senderName: "Super Agent",
                        text: "Tracking: DualDrawerShell, overflow toolbar, conversation styles.",
                        isFromCurrentUser: false,
                        senderMemberId: "mem_sa",
                        senderRole: "superagent"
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
            self.transcripts = [
                "sess_1": DemoSessionTranscript(
                    sessionId: "sess_1",
                    turns: [
                        DemoSessionTurn(
                            id: "turn_1",
                            turnNumber: 1,
                            parts: [
                                DemoTurnPart(kind: .userText, text: "Refactor the OpenAPI sync script for iOS."),
                                DemoTurnPart(
                                    kind: .reasoning,
                                    text: "Need to keep contracts as source of truth, regenerate PharosAPI, and avoid inventing Node types.",
                                    summary: "Plan"
                                ),
                                DemoTurnPart(
                                    kind: .toolCall,
                                    toolCallId: "c1",
                                    toolName: "read_file",
                                    toolStatus: .completed,
                                    toolInput: "apps/ios/Scripts/sync-openapi.sh",
                                    toolOutput: "#!/usr/bin/env bash\n…"
                                ),
                                DemoTurnPart(
                                    kind: .toolCall,
                                    toolCallId: "c2",
                                    toolName: "run_terminal_cmd",
                                    toolStatus: .running,
                                    toolInput: "xcodegen generate"
                                ),
                                DemoTurnPart(
                                    kind: .text,
                                    text: "Sync script looks good. Regenerating the client next and mapping `NodeReceiptTurnPart` into the session transcript."
                                ),
                                DemoTurnPart(kind: .usage, usageLabel: "1.2k in · 400 out · window 128k"),
                            ]
                        ),
                    ],
                    isStreaming: true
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
                    id: "mem_pai",
                    displayName: "Pai",
                    role: "human",
                    status: .idle
                ),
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
                            text: "How should Super Agent and Channel chats look on iOS?",
                            isFromCurrentUser: true,
                            createdAt: t0.addingTimeInterval(-600)
                        ),
                        DemoChatMessage(
                            id: "sa2",
                            conversationId: channel.id,
                            senderName: "Super Agent",
                            text: """
                            Use two distinct layouts — not one shared bubble style.

                            ## Super Agent
                            - User messages: light-grey bubble on the right
                            - Agent replies: **full-width markdown**, no bubble or avatar

                            ## Channel
                            - Slack-style rows with avatar, name, and time
                            - Reaction chips and attachment cards under the text

                            | Surface | Bubble? |
                            | --- | --- |
                            | Super Agent (user) | yes |
                            | Super Agent (agent) | no |
                            | Channel | no |
                            """,
                            isFromCurrentUser: false,
                            createdAt: t0.addingTimeInterval(-540)
                        ),
                    ]
                ),
            ]
        } else {
            self.channels = []
            self.threads = []
            self.messages = [:]
            self.sessions = []
            self.transcripts = [:]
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

    public func sessionTranscript(sessionId: String) async throws -> DemoSessionTranscript {
        if let transcript = transcripts[sessionId] {
            return transcript
        }
        return DemoSessionTranscript(sessionId: sessionId, turns: [], isStreaming: false)
    }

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
