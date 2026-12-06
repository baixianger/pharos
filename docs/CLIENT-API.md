---
summary: ClientKit 保留 Session rich 模型；Channel 与真实子级 Thread 共享轻量 ChatMessage，0.2.0 backend 契约已实现；旧 0.1 示例为历史参考，UI 验收另行进行。
---

# Pharos Client API Specification

> **Supersession:** Root `PharosClientKit` / SwiftPM mac client were removed. Current contracts live in OpenAPI (`contracts/openapi/`) and Rust DTOs; human clients are **apps/web** and **apps/ios**. Sections below that name `PharosClientKit` or SwiftUI Previews are historical client-kit inventory — do not rebuild a Node-local / WKWebView mac shell against them.

**2026-11-18 backend checkpoint:** Contract **0.2.0** with a Channel main stream and real child Threads. Canonical wire shapes: [Rust chat DTOs](../rust/crates/pharos-api/src/chat.rs), [ConversationRef](../rust/crates/pharos-protocol/src/chat.rs); [design](2026-11-17_channel-thread-design.md). Root `/api/v1/threads` is HTTP 410. Older group-level Thread examples are historical v0.1. See [handoff](handoff-channels-threads.md).

- Authority & Design Reference: [RFC-006](RFC-006-UNIFIED-CLIENT-AND-BACKEND-INTEGRATION.md) (historical); prefer `contracts/openapi/` for live shapes.

## Hosted message display names (PostgreSQL development revision)

Scoped Channel and Thread message responses may include `author.displayName`. It is presentation data from the account profile, not an identifier or authorization proof; existing `actorId`, `ownerPrincipalId`, `origin` and membership checks remain authoritative. Clients prefer a supplied name and otherwise use a neutral label. They must not infer a name from an ID or email.

The Server resolves a page in one batch after authorizing the current reader. A human author receives a name only while the same organization and active Channel membership instance recorded on that message remains valid. Unknown, guest, removed or replaced memberships omit the field. The profile name is read at response time, so renaming a profile changes its display on older messages without rewriting the message identity. Local SQLite responses remain unchanged; the legacy unpaged Thread path omits enrichment when it exceeds 100 messages. Current paged reads support up to 100. The optional schema is in `HostedMessageAuthor` in the exported Server OpenAPI. This change is not cloud deployment evidence.

## 1. Architectural Boundary & Isolation

- Human clients are **pure presentation**. They do not perform process execution, socket dialing, mesh routing, or disk persistence directly.
- Traffic goes through the versioned HTTP/OpenAPI surface (and generated clients under `apps/ios` / `apps/web`), not a revived root SwiftPM kit.
- Backend modules stay headless and testable without a GUI.

---

## 2. The Two Interaction Modes (RFC-006 §1)

1. **SESSION (1:1 Direct Agent Chat)**:
   - Human directly converses with an agent session over the mesh.
   - Client sends requests to the host node owning the session; host drives local vendor service (Codex daemon UDS, dsh web Host HTTP/WS, agy ACP stdio) and streams canonical events back over mesh.
   - Uniform path for local and remote hosts.
   - Uses the **Canonical Rich Message Model** (`CanonicalTurn`, `CanonicalStep`, `CanonicalBlock`, `CanonicalStreamingDelta`, `CanonicalApprovalRequest`).
2. **COLLABORATION (Channel main stream and child Threads)**:
   - Both use lightweight chat messages carrying an explicit `ClientConversationRef`; main and child streams are disjoint.
   - Channel no-target human messages remain transcript-only; child messages may use an explicitly configured default assignee. Explicit targets override that default.
   - The human owner is the personal application's implicit administrator. Agent access and replies require exact scoped membership/capabilities.
   - Agent publication is an explicit CLI/API action. A Session completing does not automatically publish its final text.

   - A Channel member who is not a child participant can explicitly acquire a one-hour read-only grant using `POST /api/v1/channels/{channelId}/threads/{threadId}/read-capabilities` with `{memberId}`. Owner authentication may grant to an active parent member; a parent member token may grant only to its own identity. The returned exact-child token reads child metadata/members/history and never authorizes publication, enrollment, binding, acknowledgements, hooks or wake-ups. Parent tokens themselves remain invalid on ordinary child routes.

### Collaboration boundary (backend contract 0.2.0)

