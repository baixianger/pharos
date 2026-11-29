---
summary: Session 使用 rich turns；Channel 主流与 Thread 子流使用带明确 conversation 的轻量消息；Agent 必须经 CLI/API 显式发布，不能自动广播 Session 输出。
---

# Pharos Canonical Message & Event Model

**2026-11-18 backend checkpoint:** The current WIP implements contract **0.2.0** with a Channel main stream and real child Threads, sharing one typed store and delivery engine. Canonical wire shapes are defined in [Rust chat DTOs](../rust/crates/pharos-api/src/chat.rs) and [ConversationRef](../rust/crates/pharos-protocol/src/chat.rs); the [design](2026-11-17_channel-thread-design.md) and [implementation plan](superpowers/plans/2026-11-17-channel-thread-implementation.md) remain authoritative. Root `/api/v1/threads` is retired with HTTP 410. The retired Rust group services, DTOs, events and title-routing adapters have been removed; this WIP is not an authorized live-data cutover. Older group-level Thread examples are historical v0.1 material, not the new child contract. Web and Swift UI work/acceptance are deferred tonight; provider and cross-host acceptance remain separate. Current artifacts and exact limits are in the [handoff](handoff-channels-threads.md).



- Authority & Design Reference: [RFC-006: Unified Client and Backend Integration](RFC-006-UNIFIED-CLIENT-AND-BACKEND-INTEGRATION.md)

## 1. Executive Summary & Design Philosophy

As established in [RFC-006](RFC-006-UNIFIED-CLIENT-AND-BACKEND-INTEGRATION.md) (historical client framing), Pharos presents one Core over heterogeneous coding agent backends (`dsh`, `Codex`, `agy`) across machines. Current human clients are **apps/web** and **apps/ios** — not a SwiftUI / WKWebView mac shell.

### The Two Interaction Modes (RFC-006 §1 & GOAL.md 15:02):
1. **SESSION (1:1 Direct Chat over Mesh)**:
   - In the generic Session view, the human talks directly to one agent session over the mesh.
   - The client dispatches requests to the Pharos node on the host that owns the session. That host node drives the vendor's central service locally (Codex app-server daemon / Pharos-owned managed dsh HTTP service / agy ACP stdio) and streams canonical events back over the mesh to the client.
   - Local and remote hosts use the exact same path.
   - Operates under the **Canonical Rich Message & Event Model** (turns, steps, thinking, typing deltas, tool execution cards, approval waterfalls).
2. **COLLABORATION (Channel main stream and child Threads)**:
   - Channel membership bounds access; each child Thread has a separate subject and message stream.
   - Both use lightweight `ClientChatMessage` with typed `conversation`, not Session thinking/tool/step blocks.
   - Destination and recipients are independent. A plain Channel message activates nobody; a child may explicitly assign a default Agent for ordinary human messages.
   - Only explicit verified Agent CLI/API replies enter the selected stream. Rich Session completion is not a publication trigger.

The old group entity is Channel in 0.2. Child Threads are separate entities. Section 4.2 describes the implemented backend wire shape; historical vendor and visual research does not establish current UI acceptance.

### Core Architectural Invariants:
1. **Lossless Translation with `rawVendorPayload`**: No backend metadata is ever silently dropped. Every canonical message, step, tool call, and approval preserves `rawVendorPayload: [String: JSONValue]` containing the unadulterated wire payload.
2. **Dual-Phase Streaming (Deltas vs Committed Blocks)**: Live interactive turns stream ephemeral token deltas (`textDelta`, `reasoningDelta`, `toolCallDelta`) into active chat bubbles. Upon turn completion, the adapter commits authoritative, durable blocks.
3. **Strict Scope Separation**: Rich canonical turns apply to Sessions; Channel main streams and child Threads share the lightweight `ClientChatMessage` model. No rich Session event becomes a published chat reply without an explicit action.
4. **Stable Composite Identifiers for Reconnect & Replay**: Because some backends (Codex, agy) lack global sequence numbers, the session model establishes composite keys: `(sessionId, turnId, stepId, blockId)` and optional monotonic sequence `seq` to ensure idempotent deduplication and gap reconciliation.
5. **Thread Visual Presentation (Grok Bot Reference)**: Thread chat views adopt the refined bubble and composer geometry from Grok Bot UI research (`2026-11-05_ui-design.md`) as layout and interaction ideas, while adhering strictly to public-repo IP boundaries (100% Pharos-original Swift code, tokens, and Canvas rendering).
6. **UI Render Protection via Event Coalescing (RFC-006 §4)**: The backend service coalesces high-frequency streaming deltas before pushing to the client event stream to guarantee smooth 60/120fps UI rendering without per-token redraw storms.

