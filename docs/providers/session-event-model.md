---
summary: Node projects provider-native execution into canonical Session turns; clients render the same scoped data without assuming every provider exposes the same events or controls.
---

# Session execution events

This contract describes the Node Session data path for Web, TUI and other clients. It does not assert that a particular release, provider or deployment has passed end-to-end acceptance. The canonical Rust definitions and OpenAPI snapshots are authoritative: `rust/crates/pharos-api/src/lib.rs` and `contracts/openapi/`. The Session API and transport are described in [OpenAPI workflow](../api/openapi-workflow.md); provider-specific lifecycle limits are in [Session access quirks](session-access-quirks.md).

## Data and identity

A provider adapter translates events from its own protocol into `CanonicalTurn` and ordered `TurnPart` values. A turn carries its session and turn IDs, status, timestamps, assistant text and parts. Existing parts represent user text, assistant text, reasoning, tool call, usage, error and step. Tool results are attached to a `ToolCall` using the provider's actual call identity; a result is not a new human message. Usage contains only reported token fields: a context limit, cost or success must not be inferred from absent data. Approval requests are separate correlated interactions; a rendered tool event is not permission to execute it.

Keep the provider and provider-instance identity with the native session identity. Preserve actual turn, tool-call and approval/request IDs in their proper scope; names, titles and call IDs alone do not identify an instance or authorize another connection. Source, owner and workspace checks still govern reading, resuming, sending and answering approvals independently. A discovered transcript does not grant ownership of its writer.

The Node owns adapter connection, source validation, authorization and durable lifecycle/receipt state. The Node API exposes bounded history and current state; `/api/v1/sessions/{id}/history-page` is a paged history route, and available live API/WS notifications must be interpreted according to their respective contract. Web and TUI consume those scoped results and render them; neither should parse a provider's private wire format or infer a writable session from visible history. DSH is a useful execution-display reference, not the common wire format. TUI colors, glyphs and local caches are presentation choices, not Web API requirements.

## Reported subagents

A tool call may include optional `subagent` metadata with `parentNativeSessionId` and `children`. Each child has its actual `nativeSessionId` and, when reported, a `status` and `message`. This remains one `toolCall` part correlated by the provider's `callId`; it introduces no new part tag. Older persisted tool calls without this field continue to deserialize.

The parent tool call's completion and a child's execution status are separate. A completed dispatch call can leave a child running. Retain unknown or missing child states as unknown; a child message is a parent-reported observation, not an independently subscribed child transcript. Native IDs preserve correlation within provider instance/machine scope and do not grant child read, send, resume or interrupt authority.

The Codex adapter projects its reported collaboration-call receivers and agent states through the same function for history and live updates. Do not invent hierarchy from a tool title containing “agent”, “task” or “delegate”; unsupported providers may still expose ordinary tool text. Web and TUI can share this typed projection while presenting it differently. Fresh native subagent lifecycle acceptance remains separate from projection and rendering unit tests.

## Client reconciliation

Treat a running turn's parts as a replaceable snapshot scoped to its session and turn. Replace older partial state with a newer accepted snapshot instead of appending the same tool repeatedly; reconcile the terminal turn by identity and avoid displaying both a partial and its final copy. This is a client handling rule, not a promise that every provider streams every part.

Load history by the supplied cursor and preserve its source/snapshot scope; handle stale cursors by refreshing the latest page instead of mixing snapshots. On disconnect, resynchronize through authorized reads and receipts. A missing reply or unknown submission outcome does not authorize replaying the prompt. Clear scoped cached content when access is revoked or the active account/workspace changes. Actual delivery completion requires an applicable receipt; a notification or successful connection is not that receipt.

Expose model, effort, permission mode, interrupt, queue and approval controls only where the current provider instance advertises and supports the specific operation. A session-scoped stop is not a turn-correlated interrupt. Unknown fields and incomplete events remain unknown; do not generate fake steps, tool outcomes or progress.

## Provider coverage

| Provider | Discovered non-owned history | Managed execution projection | Boundary |
| --- | --- | --- | --- |
| Codex | Source-bound local paged reader | Text, reasoning and reported command/file events | External writer queue and exact reconciliation have separate limits. |
| Claude Code | Source-bound local paged reader; structured projection under development | Native text, thinking, tools and usage under development | Tool results require exact native call identity; current Node-to-client end-to-end acceptance **unverified**. |
| DSH | This paged reader does not support non-owned DSH history | Managed journal projects text, steps, tools, reasoning and reported usage | Current five-provider client-rendering acceptance **unverified**. |
| Antigravity | Discovery is separate from history support | ACP structured projection under development | Surface data alone does not establish timeline parts; native ownership and version remain separate. |
| OpenCode | Non-owned history is not supported by this paged reader | HTTP/SSE structured projection under development | v1 cannot safely attribute structured events to a prompt without a verified message binding; current real-provider acceptance **unverified**. |

Provider schemas evolve. Consult the current [Codex source](https://github.com/openai/codex), [Claude tool protocol](https://platform.claude.com/docs/en/agents-and-tools/tool-use/handle-tool-calls), [Agent Client Protocol](https://agentclientprotocol.com/protocol/overview), and [OpenCode session events](https://github.com/anomalyco/opencode/blob/dev/packages/schema/src/session-event.ts) when changing adapters. DSH uses its own native protocol and version-scoped observations. Research evidence is retained in `internal/research/tui-review-20261207/provider-rendering-audit.md` and `internal/research/tui-review-20261207/reference-comparison/`; those records do not establish deployment or runtime acceptance.
