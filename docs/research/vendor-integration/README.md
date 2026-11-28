# Vendor integration research index (2026-11-28)

Check these files before researching any vendor again. One file per vendor (plus host references).

| Vendor | Status source | Session id | Context % | Message push | Sub-agents |
| --- | --- | --- | --- | --- | --- |
| [Claude Code](claude-code.md) | command hooks (done, ADR-0016) | UUID from hook/statusline stdin | statusLine `context_window.used_percentage` | Node stream-json adapter; no TTY inject | SubagentStart/Stop `agent_id`, observe; steer via parent |
| [Codex](codex.md) | command hooks, one `/hooks` trust of global file | thread.id + sessionId | `last.totalTokens / modelContextWindow` (adapter bug: uses lifetime total) | app-server turn/start/steer; open sessions via `codex queue` | child threads via spawn_agent, nest |
| [Cursor](cursor.md) | user `~/.cursor/hooks.json`; no waiting_human hook | conversation_id UUID | `preCompact` context_usage_percent (stale between compacts) | ACP session/prompt or `agent -p --resume` | Task-tool children; subagentStop unreliable |
| [Antigravity](antigravity.md) | hooks (stdin conversationId) | conversationId; App/CLI stores separate | not available yet (ACP lacks usage_update) | Node-owned `agy acp --stdio` | first-class, display-only |
| [DeepSeek Harness](deepseek-harness.md) | isolated dsh web adapter (unverified) | session-<uuid> | contextPressure.projectedTokens / contextWindow (mapped) | session/prompt queue/steer | subagentCatalog children |
| [OpenCode](opencode.md) | `opencode serve` SSE (no shell hooks) | serve session id | last assistant tokens / model.limit.context | POST /api/session/{id}/prompt | child sessions parentID |

## Host references (not vendors)

| Host | Role for Pharos | Note |
| --- | --- | --- |
| [T3 Code](t3code.md) | Reference for Node-owned headless sessions (spawn, shared Codex app-server, idle/release, approvals, resume, multi-provider capabilities) | Cited by [ADR-0019](../../adr/0019-ephemeral-headless-members.md); adopt guards, not T3’s long warm-idle UX |