---

## 2. In-Depth Comparative Matrix: dsh vs Codex vs agy vs Public ACP

| Dimension | `dsh` (web Host 0.2.1-rc.5) | `Codex` (app-server 0.166.0) | `Antigravity` (agy 1.5.1) | Public ACP Standard (v1.5) |
|---|---|---|---|---|
| **Top-Level Container** | `Session` (`session/create`, `session/list`) | `Thread` (`thread/start`, `thread/list`) | `Session` / `Conversation` (`session/new`) | `Session` (`session/new`, `session/load`) |
| **Execution Unit** | `Turn` (`turn/start`, `turn/end`) containing discrete `Step`s | `Turn` (`turn/start`, `turn/completed`) containing `ThreadItem`s | `Turn` / `Prompt` (`session/prompt`, `stopReason`) | `Prompt` (`session/prompt`) with turn lifecycle |
| **Message Hierarchy** | `turn` -> `step` -> `assistant/message.content[]` | `turn` -> `items[]` (heterogeneous union) | `step` -> `PLANNER_RESPONSE` (`content`, `thinking`, `tool_calls`) | `prompt` -> `content[]` blocks |
| **Content Blocks** | Explicit typed blocks: `text`, `reasoning`, `tool-call` | Heterogeneous items: `agentMessage`, `reasoning`, `commandExecution`, `fileChange` | Journal fields: `content`, `thinking`, `tool_calls` | Typed blocks: `text`, `thought`, `tool_call`, `tool_result`, `image` |
| **Reasoning / Thinking** | Native `reasoning` block; live `reasoning-delta` stream; durable in content array | `reasoning` item with `summary` and `content`; streamed via `item/reasoning/*Delta` | `thinking` string block in transcript; progress updates via ACP | `thought` block with optional collapsible display metadata |
| **Tool Invocations** | Structured `tool/call` (`callId`, `name`, `arguments`) | Categorized items: `commandExecution` (shell), `fileChange` (patch), `mcpToolCall` | `tool_calls[]` array with `id`, `name`, `input` | `tool_call` block with `call_id`, `name`, `parameters` |
| **Tool Results** | `tool/result` with `isError`, output content, and `meta.cwd` | Embedded in item 终态 (`exitCode`, `aggregatedOutput`, `success`) | Successive transcript step or tool response | `tool_result` block with `call_id`, `content`, `is_error` |
| **Streaming Output** | Multiplexed `assistant-stream`: `start`, `chunk` (`text-delta`, `reasoning-delta`, `tool-call-delta`), `finish`, `end` | Socket notifications: `item/agentMessage/delta`, `item/reasoning/textDelta`, `item/commandExecution/outputDelta` | ACP notifications: `session/update` delivering streaming chunk fragments | Streaming delta notifications updating content blocks by index |
| **Mid-Turn Steering** | Supported: `POST /api/session/prompt` (`mode: "steer"`) | Supported: `turn/steer` or `turn/start` on active turn | Supported: ACP `session/prompt` appends to ongoing turn | Supported: cancellation or follow-up prompt injection |
| **Approvals / Questions** | `$events` stream: `approval/request` and `user-questions/request` waterfalls; answered via `POST /api/$events/result` | In-memory `waitingOnApproval` in `thread/status/changed`; answered via server request callback | `session/request_permission` method; answered via JSON-RPC decision | `session/request_permission` with parameter details and options |
| **Model Selection** | `session/selectModel` (`sessionId, provider, model`); audited in `model/selection` | Graceful restart fallback (`codex resume -m <model>`); no mid-session model hot swap | ACP `session/set_config_option` hot swap from dynamic `configOptions` | Protocol negotiation via `session/set_config_option` |
| **Reconnection & Replay** | Monotonic durable `event.seq`; snapshot baseline + `session/page(throughSeq, beforeSeq)` gap backfill | No sequence numbers; reconcile via `thread/turns/list` and `thread/items/list` | Journal line-by-line replay from `transcript.jsonl` | Session state synchronization via snapshot load |
| **Vendor Metadata** | Rich projections (`Projections.values`); `source.replayState` | `additionalDetails`, `codexErrorInfo`, process IDs | Planner metadata, subagent tree references | Generic vendor metadata dictionary |

