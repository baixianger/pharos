---
summary: Per-vendor hook events, stdin JSON fields, and config formats mapped to ADR-0016's five display states; Claude Code and Codex share verified session_id and hook_event_name on stdin for one-time frictionless hook install; Node translates vendor_session_id to pharos_session_id.
---

# ADR-0016 companion: vendor hook → agent status mapping

Companion to [0016-agent-status-via-hooks.md](0016-agent-status-via-hooks.md). This page records **checked** vendor hook surfaces and a conservative map onto the five Pharos display states. It does **not** claim that Pharos status reporting is end-to-end available.

## Evidence classes

| Label | Meaning |
| --- | --- |
| **Verified (vendor docs)** | Confirmed against the vendor's current public docs on 2026-11-27. |
| **Verified (Pharos)** | Confirmed by in-repo code, pitfalls, handoffs, or historical project config. |
| **Unverified** | Plausible from docs or analogy; no Pharos live proof for status reporting. |
| **Unsupported** | No usable vendor hook path for that state (or for command-style `pharos hook --`). |

`unknown` is primarily the **display fallback** when a previously reported state ages out (~2 minutes per ADR-0016). Hooks may also report it for ambiguous failures; they must not invent liveness.

`Stop` means **turn finished**, not process exit. That distinction is **Verified (Pharos)** in `internal/pitfalls/2026-11-17_threads-binding-hook-lifecycle.md` and matches Claude/Codex official docs. Map `Stop` → `idle`, never → `offline`.

## Shared Pharos wrapper (all vendors that shell out)

| Fact | Class | Source |
| --- | --- | --- |
| `pharos hook -- <client args>` is fail-open: 1s deadline, silent stdout/stderr, always exit 0 | Verified (Pharos) | `rust/crates/pharos-cli/src/hook.rs`, `docs/cli-daemon.md`, `internal/handoffs/hook-fail-open/20261123-root-acceptance.md` |
| Wrapper **forwards stdin** to the child so `session status` can read vendor hook JSON | Verified (Pharos design); required by ADR-0016 | `hook.rs` |
| Allowlist includes `session` (and excludes `serve`, recursive `hook`, arbitrary programs) | Verified (Pharos) | `hook.rs` |
| Retired exact forms `mesh mark --hook`, `mesh unread --hook-stop`, `mesh unread --hook-post-tool` succeed quietly | Verified (Pharos) | `hook.rs`, `internal/pitfalls/2026-11-23_hooks-retired-mesh-command.md` |
| Codex callers should still use async + short harness timeout + shell `\|\| true` around a missing binary | Verified (Pharos) | `docs/cli-daemon.md` |
| Project `.codex/hooks.json` is currently empty (`{"hooks":{}}`); keep disabled until a supported notification is chosen | Verified (Pharos) | working tree + hook-fail-open acceptance |

### Frictionless invocation (no hardcoded session)

```text
pharos hook -- session status --owner-token-file /private/path/owner-token
```

Optional: `--from-hook-stdin`, `--vendor claude|codex`, explicit `--session` / `--state` for tests.

### Verified stdin JSON (Claude Code + Codex)

Both vendors document the same common fields on command-hook stdin (**Verified vendor docs**, 2026-11-27):

| Field | Meaning | Class |
| --- | --- | --- |
| `session_id` | Current vendor session id (Codex: parent id for subagent hooks) | Verified (vendor docs) |
| `hook_event_name` | Event that fired (`SessionStart`, `Stop`, …) | Verified (vendor docs) |
| `tool_name` | Present on tool / permission events | Verified (vendor docs) |
| `notification_type` | Claude `Notification` only | Verified (Claude docs); Codex **Unsupported** |

CLI maps `session_id` → local `vendorSessionId` and `hook_event_name` (+ optional `tool_name` / `notification_type`) → one of the five states. It does **not** invent a Pharos session id. Node looks up the local binding/publication table and translates to `pharos_session_id` before Server sync; **unbound sessions are dropped**.

CLI posts `POST /api/v1/sessions/status` with a body like `{ "vendorSessionId", "state", "hookEventName"?, "vendor"? }`. The Node resolves `vendorSessionId` against Session `native_id`, drop unbound reports, coalesce ~1s / rate-limit, and overlay ~2 minute staleness on read. Accepted writes enqueue for `GET /api/v1/sessions/status/outbound`; `pharos node connect` (with local Node base/token) drains that queue and emits `NodeStreamClientFrame::AgentStatus` on the outbound WSS. Server stores latest per `(tenant, node, session)` and serves display status with the same ~2 minute expiry.

## Matrix (status reporting readiness)

