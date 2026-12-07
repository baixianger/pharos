---
summary: Vendor source notes and the maintained Session access quirks comparison for T3 Code, Orca and Pharos; runtime support stays version-scoped.
---

# Vendor integration research index

Check these files before researching any vendor again. One file per vendor (plus host references).

Start with [Session access quirks](../../providers/session-access-quirks.md) for the T3 / Orca / Pharos comparison: history, attach, resume, sending, ownership and direct/relay routing. Updated 2026-12-06; older vendor notes retain their own dates and evidence boundaries. The [T3 Code reference](t3code.md#execution-record-reference--2026-12-07) also compares T3 and Orca execution records, import, streaming and caching at fixed 2026-12-07 source revisions; this review did not execute either project. See the [Session event model](../../providers/session-event-model.md) for the Pharos contract.

| Vendor | Status source | Session id | Context % | Message push | Sub-agents |
| --- | --- | --- | --- | --- | --- |
| [Claude Code](claude-code.md) | command hooks (done, ADR-0016) | UUID from hook/statusline stdin | statusLine `context_window.used_percentage` | Node stream-json adapter; no TTY inject | SubagentStart/Stop `agent_id`, observe; steer via parent |
| [Codex](codex.md) | command hooks, one `/hooks` trust of global file | thread.id + sessionId | `last.totalTokens / modelContextWindow` (adapter bug: uses lifetime total) | Node-owned app-server turn/start/steer; external native queue requires the matching existing daemon and loaded thread; local delayed delivery observed, completion reconciliation and automatic unowned takeover remain open | child threads via spawn_agent, nest |
| [Cursor](cursor.md) | user `~/.cursor/hooks.json`; no waiting_human hook | conversation_id UUID | `preCompact` context_usage_percent (stale between compacts) | ACP session/prompt or `agent -p --resume` | Task-tool children; subagentStop unreliable |
| [Antigravity](antigravity.md) | hooks (stdin conversationId) | conversationId; App/CLI stores separate | not available yet (ACP lacks usage_update) | Node-owned `agy acp --stdio` | first-class, display-only |
| [DeepSeek Harness](deepseek-harness.md) | Node-managed isolated HTTP Host; runtime evidence is version-scoped | session-<uuid> | contextPressure.projectedTokens / contextWindow (mapped) | session/prompt queue/steer | subagentCatalog children |
| [OpenCode](opencode.md) | `opencode serve` SSE (no shell hooks) | serve session id | last assistant tokens / model.limit.context | POST /api/session/{id}/prompt | child sessions parentID |

## Host references (not vendors)

| Host | Role for Pharos | Note |
| --- | --- | --- |
| [T3 Code](t3code.md) | Reference for Node-owned headless sessions (spawn, shared Codex app-server, idle/release, approvals, resume, multi-provider capabilities) | Cited by [ADR-0019](../../adr/0019-ephemeral-headless-members.md); adopt guards, not T3’s long warm-idle UX |

| [Orca Session access](../../providers/session-access-quirks.md) | Reference for native history adoption, provider-specific runtime acquisition and host ownership checks | Fixed-source review only; arbitrary external live attach and cross-machine runtime behavior are not established |