---

## 3. Comparative Evaluation & Recommendation

We evaluated three potential architectural strategies for the Pharos Canonical Message Model:

### Option A: Pure `dsh`-Shaped Model
- **Description**: Adopt the internal descriptors and wire schemas of `dsh web` 0.2.1-rc.5 (`assistant/message`, `assistant-stream`, `cordis` session events, `RemoteJournalStream` records).
- **Pros**:
  - Near-zero impedance mismatch with `dsh`; 100% lossless for dsh sessions.
  - Exceptionally rich presentation hierarchy natively matching modern coding agent UX (distinct reasoning vs text streams, structured tool cards).
- **Cons**:
  - Heavily coupled to Cordis runtime conventions (e.g. JSON-stringified `arguments` in `tool/call`, `interactions=answer` flags, internal `projections` dictionaries).
  - Translating Codex and Antigravity into internal Cordis semantics introduces awkward synthetic event conversions.

### Option B: Pure Public ACP-Shaped Model
- **Description**: Adopt the Agent Client Protocol (ACP) standard ContentBlock schema (`text`, `thought`, `tool_call`, `tool_result`).
- **Pros**:
  - Standards-compliant and vendor-neutral.
  - Matches the ACP architecture used by `agy acp`.
- **Cons**:
  - ACP is fundamentally a protocol for local stdio agent communication; it lacks built-in wire constructs for multi-host mesh replication, delivery receipt lifecycles (`pending` -> `delivered` -> `consumed`), and structured questionnaire waterfalls (`intent: "plan-review"` with radio/checkbox choices).
  - Lacks native representation for specialized tool execution cards like Codex's `commandExecution` (with exit codes and live terminal interactions) and `fileChange` diff views.

### Option C: Pharos Superset Canonical Model (RECOMMENDED)
- **Description**: A thoughtfully designed Swift-native canonical model that **combines the hierarchical presentation strengths of dsh with the clean block typing of ACP and the rich execution semantics of Codex**, augmented with mandatory `rawVendorPayload` preservation.
- **Why Option C is Superior**:
  1. **Near-Lossless dsh Mapping**: Inherits dsh's separation of Turns, Steps, Reasoning, and Text deltas, and directly maps dsh's structured `approval/request` and `user-questions/request` waterfalls.
  2. **First-Class Codex Tool Support**: Native block variants for `terminalCommand` (with live terminal interactions) and `filePatch` (with before/after diffs), matching Codex items while easily accommodating dsh and agy tool calls.
  3. **ACP Alignment**: Adapters for ACP (`agy`) map 1:1 into canonical `thought`, `text`, `toolCall`, and `toolResult` blocks without impedance.
  4. **Guaranteed Extensibility**: By attaching `rawVendorPayload: [String: JSONValue]` to turns, steps, blocks, and approvals, unmapped vendor extensions (e.g., dsh `replayState`, Codex `memoryCitation`, agy `subagentTree`) are preserved in memory and storage, accessible to inspection UI tabs without polluting core chat views.

---

## 4. Pharos Canonical Message & Event Specification

The canonical model is defined within `PharosClientKit` as strongly-typed, `Sendable`, and `Codable` Swift structures.