| Vendor | Command-style hooks usable with `pharos hook --` | Config locus | Step 1 candidate |
| --- | --- | --- | --- |
| Claude Code | Yes — Verified (vendor docs) | `~/.claude/settings.json`, `.claude/settings.json`, plugin `hooks/hooks.json` | **Yes** |
| Codex | Yes — Verified (vendor docs + Pharos) | `~/.codex/hooks.json`, trusted `.codex/hooks.json`, optional `[hooks]` in `config.toml` | **Yes** |
| Cursor | Yes, but **different** schema (`version` + camelCase) — Verified (vendor docs); example + CLI mapping checked in; live `agent --print` needs **user** hooks (project hooks Unverified for CLI) | `~/.cursor/hooks.json`, `.cursor/hooks.json`, enterprise paths | Step-1 example; live user-hook E2E 2026-11-28 |
| Gemini / Antigravity (`agy`) | Yes — Verified (vendor docs + Pharos live `-p`); named hook groups; example + CLI camelCase/`conversationId` mapping | `.agents/hooks.json`, `~/.gemini/config/hooks.json` | Step-1 example; live project-hook E2E 2026-11-28 |
| OpenCode | **No** Claude/Codex `hooks.json` command model — plugin event/hook APIs instead — Verified (vendor docs) | Plugin TypeScript (`ctx.event.subscribe` / `ctx.session.hook`) | Not via this wrapper |
| dsh | **Unsupported** for vendor hooks.json — in-process Cordis / adapter observation — Verified (Pharos / RFC-003) | Cordis plugin, not a shell hook file | Adapter path, not Step 1 |

SUPPORT-AUDIT covers managed Session transports; it does **not** itself certify hook-status reporting. Hook readiness above is independent of those Session cells.

---

## Claude Code