The canonical boundary uses `ClientConversationRef`, `ClientChannelSummary`, true `ClientThreadSummary` and `ClientChatMessage`. Backend fetch/send/reply operations take typed destinations; child creation/listing takes the parent Channel ID. HTTP requests and events retain the captured scope. See [the canonical lightweight wire model](MESSAGE-MODEL.md#42-channelthread-message-dto-contract-020) and Rust DTOs above. Swift-specific declarations below remain **historical 0.1 examples** where they use the old group API; update those examples in the deferred client pass. They are not evidence of native/UI acceptance.

### Native interaction IDs

Application `approvalId` and question `requestId` are opaque strings returned by the backend. Native interaction IDs are namespaced per service instance, Session and ACP connection so a provider restarting its JSON-RPC counter at zero cannot collide with an old durable record. Replacing an ACP connection withdraws its pending interactions; replies from a retired or unknown connection are rejected before any native write. Buffered old frames and failed replies cannot restore retired interactions. Return the application ID unchanged when answering; never reconstruct it from a provider RPC number. `NativeRef.nativeId` retains the original typed provider ID for the actual native reply channel. Existing resolved/pending records are retained; a new runtime interaction cannot inherit an earlier allow-once decision. No wire-field or UI model change is required.

### On-demand Thread context (backend/CLI, 2026-11-18)

Thread history is never automatically injected into an Agent prompt. The Agent can explicitly call:

```sh
pharos thread recent --channel C --thread T --limit 20 --offset 0
pharos thread recent --channel C --thread T --start MESSAGE_ID --offset 0 --limit 20
pharos thread read-all --channel C --thread T
pharos thread summary --channel C --thread T --summary-url https://MODEL_HOST/v1/chat/completions --summary-model MODEL_ID
```

Pass the usual `--base-url` and either `--token-file` with exact-child read authority or `--owner-token-file`. Context commands require both IDs and do not use `--as`. `offset` is zero-based: without `start`, it skips backward from the newest message; with an inclusive exact message-ID `start`, it skips forward. Each returned window is chronological. `read-all` reads every page at one captured snapshot, including histories longer than200 messages, without a usage-policy warning or refusal. Agent guidance belongs to its skill and is outside this implementation.

`GET /api/v1/channels/{c}/threads/{t}/context` accepts `limit`1–200 (default20), `offset`, `start`, `oldest` and `snapshot`. `start` implies oldest-first traversal. `snapshot` is an exact same-child high-water message ID; reuse the first response's `snapshotMessageId` and `nextOffset` for stable pagination. The response includes `conversation`, `messages`, `snapshotMessageId`, `total`, `offset`, `oldest`, `hasMore` and `nextOffset`. Later appends are excluded. Empty histories return an empty page with a null snapshot. Unknown or foreign anchors fail. Owner or exact-child read credentials are accepted; parent tokens do not become child read credentials. Reads create no participation, binding, cursor, acknowledgement or wake.

The summary command calls an explicitly configured compatible Chat Completions model directly, independently of Agent Sessions. Configure endpoint/model with `PHAROS_SUMMARY_URL`/`PHAROS_SUMMARY_MODEL` or the flags above. Registry-injected `PHAROS_SUMMARY_API_KEY` supplies the optional bearer credential; `--summary-key-env VARIABLE_NAME` or `PHAROS_SUMMARY_KEY_ENV` selects another injected variable. Never put a secret value in arguments. Endpoints require HTTPS, except loopback HTTP, and reject embedded credentials, query/fragment and redirects.

Summary defaults: `--summary-chunk-chars 12000`, `--summary-output-chars 2000`, `--summary-max-tokens 1024`. The CLI folds bounded Unicode history fragments and the preceding bounded overview into successive requests. It reports source first/last IDs, snapshot ID, source message count, model, model-call count and bounds; original messages remain intact. It stores no summary and starts no Session. Errors, empty/truncated/oversized completions and echoed provider credentials produce an error without automatic application retries or raw provider-body output. This bounds model requests, while the CLI still collects the complete source in memory. Generated overview text is untrusted derived context, not an action receipt or proof that a command executed; verify execution against the owning service and canonical receipt/history. Generation quality and model compatibility require separate provider acceptance; owned mock-model tests establish the request/provenance contract only.

---

## 3. Data Models & Schemas

### 3.1 JSONValue
A recursive, Sendable, Codable representation of arbitrary JSON data:
```swift
public enum JSONValue: Sendable, Codable, Equatable {
    case string(String)
    case number(Double)
    case bool(Bool)
    case object([String: JSONValue])
    case array([JSONValue])
    case null
}
```

### 3.2 Canonical Session Models (1:1 Chat)
```swift
public struct CanonicalTurn: Sendable, Codable, Equatable, Identifiable {
    public let turnId: String
    public let sessionId: String
    public let turnNumber: Int
    public let status: TurnStatus // inProgress, completed, failed, cancelled, needsHuman
    public let createdAt: Date
    public let completedAt: Date?
    public let steps: [CanonicalStep]
    public let rawVendorPayload: [String: JSONValue]?
}

public struct CanonicalStep: Sendable, Codable, Equatable, Identifiable {
    public let stepId: String
    public let stepNumber: Int
    public let status: StepStatus // running, completed, failed
    public let blocks: [CanonicalBlock]
    public let rawVendorPayload: [String: JSONValue]?
}

public struct CanonicalBlock: Sendable, Codable, Equatable, Identifiable {
    public let blockId: String
    public let kind: CanonicalBlockKind
    public let rawVendorPayload: [String: JSONValue]?
}

public enum CanonicalBlockKind: Sendable, Codable, Equatable {
    case userText(String)
    case assistantText(String)
    case reasoning(CanonicalReasoningBlock)
    case toolCall(CanonicalToolCall)
    case toolResult(CanonicalToolResult)
    case terminalCommand(CanonicalTerminalCommand)
    case filePatch(CanonicalFilePatch)
    case attachment(CanonicalAttachment)
}
```

### 3.3 Streaming Deltas
High-frequency deltas are coalesced by the backend before emission to client streams to prevent UI redraw storms (RFC-006 §4):
```swift
public struct CanonicalStreamingDelta: Sendable, Codable, Equatable {
    public let sessionId: String
    public let turnId: String
    public let stepId: String?
    public let blockId: String?
    public let deltaType: DeltaType
}

public enum DeltaType: Sendable, Codable, Equatable {
    case textDelta(String)
    case reasoningDelta(String)
    case toolCallDelta(callId: String, chunk: String)
    case terminalOutputDelta(String)
}
```

### 3.4 Approval Requests & Waterfalls
```swift
public struct CanonicalApprovalRequest: Sendable, Codable, Equatable, Identifiable {
    public let approvalId: String
    public let sessionId: String
    public let kind: ApprovalKind
    public let rawVendorPayload: [String: JSONValue]?
}

public enum ApprovalKind: Sendable, Codable, Equatable {
    case toolPermission(toolName: String, params: [String: JSONValue], explanation: String?)
    case structuredQuestionnaire(intent: String, questions: [CanonicalQuestionOption])
}
```

### 3.5 Plain Chat Bubble DTO (Threads)
```swift
public struct ClientThreadMessage: Sendable, Codable, Equatable, Identifiable {
    public let id: String
    public let threadId: String
    public let senderId: String
    public let senderName: String
    public let senderAvatarSeed: String?
    public let text: String
    public let timestamp: Date
    public let receipt: DeliveryReceiptState // pending, delivered, consumed, unverifiedFallback
    public let attachments: [CanonicalAttachment]
}
```

### 3.6 Client Summaries
- `ClientSessionSummary`: Metadata for active 1:1 sessions (machine, agent, workspace, status, avatarSeed).
- `ClientThreadSummary`: Group thread roster and unread count.
- `ClientProjectSummary`: Workspace directory tracked across distributed nodes.
- `ClientMemberDetail`: Operational attributes (model, mode, status, tmux session).
- `ClientAvatarInfo`: Deterministic avatar seed and customization tokens.

---

## 4. Unified Service Protocol (`PharosClientService`)

```swift
public protocol PharosClientService: Sendable {
    func fetchSessions() async throws -> [ClientSessionSummary]
    func fetchThreads() async throws -> [ClientThreadSummary]
    func fetchProjects() async throws -> [ClientProjectSummary]
    func fetchSessionHistory(sessionId: String) async throws -> [CanonicalTurn]
    func fetchThreadMessages(threadId: String) async throws -> [ClientThreadMessage]
    func fetchMemberDetail(name: String) async throws -> ClientMemberDetail

    // 1:1 Session actions (live streaming, steering, approvals)
    func sendSessionMessage(sessionId: String, text: String) async throws -> CanonicalTurn
    func steerSession(sessionId: String, text: String) async throws
    func resolveSessionApproval(sessionId: String, approvalId: String, decision: ApprovalDecision) async throws

    // Thread Roster actions (reliable delivery, fanout, receipts)
    func sendThreadMessage(threadId: String, text: String) async throws -> ClientThreadMessage

    // Member administration
    func setMemberMode(name: String, mode: String) async throws
    func setMemberModel(name: String, model: String) async throws
    func setMemberAvatar(name: String, avatar: ClientAvatarInfo) async throws
    func stopMember(name: String) async throws
    func reviveMember(name: String) async throws

    /// Async stream of real-time client events.
    func events() -> AsyncStream<PharosClientEvent>
}
```

---

## 5. Explicit Error Handling & Daemon Failure Recovery

In accordance with `GOAL.md` (Added 16:18):
- When a vendor backend daemon (e.g. Codex daemon) is unreachable or restarts:
  - Pharos **NEVER silently drops messages**.
  - Surfaces explicit error `PharosClientError.backendUnreachable(backend: String, reason: String)` to the client UI.
  - Emits `.backendError` event into the event stream.
  - For Threads, emits an error delivery receipt to the sender.
  - After restart, Pharos resumes only through verified owner/native Session identity. Confirmed-unsent queued work may dispatch; unconfirmed prior submissions remain uncertain and require reconciliation.

---

## 6. Deterministic Testing & Previews (`MockPharosClientService`)

`MockPharosClientService` provides an in-memory implementation of `PharosClientService`:
- Historically populated with fixture data for UI component testing (SwiftUI Previews path retired with the mac kit).
- Supports programmatic event emission via `emitEvent(_:)`.
- Supports explicit backend failure simulation via `setBackendFailure(backend:reason:)` to test error presentation and recovery paths deterministically.