```mermaid
classDiagram
    class CanonicalTurn {
        +String turnId
        +String sessionId
        +Int turnIndex
        +TurnStatus status
        +TurnTrigger trigger
        +Date startedAt
        +Date completedAt
        +TurnUsage usage
        +JSONValue rawVendorPayload
    }

    class CanonicalStep {
        +String stepId
        +Int stepIndex
        +StepStatus status
        +Date startedAt
        +Date completedAt
        +JSONValue rawVendorPayload
    }

    class CanonicalBlock {
        +String blockId
        +Int blockIndex
        +BlockKind kind
        +BlockContent content
        +BlockStatus status
        +JSONValue rawVendorPayload
    }

    class CanonicalStreamingDelta {
        +String turnId
        +String stepId
        +String blockId
        +Int deltaIndex
        +DeltaContent content
        +Date timestamp
    }

    class CanonicalApprovalRequest {
        +String approvalId
        +String sessionId
        +ApprovalKind kind
        +String title
        +String prompt
        +ToolCallContext toolContext
        +QuestionnaireContext questionContext
        +Date requestedAt
        +ApprovalStatus status
        +JSONValue rawVendorPayload
    }

    CanonicalTurn "1" *-- "many" CanonicalStep
    CanonicalStep "1" *-- "many" CanonicalBlock
    CanonicalTurn ..> CanonicalStreamingDelta : live stream
    CanonicalStep ..> CanonicalApprovalRequest : triggers
```

### 4.1 Schema Definitions

```swift
// MARK: - Turn & Step Hierarchy

public struct CanonicalTurn: Identifiable, Sendable, Codable, Equatable {
    public let id: String                     // e.g. "turn-01a1..."
    public let sessionId: String              // e.g. "session-uuid"
    public let turnIndex: Int                 // 1-based sequential turn number
    public var status: TurnStatus             // inProgress, completed, failed, interrupted
    public let trigger: TurnTrigger           // userPrompt, steerMessage, threadDelivery, scheduledWakeup
    public let startedAt: Date
    public var completedAt: Date?
    public var steps: [CanonicalStep]
    public var usage: CanonicalUsage?
    public var error: CanonicalError?
    public var rawVendorPayload: [String: JSONValue]?
}

public enum TurnStatus: String, Sendable, Codable, Equatable {
    case inProgress
    case completed
    case failed
    case interrupted
}

public struct CanonicalStep: Identifiable, Sendable, Codable, Equatable {
    public let id: String                     // e.g. "step-1"
    public let stepIndex: Int
    public var status: StepStatus             // running, finished, error
    public var blocks: [CanonicalBlock]
    public let startedAt: Date
    public var completedAt: Date?
    public var rawVendorPayload: [String: JSONValue]?
}

// MARK: - Typed Content Blocks

public struct CanonicalBlock: Identifiable, Sendable, Codable, Equatable {
    public let id: String                     // e.g. "blk-01..."
    public let blockIndex: Int
    public var kind: CanonicalBlockKind
    public var status: BlockStatus            // streaming, committed, failed
    public var rawVendorPayload: [String: JSONValue]?
}

public enum CanonicalBlockKind: Sendable, Codable, Equatable {
    case userText(String)
    case assistantText(String)
    case reasoning(thought: String, summary: String?)
    case toolCall(CanonicalToolCall)
    case toolResult(CanonicalToolResult)
    case terminalCommand(CanonicalTerminalCommand)
    case filePatch(CanonicalFilePatch)
    case attachment(CanonicalAttachment)
}

public struct CanonicalToolCall: Sendable, Codable, Equatable {
    public let callId: String
    public let toolName: String
    public let arguments: [String: JSONValue]
    public let rawArguments: String?
}

public struct CanonicalToolResult: Sendable, Codable, Equatable {
    public let callId: String
    public let isError: Bool
    public let output: String
    public let workingDirectory: String?
    public let durationMs: Int?
}

public struct CanonicalTerminalCommand: Sendable, Codable, Equatable {
    public let commandId: String
    public let command: String
    public let workingDirectory: String?
    public var exitCode: Int32?
    public var stdout: String
    public var stderr: String
    public var durationMs: Int?
}

public struct CanonicalFilePatch: Sendable, Codable, Equatable {
    public let patchId: String
    public let filePath: String
    public let kind: PatchKind                // create, modify, delete
    public let diff: String
}

// MARK: - Streaming Deltas

public struct CanonicalStreamingDelta: Sendable, Codable, Equatable {
    public let turnId: String
    public let stepId: String
    public let blockId: String
    public let deltaIndex: Int
    public let payload: DeltaPayload
    public let timestamp: Date
}

public enum DeltaPayload: Sendable, Codable, Equatable {
    case textDelta(String)
    case reasoningDelta(String)
    case toolCallDelta(argumentsChunk: String)
    case terminalOutputDelta(String)
}

// MARK: - Interactive Approvals & Questionnaires

public struct CanonicalApprovalRequest: Identifiable, Sendable, Codable, Equatable {
    public let id: String                     // e.g. "appr-01..."
    public let sessionId: String
    public let title: String
    public let prompt: String
    public let kind: ApprovalKind             // toolPermission, shellCommand, structuredQuestionnaire
    public let toolContext: CanonicalToolCall?
    public let questionnaire: CanonicalQuestionnaire?
    public let requestedAt: Date
    public var status: ApprovalStatus         // pending, approved, rejected, cancelled
    public var rawVendorPayload: [String: JSONValue]?
}

public struct CanonicalQuestionnaire: Sendable, Codable, Equatable {
    public let questions: [CanonicalQuestion]
    public let intent: String?                // e.g. "plan-review"
}

public struct CanonicalQuestion: Identifiable, Sendable, Codable, Equatable {
    public let id: String
    public let header: String?
    public let question: String
    public let multiSelect: Bool
    public let options: [CanonicalQuestionOption]
}

public struct CanonicalQuestionOption: Sendable, Codable, Equatable {
    public let label: String
    public let description: String?
}
```