**Docs:** [Hooks reference](https://code.claude.com/docs/en/hooks) (fetched 2026-11-27).  
**Config shape (Verified vendor docs):** nested `hooks` → event name → matcher groups → `{ "type": "command", "command": "...", "timeout": N }`.

### Events → ADR-0016 states

| Vendor event | Matcher notes | → state | Class |
| --- | --- | --- | --- |
| `SessionStart` | `startup` \| `resume` \| `clear` \| `compact` \| `fork` | `idle` | Verified (vendor docs); treat as reconcile, not create — also RFC-003 |
| `UserPromptSubmit` | no matcher | `working` | Verified (vendor docs) |
| `PreToolUse` / `PostToolUse` / `PostToolUseFailure` / `PostToolBatch` | tool name | `working` | Verified (vendor docs); coalesce under Node rate limits |
| `PermissionRequest` | tool name | `waiting_human` | Verified (vendor docs) |
| `Notification` | `permission_prompt`, `agent_needs_input`, `elicitation_dialog`, `elicitation_url_dialog` | `waiting_human` | Verified (vendor docs) for matcher names; Pharos live fire **Unverified** |
| `Notification` | `idle_prompt`, `agent_completed` | `idle` | Verified (vendor docs) for matcher names; Pharos live fire **Unverified** |
| `Stop` | none | `idle` | Verified (vendor docs + Pharos pitfall) |
| `StopFailure` | error type | `unknown` | Verified (vendor docs) that it ends the turn on API error; mapping choice is conservative |
| `SessionEnd` | `clear` \| `resume` \| `logout` \| `prompt_input_exit` \| `other` | `offline` | Verified (vendor docs) |
| Subagent `SubagentStart` / `SubagentStop` | agent type | do **not** change parent session status unless later evidence says otherwise | Unverified / out of Step 1 |

### Illustrative config fragment (not installed)

One command covers all wired events; stdin supplies `session_id` and `hook_event_name`. Replace only the token path.

```json
{
  "hooks": {
    "SessionStart": [{ "hooks": [{ "type": "command", "command": "pharos hook -- session status --owner-token-file /private/path/owner-token >/dev/null 2>&1 || true", "timeout": 3 }] }],
    "UserPromptSubmit": [{ "hooks": [{ "type": "command", "command": "pharos hook -- session status --owner-token-file /private/path/owner-token >/dev/null 2>&1 || true", "timeout": 3 }] }],
    "PermissionRequest": [{ "matcher": ".*", "hooks": [{ "type": "command", "command": "pharos hook -- session status --owner-token-file /private/path/owner-token >/dev/null 2>&1 || true", "timeout": 3 }] }],
    "Notification": [{ "matcher": "permission_prompt|agent_needs_input|elicitation_dialog|elicitation_url_dialog|idle_prompt|agent_completed", "hooks": [{ "type": "command", "command": "pharos hook -- session status --owner-token-file /private/path/owner-token >/dev/null 2>&1 || true", "timeout": 3 }] }],
    "Stop": [{ "hooks": [{ "type": "command", "command": "pharos hook -- session status --owner-token-file /private/path/owner-token >/dev/null 2>&1 || true", "timeout": 3 }] }],
    "StopFailure": [{ "hooks": [{ "type": "command", "command": "pharos hook -- session status --owner-token-file /private/path/owner-token >/dev/null 2>&1 || true", "timeout": 3 }] }],
    "SessionEnd": [{ "hooks": [{ "type": "command", "command": "pharos hook -- session status --owner-token-file /private/path/owner-token >/dev/null 2>&1 || true", "timeout": 3 }] }]
  }
}
```

---

## Codex

**Docs:** [Codex hooks](https://learn.chatgpt.com/docs/hooks) (fetched 2026-11-27).  
**Config shape (Verified vendor docs + Pharos):** top-level `{ "hooks": { "EventName": [ { "matcher"?: "...", "hooks": [ { "type": "command", "command": "...", "async"?: true, "timeout"?: N } ] } ] } }`.

**Verified (Pharos):** historical project `.codex/hooks.json` (commit `75fec7e`) already exercised `SessionStart`, `UserPromptSubmit`, `PreToolUse` (including matcher `AskUserQuestion`), `PermissionRequest`, `PostToolUse`, and `Stop` with shelling to Pharos — those event names are therefore also **locally attested**, even though the old `mesh …` commands are retired.

### Events → ADR-0016 states

| Vendor event | Matcher notes | → state | Class |
| --- | --- | --- | --- |
| `SessionStart` | `startup` \| `resume` \| `clear` \| `compact` \| `fork` | `idle` | Verified (vendor docs + Pharos history) |
| `UserPromptSubmit` | — | `working` | Verified (vendor docs + Pharos history) |
| `PreToolUse` / `PostToolUse` | tool name; `AskUserQuestion` historically used | `working` generally; `AskUserQuestion` → `waiting_human` | Verified (Pharos history) for AskUserQuestion matcher; prefer `PermissionRequest` for approvals |
| `PermissionRequest` | tool name (`Bash`, `apply_patch`, MCP, `*`) | `waiting_human` | Verified (vendor docs + Pharos history) |
| `Stop` | — | `idle` | Verified (vendor docs + Pharos history + pitfall) |
| `SessionEnd` | reason currently `other` | `offline` | Verified (vendor docs) |
| `Interrupt` | matcher ignored | `unknown` (turn aborted; not a clean idle) | Verified (vendor docs) that it fires; state choice is conservative |
| `PreModelRequest` / `PostModelRequest` / compact hooks | — | `working` if used at all | Unverified for Pharos status; omit from Step 1 templates |
| Claude-style `Notification` | — | — | **Unsupported** on Codex (no such event in Codex docs) |

### Illustrative config fragment (not installed)

Align with `docs/cli-daemon.md`: prefer `"async": true`, short timeout, and a shell guard. No hardcoded session id.

```json
{
  "hooks": {
    "SessionStart": [{ "hooks": [{ "type": "command", "async": true, "timeout": 3, "command": "pharos hook -- session status --owner-token-file /private/path/owner-token >/dev/null 2>&1 || true" }] }],
    "UserPromptSubmit": [{ "hooks": [{ "type": "command", "async": true, "timeout": 3, "command": "pharos hook -- session status --owner-token-file /private/path/owner-token >/dev/null 2>&1 || true" }] }],
    "PermissionRequest": [{ "matcher": "*", "hooks": [{ "type": "command", "async": true, "timeout": 3, "command": "pharos hook -- session status --owner-token-file /private/path/owner-token >/dev/null 2>&1 || true" }] }],
    "Stop": [{ "matcher": "*", "hooks": [{ "type": "command", "async": true, "timeout": 3, "command": "pharos hook -- session status --owner-token-file /private/path/owner-token >/dev/null 2>&1 || true" }] }],
    "Interrupt": [{ "hooks": [{ "type": "command", "async": true, "timeout": 3, "command": "pharos hook -- session status --owner-token-file /private/path/owner-token >/dev/null 2>&1 || true" }] }],
    "SessionEnd": [{ "hooks": [{ "type": "command", "timeout": 3, "command": "pharos hook -- session status --owner-token-file /private/path/owner-token >/dev/null 2>&1 || true" }] }]
  }
}
```

Codex `SessionEnd` always runs synchronously even if `async` is set (vendor docs). Keep the body short.

---

## Cursor

**Docs:** [Cursor hooks](https://cursor.com/docs/hooks) (fetched 2026-11-27).  
**Config shape (Verified vendor docs):** `{ "version": 1, "hooks": { "camelCaseEvent": [ { "command": "...", "matcher"?: "..." } ] } }` — **not** the Claude/Codex nested `type`/`hooks` array.

### Events → ADR-0016 states

| Vendor event | → state | Class |
| --- | --- | --- |
| `sessionStart` | `idle` | Verified (vendor docs) |
| `beforeSubmitPrompt` | `working` | Verified (vendor docs) |
| `preToolUse` / `postToolUse` / `postToolUseFailure` | `working` | Verified (vendor docs) |
| `stop` / `afterAgentResponse` | `idle` | Verified (vendor docs) |
| `sessionEnd` | `offline` | Verified (vendor docs); cloud-agent caveats in vendor docs |
| Dedicated approval / “needs human” hook | — | **Unsupported / Unverified** as a first-class status sensor; permission hooks (`beforeShellExecution`, …) **control** allow/ask/deny rather than observe an outstanding human wait |

Pharos managed Cursor today is primarily **ACP** (`cursor-acp` in SUPPORT-AUDIT). Prefer adapter-observed status (ADR-0016 decision 7) until a Cursor hooks install is proven on this project. CLI argv transport has no HITL channel by design.

---

## Gemini / Antigravity (`agy`)

**Docs:** [Antigravity hooks](https://antigravity.google/docs/hooks/) (fetched 2026-11-27).  
**Config shape (Verified vendor docs):** named hook objects containing event arrays, e.g. `{ "session-init": { "SessionStart": [ { "type": "command", "command": "..." } ] } }` in `.agents/hooks.json` or `~/.gemini/config/hooks.json`.

### Events → ADR-0016 states

| Vendor event | → state | Class |
| --- | --- | --- |
| `SessionStart` | `idle` | Verified (vendor docs); third-party notes say resume may skip it — treat resume coverage as **Unverified** |
| `PreInvocation` | `working` | Verified (vendor docs) |
| `PreToolUse` / `PostToolUse` | `working` | Verified (vendor docs) |
| `PostInvocation` | `working` (still in loop) or omit | Unverified which is less noisy |
| `Stop` | `idle` | Verified (vendor docs) as “execution loop terminates”; **not** proven equivalent to Claude `SessionEnd` |
| `PermissionRequest` / human-wait event | — | **Unsupported** in the official event list |
| `SessionEnd` | — | **Unsupported** in the official event list → `offline` needs process/ACP observation |

---

## OpenCode

**Docs:** OpenCode plugin server/hooks material (fetched 2026-11-27).  
**Surface (Verified vendor docs):** TypeScript plugin APIs — `ctx.event.subscribe()` (`session.idle`, `session.status`, `session.created`, `session.deleted`, …) and `ctx.session.hook(...)` interceptors. This is **not** a shell `hooks.json` that can drop in `pharos hook --`.

| Signal | → state | Class |
| --- | --- | --- |
| `session.idle` | `idle` | Verified (vendor docs) event name; Pharos wiring **Unsupported** via current wrapper |
| `session.status` | depends on payload | Unverified |
| `session.deleted` | `offline` | Verified (vendor docs) event name; wiring **Unsupported** via current wrapper |
| Human-wait | — | Unverified / likely adapter or HITL observation |

Do not claim OpenCode Step-1 hook templates until a plugin (or other bridge) is designed.

---

## dsh (DeepSeek Harness)

**Surface (Verified Pharos / RFC-003):** Cordis plugin and in-process lifecycle (`agent.session.id`, `agent.followup()`, dispose/detach). No vendor `hooks.json` command path comparable to Claude/Codex.

| Path | → state | Class |
| --- | --- | --- |
| Vendor shell hooks | — | **Unsupported** |
| Adapter / Host Runtime observation | idle / working / waiting_human / offline | Intended fallback per ADR-0016 decision 7; **Unverified** as a status feed today |

---

## Recommended Step 1 reporting set

Only Claude Code and Codex have **Verified** command-hook evidence aligned with `pharos hook --`. Minimal useful map for templates:

| State | Claude Code | Codex |
| --- | --- | --- |
| `idle` | `SessionStart`, `Stop`, selected `Notification` matchers | `SessionStart`, `Stop` |
| `working` | `UserPromptSubmit`, tool hooks | `UserPromptSubmit`, tool hooks |
| `waiting_human` | `PermissionRequest`, selected `Notification` matchers | `PermissionRequest` (+ optional `PreToolUse`/`AskUserQuestion`) |
| `offline` | `SessionEnd` | `SessionEnd` |
| `unknown` | `StopFailure`; else timeout | `Interrupt`; else timeout |

## Still open after this mapping

- Whether timeout should differ per vendor (ADR-0016 unresolved).
- Whether Channel members other than the session owner may read status.
- OpenCode plugin bridge design (Cursor / agy Step-1 examples + live `-p` proofs recorded 2026-11-28).
- dsh adapter-observed status feed.
- One-click install that fills `SESSION` and token paths without enabling project hooks prematurely.