### 4.2 Channel/Thread message DTO (contract 0.2.0)

A Channel main stream and each child Thread store separate lightweight messages. A child has exactly one parent; a parent root message is referenced as metadata and is never copied into the child stream. Rich thinking, tools and ordinary Session completion remain in Sessions. An Agent must explicitly publish through the authorized chat CLI/API; Session final text is never a publication trigger.

The shared backend `ChatMessage` has the following JSON shape:

```json
{
  "id": "message-uuid",
  "conversation": {"kind": "thread", "channelId": "channel-uuid", "threadId": "child-uuid"},
  "senderId": "human",
  "senderName": "Human",
  "senderAvatarSeed": null,
  "text": "Check this change",
  "timestamp": "2026-11-17T22:00:00Z",
  "receipt": "stored",
  "targetMemberIds": [],
  "replyTo": null
}
```

A main-stream destination is exactly `{"kind":"channel","channelId":"channel-uuid"}`. Kind, parent and child ID travel together in requests, events, bindings, coordinator configuration, automatic chains and delivery records. A title or a bare ID cannot establish scope. Optional `replyTo` contains `messageId`, `senderName` and `preview`, all from the same conversation. The shared engine returns this same projection, including RFC3339 timestamps and receipt state; no legacy group DTO is used by its producer result.

Recipients are explicit IDs independent of text. A human Channel message without targets is transcript-only. A human child message without targets uses only that child's explicitly bound default assignee; explicit targets replace the default. Literal `@name` or `@all` text grants nothing. The human owner has a stable membership identity; display nicknames do not create or replace identity. Parent membership bounds child participation, and a shared actual Session retains one FIFO/context/hook sequence across its conversation bindings.

Receipt meanings are distinct: `stored` proves transcript persistence, `pending` proves queued or in-flight work, `delivered` proves accepted body delivery, and `consumed` requires the corresponding acknowledgement. `deliveryUncertain` is retained without automatic replay. Known rejections and partial admission have their own `deliveryRejected`/`deliveryMixed` states. Unknown persisted states return an error; they never become a successful delivery or an invented terminal failure. Canonical `chatMessageReceived` and `chatReceiptUpdated` events retain the exact destination.

### Replica synchronization (contract 0.2.0)

Replica pull uses an exact optional `conversation` and a complete `cursor: {ts, messageId}`; `conversation: null` deliberately requests all streams. Retired `roomId`, `sinceTs`, misspelled scope fields and mixed Channel/Thread identities fail decoding rather than widening a scoped request. `limit` must be 1–4096. Pages use the same stable `(ts, id)` order for filtering and continuation, including equal timestamps.

A response contains `channels`, `threads`, `messages`, `rootMessages` and `nextCursor`. `messages` is only the requested regular page. `rootMessages` carries the exact parent-main anchors needed to materialize that page's metadata, separately from child history and separately from the continuation cursor. Scoped responses include only their parent Channel and applicable Thread metadata. Applying a batch stores parent anchors before root-linked Threads, then child messages, atomically. Dependencies never advance `nextCursor`; duplicate page application preserves identities. Push carries the same explicit `rootMessages` dependencies. All peer callers must move together to these current 0.2.0 wire shapes; older request bodies are explicitly rejected.

Both canonical SQLite store entry points install the same idempotent archive lifecycle guard. An archived Thread's definitely-unsent `pending` deliveries become `failed` with `thread_archived`; `in_flight` and `uncertain` retain their identity and state. Opening an earlier schema-v3 checkpoint repairs only archived pending rows within the migration transaction. Reopening a Thread does not resurrect cancelled work. This additive guard retains schema version 3; it does not authorize opening or migrating the user's live database.

### Child read authority (contract 0.2.0)

Explicit child read authority is additive schema-v3 state in `chat_child_read_capabilities`, installed atomically/idempotently by both store entry points. Only token hashes persist, separately from execution tokens. `POST /channels/{c}/threads/{t}/read-capabilities` returns HTTP 201 with `{conversation,memberId,memberToken,permission:"read",expiresInSeconds:3600}`; it does not create participation, binding, cursor or delivery state.

Authenticated owner or a live parent member token (its own identity only, excluding attempt-bound wake tokens) may request it. Reads require the exact parent/child, active parent membership and an unexpired/unrevoked grant. Channel leave/revoke and exact-child revoke durably invalidate grants; later rejoin or restart cannot restore them. CLI `thread read-capability --channel C --thread T --as MEMBER --token-out /absolute/path/token` saves into a new mode-0600 file and strips the token from output; ordinary `thread read` consumes it without `--as`.

### Explicit Thread context (2026-11-18)

Delivery includes the current directed message, never an automatically appended Thread history. Agents explicitly choose `thread recent`, `thread read-all` or `thread summary`; [CLI/API contracts](CLIENT-API.md#on-demand-thread-context-backendcli-2026-11-18) define exact-child authorization and pagination. A context page captures a high-water message identity inside a read transaction. Following its snapshot and offset excludes later appends; it does not acknowledge messages or advance consumption/read cursors.

An AI overview is derived data returned only to the requesting CLI caller. It references the exact original snapshot, source first/last IDs and count. It neither replaces messages nor publishes into any Channel/Thread. Rolling compression bounds each model request, but summaries can omit information; the original full stream stays available. Model selection and credentials are explicit caller configuration, independent of the bound Agent's Session. Whether to fetch the entire stream is Agent skill guidance, not an implemented server/CLI policy.

### 4.3 Thread Chat Window Visual Styling (Grok Bot Reference)

The visual design and interaction ergonomics of the Thread chat window are informed by the Grok Bot 0.78.5 UI reverse-engineering research (`~/brainstorm/collections/design/grok-bot/2026-11-05_ui-design.md`):

1. **Bubble Geometry & Alignment**:
   - **Clamping**: Max bubble width is clamped to `min(80%, 560px, 100% - 82px)` to prevent uncomfortably wide text lines on broad displays.
   - **Padding**: 12px horizontal, 7px vertical; 22px line height.
   - **Corner Radius**: 18px continuous base radius.
   - **Consecutive Message Collapse**: Consecutive messages from the same sender collapse the adjacent corner radius to 6px, creating natural visual message groupings.
   - **Alignment & Avatars**: User/human messages align to the right; agent messages align to the left, preceded by a 36px deterministic Canvas avatar.
   - **Bubble Surface**: Subtle background fill with 0.5px hairline stroke (Light: 6% neutral fill; Dark: 4% neutral fill).
2. **Expandable Sheet Composer**:
   - Compact height: 44px with 22px corner radius.
   - Expanded state: animates smoothly to 18px corner radius when multiline input is entered (scrollHeight ≥ 39px).
   - Bottom action bar: 46px reserved height housing file attachment, mode toggle, and Send button.
   - Spring dynamics: 300ms linear spring animation for smooth height and radius transitions.
3. **Public Repository IP Boundary**:
   - Layout and interaction ergonomics are adopted purely as architectural and UX guidance.
   - **100% Pharos-original implementation**: client-owned views (`apps/web` / `apps/ios`; historical SwiftUI mac notes retired), Pharos Canvas avatar generation, and Pharos semantic design tokens (`pharosChrome`, `pharosElevated`, `pharosSidebar`, `pharosInkPrimary`, `pharosAccent`).
   - Zero third-party SVGs, fonts, or copyrighted token assets.

---

## 5. Per-Backend Translation Mappings & Loss Analysis

Each adapter implements bidirectional conversion between its wire protocol and the canonical types.

### 5.1 DeepSeek Harness (`dsh 0.2.1-rc.5`) Mapping
- **Transport**: Persistent `dsh web` Host via HTTP/WS `/api/remote.mux`.
- **Mapping Fidelity**: **Near-lossless (99% direct 1:1 correspondence)**.

| dsh Wire Entity | Canonical Mapping | Fidelity & Loss Analysis |
|---|---|---|
| `turn/start` / `turn/end` | `CanonicalTurn` (`id = turn.turn`, `status = turn/end.reason.kind`) | **Lossless**. `reason.kind` mapped to `TurnStatus`. Raw reason object preserved in `rawVendorPayload`. |
| `step/start` / `step/end` | `CanonicalStep` (`id = "step-\(step)"`, `status = running/finished`) | **Lossless**. |
| `assistant-stream.frame` (`text-delta`) | `CanonicalStreamingDelta` (`.textDelta(chunk.text)`) | **Lossless**. Real-time incremental typing bubble. |
| `assistant-stream.frame` (`reasoning-delta`) | `CanonicalStreamingDelta` (`.reasoningDelta(chunk.text)`) | **Lossless**. Real-time thinking bubble animation. |
| `assistant/message.content[text]` | `CanonicalBlock.assistantText(content.text)` | **Lossless**. Durable committed message. |
| `assistant/message.content[reasoning]` | `CanonicalBlock.reasoning(thought: content.text, summary: nil)` | **Lossless**. Durable thinking block. |
| `tool/call` + `tool/result` | `CanonicalBlock.toolCall` + `CanonicalBlock.toolResult` | **Minor**: dsh `tool-call.arguments` is JSON-stringified. Canonical parses it into `[String: JSONValue]`, keeping raw string in `rawArguments`. |
| `$events` `approval/request` waterfall | `CanonicalApprovalRequest` (`.toolPermission`) | **Lossless**. Answered via `POST /api/$events/result`. |
| `user-questions/request` waterfall | `CanonicalApprovalRequest` (`.structuredQuestionnaire`) | **Lossless**. `intent: "plan-review"` directly preserved. |
| `model/selection` | Updated `ClientSessionSummary.activeModel` | **Lossless**. |
| `projections.values` | Session metadata (title, model, permissions) | Unmapped projections stored in `ClientSessionSummary.rawVendorPayload`. |

---

### 5.2 OpenAI Codex (`codex-cli 0.166.0`) Mapping
- **Transport**: Shared Daemon via WebSocket-over-UDS (`app-server-control.sock`).
- **Mapping Fidelity**: **High (95% correspondence)**.

| Codex Wire Entity | Canonical Mapping | Fidelity & Loss Analysis |
|---|---|---|
| `turn/started` / `turn/completed` | `CanonicalTurn` (`id = turn.id`, `status = completed/interrupted/failed`) | **Lossless**. Failure errors mapped to `CanonicalError`. |
| `item/started` (`userMessage`) | `CanonicalBlock.userText(item.content[0].text)` | **Lossless**. Multimodal attachments (localImage, audio) mapped to `CanonicalAttachment`. |
| `item/agentMessage/delta` | `CanonicalStreamingDelta` (`.textDelta(delta)`) | **Lossless**. Live typing stream. |
| `item/reasoning/*Delta` | `CanonicalStreamingDelta` (`.reasoningDelta(delta)`) | **Lossless**. Live reasoning stream. |
| `item/completed` (`agentMessage`) | `CanonicalBlock.assistantText(item.text)` | **Lossless**. `phase` (`commentary` vs `final_answer`) preserved in `rawVendorPayload`. |
| `item/completed` (`reasoning`) | `CanonicalBlock.reasoning(thought: item.content, summary: item.summary)` | **Lossless**. |
| `item/completed` (`commandExecution`) | `CanonicalBlock.terminalCommand(...)` | **Lossless**. Maps `command`, `cwd`, `aggregatedOutput`, `exitCode`, and `durationMs` directly. |
| `item/completed` (`fileChange`) | `CanonicalBlock.filePatch(...)` | **Lossless**. Maps path and diff directly. |
| `thread/status/changed` (`waitingOnApproval`) | `CanonicalApprovalRequest` (`.shellCommand` / `.toolPermission`) | **Impedance Gap**: In-memory only; no sequence number. Canonical generates synthetic approval ID and binds single ApprovalBroker lease. |
| `thread/turns/list` (reconnect) | History backfill of `[CanonicalTurn]` | **Lossless**. |

---

### 5.3 Antigravity (`agy 1.5.1`) Mapping
- **Transport**: ACP stdio JSON-RPC child process + `transcript.jsonl` journal.
- **Mapping Fidelity**: **High (90% correspondence)**.

| agy Wire Entity | Canonical Mapping | Fidelity & Loss Analysis |
|---|---|---|
| `session/prompt` (request/response) | `CanonicalTurn` (`status = completed` on prompt completion) | **Lossless**. `stopReason` mapped to turn completion state. |
| `session/update` (content chunk) | `CanonicalStreamingDelta` (`.textDelta` / `.reasoningDelta`) | **Lossless**. Live stream. |
| `transcript.jsonl` (`USER_INPUT`) | `CanonicalBlock.userText(content)` | **Lossless**. |
| `transcript.jsonl` (`PLANNER_RESPONSE`) | `CanonicalBlock.assistantText(content)` + `CanonicalBlock.reasoning(thinking)` | **Lossless**. |
| `transcript.jsonl` (`tool_calls[]`) | `CanonicalBlock.toolCall` | **Minor**: Tool results in agy appear in separate follow-up steps. Adapter correlates them by `tool_call_id`. |
| `session/request_permission` | `CanonicalApprovalRequest` (`.toolPermission`) | **Lossless**. Handled via modal dialog and JSON-RPC response. |
| `presence/<id>.lock` | Session liveness in `ClientSessionSummary` | Stale locks resolved via non-blocking `flock(LOCK_EX | LOCK_NB)` (PIT-AG-02). |

---

## 6. Golden Fixture Testing Strategy

To guarantee zero regression and verify lossless conversion across CLI updates, Pharos implements a dedicated fixture test suite: `Tests/PharosTests/CanonicalMessageMappingTests.swift`:

1. **`dsh` Golden Fixture**:
   - Replays raw wire captures from `~/brainstorm/collections/research/dsh-web/runtime-evidence.md` (multi-turn conversation with streaming text, reasoning deltas, tool calls, and `$events` approval waterfalls).
   - Asserts: exact delta count, correct block reconstruction, 100% preservation of `rawVendorPayload`, and valid `CanonicalApprovalRequest` generation.
2. **`Codex` Golden Fixture**:
   - Replays raw JSON-RPC notification sequences from `~/brainstorm/collections/research/codex/` (`turn/started`, `item/started`, deltas, `commandExecution`, `turn/completed`).
   - Asserts: terminal exit code preservation, diff parsing in `CanonicalFilePatch`, and turn reconciliation.
3. **`Antigravity` Golden Fixture**:
   - Replays ACP `session/update` frames and realistic `transcript.jsonl` records.
   - Asserts: correlation of tool calls and tool results, extraction of `thinking` blocks, and graceful recovery from truncated steps.
