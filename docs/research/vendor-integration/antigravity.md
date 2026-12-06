---
summary: Vendor integration sources and machine quota wiring, rechecked 2026-11-30.
---

# Google Antigravity (`agy`) integration for Pharos

Session 读取、attach、恢复、发送及 T3 / Orca 对照统一维护在 [Session access quirks](../../providers/session-access-quirks.md)；本页旧日期的厂商资料不代表新版 TUI 已逐家验收。

Researched 2026-11-28, sources: official Antigravity docs (hooks, customization discovery, subagents, ACP, resume, conversations, headless, statusline, `/context`, context-and-tokens); GitHub `google-antigravity/antigravity-cli` issues #1302, #1508, #1053, #640; `google/antigravity/hooks/README.md` in antigravity-sdk-python; local read-only `agy --help` / `agy acp --help` / `agy conversations list --help` (Pro install: `/opt/homebrew/bin/agy` **1.5.19**); existing Pharos docs and code listed in §Sources (ADR-0016 + vendor mapping, `docs/handoff.md` Phase 4, `examples/hooks/agy.status.hooks.json`, `pharos-adapter-agy`, CLI hook stdin parser, 2026-11-07 session validation). This note does **not** read or modify `~/.gemini` app state, configs, tmux sessions, or running services. No git commit or push.

## Summary

| Topic | Finding | Pharos path | Gap / risk | Effort |
| --- | --- | --- | --- | --- |
| 1. Hooks | Official command hooks in `.agents/hooks.json` or global `~/.gemini/config/hooks.json` (App, CLI, IDE). Six events. Stdin is camelCase JSON with `conversationId`, **no** `hook_event_name` / `session_id`. Zero-touch is possible. | Template `examples/hooks/agy.status.hooks.json`; CLI already maps `conversationId` and infers the event; live `agy -p` E2E on 2026-11-28: SessionStart→idle, Pre/PostInvocation→working, Stop→idle. | `/resume` skips `SessionStart` until the next prompt. Hook stdin includes `lastUserInput` and tool args — must not be forwarded. No `SessionEnd` / permission hook event. `PreToolUse` `allow` does not grant extra permission. | Low — wiring exists; remaining work is global install + `waiting_human` live test. |
| 2. Session id | Vendor id is a UUID `conversationId`. Resume: `agy --conversation <id>` / `-c` / `-r`, ACP `session/load` (fallback `session/resume`), headless `-p --conversation`. App, CLI, and IDE keep **separate** conversation stores; CLI can *import* (clone) an App thread from `/resume` → Other. | `AgySessionAdapter` already does `session/new`, `session/load`, `session/prompt`. Node binds `(vendor=agy, conversationId)` → `pharos_session_id` and drops unbound ids (ADR-0016). | Two live processes on the same conversation (TUI + ACP) are undocumented. App threads are not the CLI store. `agy -c` cache lives under the CLI data dir (do not scrape it). | Low for Node-owned ACP sessions; medium if we also want App-origin threads (import/list, not live share). |
| 3. Context % | Statusline JSON already has `context_window.used_percentage` + `context_window_size`. `/context` is TUI-only. Headless JSON `usage` is turn totals, not window fill. `agy acp` does **not** yet emit ACP `usage_update` (issue #1508, open). | `AgySurfaceMapper` already ingests statusline `context_window` and ACP `usage_update` `{used,size}`. | Mapper stores token counts, not the vendor `used_percentage`. Statusline feed needs a `settings.json` command (not zero-touch). Do **not** read `conversations/.db`. If `context_window_size` is 0, treat as unknown. | Medium — pick a feed (prefer future ACP; optional statusline) and normalize to `%` in the web ring. |
| 4. Push into a session | For a session the Node **owns**: ACP `session/prompt`. Official: a prompt during an in-flight turn *steers* that turn. Headless alternative: `--input-format stream-json` on a process we spawn. No documented way to inject into an already-open App window or TUI pane. | Rust `AgySessionAdapter::send_prompt` / `dispatch`; Swift desktop path historically used the same ACP methods (2026-11-07 validation). | Steer is documented for ACP but the desktop path still listed steer as unconnected in 2026-11-07. Adapter tests currently reject some Steer pre-sends. Never default `--dangerously-skip-permissions`. | Low–medium — adapter exists; Channel “send to an Agent” should use the Node-held ACP session only. |
| 5. Sub-agents | Yes. Parent calls `invoke_subagent`; built-ins `research`, `browser`, `self`; custom `.md` agents and `define_subagent`. Each child gets its own `conversationId`. States: running / idle (re-awaken, context kept) / killed (transcript remains). Nesting cap **10**. Hooks fire on tools *inside* a child trajectory (SDK). | Statusline + headless `subagent_info` already map into `SubagentsSection`. `manage_subagents` / `send_message` are the vendor control tools. | Status hooks on a child id must **not** be treated as the parent session (Node should drop unbound child ids). Statusline entries often lack the child conversation id. Older CLI ignored PreToolUse deny on `invoke_subagent` (#640). ACP subagent control API undocumented. | Medium for display-only under the parent session; high if we want bind/control of children. |
| 6. Limits / recommend | Use global (or project) hooks for display status; Node-held `agy acp --stdio` for delivery and resume; show context `%` from vendor used/size (or `used_percentage`); treat subagents as child rows, not Channel members. | Most of the hook and ACP surface is already in-tree. | Split App/CLI stores; no hook `offline`; privacy of hook stdin; do not scrape `~/.gemini`; do not bypass approvals. | See §6. |

## 1. Hooks

**Official docs:** [Hooks](https://antigravity.google/docs/hooks/), [Customization discovery](https://antigravity.google/docs/customization-discovery/). Confirmed in Pharos [ADR-0016 vendor mapping](../../adr/0016-vendor-hook-status-mapping.md) (fetched 2026-11-27; live project-hook E2E 2026-11-28).

### Locations (global vs project)

| Scope | Path | Surfaces |
| --- | --- | --- |
| Workspace / project | `.agents/hooks.json` at the workspace root (CLI: start dir plus `--add-dir` / `/add-dir`; App: each folder in the project). Antigravity also walks **parent directories up to the repository root** (the folder with `.git`). It does not walk into subfolders below the workspace. Also recognizes `.agent/`, `_agents/`, `_agent/`; new projects should use `.agents/`. | App, CLI, IDE |
| Global / personal | `~/.gemini/config/hooks.json` — applies to every project, App and CLI (and IDE). | App, CLI, IDE |
| Plugin | `hooks.json` inside an installed plugin | while the plugin is enabled |

Important: hooks in `~/.gemini/antigravity-cli/settings.json` are **not** loaded (official hooks doc). Statusline configuration, by contrast, *does* live in that settings file — do not confuse the two.

Inspect loaded hooks in the CLI TUI with `/hooks`. App/IDE have weaker hook-management UI (ask the agent, or IDE Customizations > Hooks).

### Events and stdin schema

`hooks.json` is a map of **named hook groups** to event arrays (not a top-level `"hooks": { ... }` object like Codex). Example from official docs and the Pharos template: `{ "pharos-agent-status": { "SessionStart": [ { "type": "command", "command": "..." } ] } }`.

| Event | When | Matcher | Pharos 5-state (ADR-0016 + CLI) |
| --- | --- | --- | --- |
| `SessionStart` | Once when a **new** conversation starts, before the first model call | ignored | `idle` |
| `PreInvocation` | Before each model call | ignored | `working` |
| `PostInvocation` | After each model call (still in the loop) | ignored | `working` (ADR: omit vs working still Unverified for noise; CLI maps working) |
| `PreToolUse` / `PostToolUse` | Before / after a tool; matcher is a regex on the tool name (`""` or `"*"` = all; `browser_.*` = browser tools) | tool name | `working`; `PreToolUse` + tool `ask_question` → `waiting_human` |
| `Stop` | Execution loop terminates (`terminationReason` e.g. `model_stop`, `max_steps_exceeded`, `error`; `fullyIdle` says whether background tasks remain) | ignored | `idle` (not proven equivalent to Claude `SessionEnd`) |

**Unsupported** in the official event list: `SessionEnd`, `PermissionRequest`, `SubagentStart` / `SubagentStop`. `offline` therefore needs process / ACP observation, not a hook. A dedicated human-wait event does not exist; waiting is inferred from tools / ACP permission requests / statusline flags.

Stdin and stdout are JSON, **camelCase**. There is **no** `session_id` and typically **no** `hook_event_name`. Common fields on every event:

- `conversationId` — UUID of the *active* conversation (use this as `vendor_session_id`)
- `workspacePaths`, `transcriptPath`, `artifactDirectoryPath`, `modelName`, `lastUserInput`

`transcriptPath` is `<app_data_dir>/brain/<conversationId>/.system_generated/logs/transcript.jsonl`, where `<app_data_dir>` is `~/.gemini/antigravity` (App), `~/.gemini/antigravity-cli` (CLI), or `~/.gemini/antigravity-ide` (IDE).

Event-specific fields used by Pharos inference (`infer_agy_hook_event` in `pharos-cli`):

- `Stop`: `terminationReason` / `fullyIdle` / `executionNum`
- Tool events: `toolCall.name` / `toolCall.args`, `stepIdx`; Post may include `error` (empty string if success)
- Invocation: `invocationNum`, `initialNumSteps`
- Fallback “common fields only” → `SessionStart`

`PostInvocation` is officially “same input as `PreInvocation`”, so inference will label it `PreInvocation` when `hookEventName` is absent; both map to `working`, so status is unaffected.

**Stdout care (zero-touch must stay fail-open and must not change agent behavior):**

- `PreToolUse` `decision` is documented as required (`allow`, `auto_approve`, `deny`, `ask`, `force_ask`, `deny_unless_prior_grant`). The Pharos example prints `{"decision":"allow"}`. GitHub #1053 (CLI + ACP): hook `allow` does **not** grant a permission the user has not already granted; `deny` does veto. Do not use hooks to bypass approvals (ADR-0017).
- `Stop` `decision`: only `"continue"` re-enters the loop; any other value allows the stop. The example prints `{"decision":"allow"}`, which allows stop. Never print `continue` from a status hook.
- Handler `timeout` is in **seconds** (official default 30). The example uses 3s; `pharos hook --` itself is limited to ~1s and fail-open.

### Zero-touch

This matches ADR-0016: one global (or project) file, no hardcoded `--session`. The hook command is:

```text
pharos hook -- session status --vendor agy --owner-token-file /private/path/owner-token
```

stdin is forwarded by `pharos hook --`. CLI reads `conversationId` (also accepts `session_id` / `conversation_id`) and infers the event. Node translates `(agy, conversationId)` to a bound `pharos_session_id` and **drops unbound** sessions.

Recommended install: merge `examples/hooks/agy.status.hooks.json` into **`~/.gemini/config/hooks.json`** so App, CLI, and IDE all report with one file. Project `.agents/hooks.json` is valid and was used for the 2026-11-28 live `agy -p` proof; ops doc still called the install “Unverified” in one table — handoff.md Phase 4 supersedes that for the four events above. `waiting_human` was unit-tested (`ask_question`) but not claimed in that live `-p` run.

Privacy: hook stdin carries `lastUserInput` and full `toolCall.args`. Status reporting must not upload or log them (ADR-0016: display only, no prompts or tool payloads).

## 2. Session id, resume, and App vs CLI

**Id.** The stable vendor session id is `conversationId`, a UUID. Official SDK session persistence requires ids at least 32 characters, alphanumeric plus hyphens (no underscores). Statusline JSON has both `conversation_id` and a compatibility alias `session_id` with the same value; hooks use `conversationId` only.

**Discovery / mapping.**

- Hook stdin `conversationId` is the live id — this is the zero-touch source for status.
- CLI: `agy conversations list` (read-only subcommand; `--limit`, `--sort size|age`) lists saved conversations. This research did **not** run the list command (it would read app state).
- ACP: `session/list`, `session/load`, `session/new`, close. `agy acp --help` (1.5.19) default `--app-data-dir` is `antigravity-cli`, `--gemini-dir` `.gemini`. The Rust adapter is `agy acp --stdio`.
- Resume cache for `agy -c` / `--continue`: official path `~/.gemini/antigravity-cli/cache/last_conversations.json`, a map of workspace absolute path → last conversation id. Do not scrape this file; use the flag or ACP load.

**Resume.**

- Interactive: `/resume` (`/switch`, `/conversation`).
- CLI flags (`agy --help`): `--conversation <id>`, aliases `--resume` and `-r`; `--continue` / `-c` resumes the most recent conversation for the current workspace.
- Headless: `agy -p "..." --conversation <id>` or `--continue`. JSON envelope includes `conversation_id`.
- ACP: clients may load / resume / list / close; “Resuming a session reopens the conversation without replaying its history” ([ACP editors guide](https://antigravity.google/docs/ide/extensions/acp/)). Pharos adapter tries `session/load`, falls back to `session/resume`; tests assert resume must not call `session/new`.

**`SessionStart` does not fire on `/resume`.** Official wording is “new conversation”. GitHub #1302 (CLI 1.4.3): after `/resume`, no hook runs until the next prompt; then `PreInvocation` arrives with the *resumed* `conversationId`, and `SessionStart` never fires. ADR-0016 already flagged this as Unverified; treat it as **Verified (vendor issue + docs)**. Status for a resumed idle session may stay stale until the next prompt (then expire-to-unknown after ~2 minutes still applies).

**How App and CLI share sessions.** They share **customizations** (`~/.gemini/config/`, workspace `.agents/`, `AGENTS.md` / `GEMINI.md`), not the conversation database.

| Surface | Hook `<app_data_dir>` / conversation store (official) |
| --- | --- |
| Antigravity App | `~/.gemini/antigravity` |
| Antigravity CLI (`agy`, `agy acp` default) | `~/.gemini/antigravity-cli` |
| Antigravity IDE | `~/.gemini/antigravity-ide` |

CLI `/resume` has an **Other** tab that can **import** an App thread: it *clones* history, context, and tool trajectories into the CLI session — it is not a live shared process. Workspace scoping: CLI only lists/resumes conversations associated with the current working directory. Pointing `agy acp --app-data-dir` at the App store is technically possible but unsupported here and would touch app state; do not do it without a vendor-backed test.

Historical Pharos desktop work (2026-11-07 validation, CLI 1.5.1–1.5.3): one ACP subprocess per open session; `session/list` + `session/load` + `session/prompt`; permission IDs must include the session identity because JSON-RPC ids may be strings. Remote SSH `session/list` on the Pro was still rejected at that time. That path is the Swift adapter; the current Channel/Node work should reuse the Rust `pharos-adapter-agy` contract.

## 3. Context window usage → percent

**What the vendor actually exposes** (do not scrape `~/.gemini`):

| Source | What you get | Usable as %? | Zero-touch? |
| --- | --- | --- | --- |
| Statusline stdin ([docs](https://antigravity.google/docs/cli/statusline/)) | `context_window.used_percentage`, `remaining_percentage`, `context_window_size` (0 if unknown), `total_input_tokens`, `total_output_tokens`, `current_usage.*` | **Yes** — prefer vendor `used_percentage` when size > 0 | No: requires `statusLine.command` in `~/.gemini/antigravity-cli/settings.json` (this research did not add one) |
| `/context` TUI ([docs](https://antigravity.google/docs/cli/commands/context/)) | Visual grid + category breakdown; checkpoint buffer is tracked *outside* the fill % | Human only | N/A |
| Headless `--output-format json` / stream-json `usage` | Turn-level `input_tokens`, `output_tokens`, `thinking_tokens`, `cache_read_tokens`, `total_tokens` | No (not window fill) | Only for processes we spawn |
| ACP `usage_update` `{used, size}` | Window used + size (ACP standard) | **Yes**, `% = used/size*100` when size > 0 | Yes, if the vendor emits it |
| Hook stdin | No token fields | No | — |
| Conversation store `max_context_tokens` / `estimated_tokens_used` (cited in #1508) | Would work, but is an **internal undocumented DB** | Do not use | Violates “don’t touch `~/.gemini`” and will break across releases |

**ACP gap:** [antigravity-cli#1508](https://github.com/google-antigravity/antigravity-cli/issues/1508) (2026-11-11, still open): `agy acp` sent no `usage_update` across 1.5.5 sessions. The issue claims the standalone `agy_acp_server` already does (#1439). Pharos `AgySurfaceMapper::on_acp_usage` is already written for `{used,size}` and will light up when the CLI server emits it. 2026-11-07 validation also did not observe real ACP usage events.

**Normalize to % (recommended):**

1. If vendor `used_percentage` is present and `context_window_size > 0`, use it (already 0–100, may be fractional, e.g. 14.24).
2. Else if `size > 0` and `used` (or a single used-token field) is present: `100.0 * used / size`.
3. Else: `unknown` (including official `context_window_size == 0`).
4. After `/compact`, expect % to drop; the `/context` checkpoint buffer is not part of the fill percentage — do not add it back in.
5. Subagent windows are independent (clean slate). Do not present a child’s tokens as the parent’s fill. Statusline `context_window` is the *active* conversation; treat it as the parent unless a child is the active view (Unverified).

**In-tree gap:** `ingest_statusline` copies `context_window_size` and input/output totals into `ContextUsageSection` but does **not** copy `used_percentage` or set `used_tokens` from `current_usage`. `ContextUsageSection` itself has `used_tokens` + `context_window` and no percentage field — the web ring should compute the display %. Compaction and model window size differ by model (statusline example uses 1_048_576).

## 4. Pushing messages into a running session

**Recommended (Node “send to an Agent”):** the Node holds `agy acp --stdio` via `pharos-adapter-agy` and calls `session/prompt` on the bound vendor `sessionId` (`send_prompt` / `DeliveryWorker::dispatch`). Official ACP editors guide: sending a prompt while a turn is running **steers** that turn rather than starting a new one; cancel ends open tools and pending permission requests. Permissions still surface as `session/request_permission` — the client must answer; hooks must not auto-approve. `--dangerously-skip-permissions` exists and must stay opt-in / sandbox-only.

Resume a previously seen `conversationId` with `session/load` (adapter already does this) and then `session/prompt`. That is a **new ACP client process** on the stored conversation, not an attach to someone else’s open TUI.

**Other documented paths (use only for processes Pharos spawns):**

- Headless one-shot: `agy -p "..." --conversation <id>`.
- Multi-turn in one process: `--input-format stream-json` with `--output-format stream-json` (official headless doc). Faster than repeated `--continue` because the process stays warm.
- Interactive: `agy --prompt-interactive` / `-i` starts a TUI with an initial prompt — not a delivery API.

**Not available / not recommended:**

- No documented stdin/RPC attach to an already-open App window or `agy` TUI pane. Those surfaces are user-owned; injecting would race the user.
- Concurrent TUI + ACP on the same `conversationId` is **Unverified** and should be avoided for bound Channel sessions. Prefer the Node as the sole owner of a bound execution session (ADR-0017: one execution session binds to one Channel).
- `/fork` clones history into a **new** id — do not treat the fork as the same Pharos session.

Historical note: 2026-11-07 desktop validation said steer was not yet connected on the Swift path. Re-check before relying on steer in the Node adapter (unit tests include a case that rejects Steer pre-send as unsupported).

## 5. Sub-agents (including browser agents)

**Official:** [Custom subagents](https://antigravity.google/docs/subagents/). Hook tool list names the collaboration tools. Statusline documents a `subagents[]` snapshot. CLI: `/agents`, `@name` messages, Alt+J, Ctrl+K.

### Spawn, ids, states, context, transcripts

- Parent tool: `invoke_subagent` with a `Subagents` array (`Prompt`, `Role`, `TypeName`, optional `Workspace`: `inherit` | `branch` (git worktree) | `share`).
- Built-ins: `research`, `browser`, `self`. **Browser:** in the App on personal accounts (`v2.30.0+`) the main agent can launch single or parallel `browser` subagents in the built-in browser, or `/browser`; in the CLI and on business/enterprise, `/browser` connects to Google Chrome. Hook matchers can use `browser_.*`.
- Custom: `.agents/agents/*.md` or `agents/<name>/agent.md`, global `~/.gemini/config/agents/`, or `define_subagent` (transient). Frontmatter `subagent: true` allows invocation; `model` inherit/flash/pro; `enable_subagent_tools` on `define_subagent` is the nesting hatch.
- **Ids:** each child is a conversation with its own `conversationId` (`manage_subagents` takes `ConversationIds`; #640 shows a created subagent id). The `/agents` panel shows a “unique target subagent ID”, role, state, and current step. Statusline `subagents[]` official fields are only `name`, `role`, `status` (`running` or `completed`) — **no id** in the documented payload. Pharos currently synthesizes `sub-agy-statusline-{index}-{name}` from that array; headless `subagent_info` can carry a real child conversation id (`sub-agy-conv-…`) and a transcript URL.
- **States:** official lifecycle is Running (stop / parent interrupt), Idle (result sent to parent; re-awakens on a new message and **retains** prior turns), Killed (cannot re-awake; worktrees cleaned; JSONL transcript remains readable). CLI `/agents` also shows done / killed / error.
- **Context:** a child starts with a **clean** context window (does not inherit the parent’s history). Re-awaken keeps the child’s own history. `/swarm`, `/boost`, `/teamwork` are separate orchestrators (swarm workers sit on a shared board and idle without using tokens until `@mentioned`).
- **Transcripts:** under the child’s `artifactDirectoryPath` / `transcriptPath` (same brain/JSONL layout). Agents may read each other’s transcripts. Killed children remain readable.
- **Nesting:** maximum depth **10** under the primary agent, strictly enforced.
- **Control:** parent `send_message` / `manage_subagents` (`list`, `kill`, `kill_all`); user can `@research:…` a child, Stop Subagent (CLI: `k`), Alt+J to a child waiting for approval, Ctrl+K fast-path confirm. Permission requests **bubble** to the main UI. Subagents inherit parent sandbox, command prefixes, and directory scopes.
- **Hooks:** SDK hook README: hooks fire for **every tool call inside a subagent trajectory**. That means a global status hook will also see the child’s `conversationId`. Correct Pharos behavior: Node drops unbound child ids; do **not** overwrite the parent’s Channel status. There is no official `SubagentStart` event; if `SessionStart` fires for a child, it is a new conversation — still drop unless we explicitly bind it. GitHub #640 (CLI 1.1.x): `PreToolUse` deny/`block` was ignored for `invoke_subagent` / `define_subagent` / `manage_subagents`. Whether 1.5.19 still bypasses is **Unverified**; do not rely on hooks as a subagent firewall.
- **ACP:** no dedicated subagent methods in the official ACP docs. Visibility is via tool updates, statusline (if we had a feed), or headless `subagent_info`. Control through the parent session’s tools, not a second Channel member.

### Recommended Pharos handling

Display-only under the parent session details (right-hand session panel): name, role, coarse status, optional child conversation id and transcript link when the vendor provides them. Do not auto-bind children as Channel sessions, do not let child hooks move the parent 5-state, and do not use subagent status for authorization. Browser subagents are the same mechanism with a `browser` role / `browser_*` tools. Swarm/Boost/Teamwork can be a later row type; they are not identical to `invoke_subagent`.

## 6. Limits, recommended path, effort

### Limits and risks

- Hook `SessionStart` skips resume; idle-after-resume can look stale until the next prompt or the 2-minute `unknown` expiry.
- No hook `SessionEnd` → `offline` needs ACP/process death observation.
- Hook stdin contains user prompts and tool arguments — privacy; also `email` / quota appear on statusline payloads if that feed is enabled.
- `PreToolUse` `allow` is not a permission grant (#1053). `Stop` `continue` can trap the loop. Status hooks must stay fail-open and behavior-neutral.
- App / CLI / IDE conversation stores are split; import is clone-not-share. Concurrent TUI+ACP on one id is Unverified.
- `agy acp` lacks `usage_update` today (#1508). Do not read conversation DBs under `~/.gemini`.
- Subagent hook traffic uses child ids; older deny bypass on `invoke_subagent` (#640).
- `GEMINI_HOME` does not fully isolate the `agy` CLI from `~/.gemini/config/hooks.json` (#1053 testing note) — test fixtures must not point at the user’s real config (this research did not).
- Never enable `--dangerously-skip-permissions` by default; whitelist and HITL cannot be bypassed (ADR-0017).
- Do not start `agy remote-control` or write settings as part of integration work unless explicitly approved.

### Recommended path

1. **Status (now):** keep the existing named-group template; install once in `~/.gemini/config/hooks.json` for zero-touch across App/CLI/IDE (or keep project `.agents/hooks.json` for dogfood). Node bind table is the only identity translator. Map `ask_question` (and, after a live check, `ask_permission` / ACP `session/request_permission` / statusline `tool_confirmation_pending`) to `waiting_human`. Child hook ids: drop.
2. **Delivery (now):** “Send to an Agent” only through a Node-owned `agy acp --stdio` session (`session/new` or `session/load` + `session/prompt`). User-started App/TUI sessions stay user-owned; optionally *offer* an ACP resume of the same `conversationId` after the user closes the TUI, but do not dual-drive.
3. **Context % (next):** compute display percent per the rules in §3. Prefer ACP `usage_update` once #1508 lands; optionally a later, explicit statusline command as a fallback for interactive CLI (not required for ACP-owned sessions). Extend `ingest_statusline` to keep `used_percentage` or `used_tokens`. Show “unknown” when size is 0 or the feed is missing (other vendors already planned this).
4. **Sub-agents (next, display-only):** surface `SubagentsSection` already produced by the mapper; add child conversation id when headless/ACP tool payloads include it. No Channel membership, no auto-dispatch to children.
5. **Docs:** this file is the registry for Antigravity integration research; update it in place rather than re-researching from scratch.

### Effort (engineering, after this research)

| Slice | Estimate | Notes |
| --- | --- | --- |
| Global hook install + `waiting_human` live proof (`ask_question` / permission) | ~0.5–1 day | Code and template already in-tree; 2026-11-28 `-p` proved four states. |
| Wire Node-owned ACP delivery into Channel “send to an Agent” (if not already) | ~1–2 days | Adapter methods exist; bind + HITL are the product work. |
| Context % on the session page | ~1–2 days | Mapper almost ready; wait or poll for ACP usage; web ring + unknown fallback. |
| Subagent display under parent session | ~2–3 days | Mapper exists for statusline/headless; hook-child isolation tests needed. |
| Subagent bind/control / App-store unification | later / high | Needs vendor ACP support and a product decision; not required for Channel MVP. |

## Sources (do not redo from scratch)

**Official (fetched 2026-11-28):**

- https://antigravity.google/docs/hooks/ and https://antigravity.google/docs/hooks.md
- https://antigravity.google/docs/customization-discovery/
- https://antigravity.google/docs/subagents/ and https://antigravity.google/docs/subagents.md
- https://antigravity.google/docs/cli/acp/
- https://antigravity.google/docs/ide/extensions/acp/
- https://antigravity.google/docs/cli/commands/resume/
- https://antigravity.google/docs/cli/conversations/
- https://antigravity.google/docs/cli/headless/
- https://antigravity.google/docs/cli/statusline/
- https://antigravity.google/docs/cli/commands/context/
- https://antigravity.google/docs/learn/context-and-tokens/
- https://antigravity.google/docs/sdk/lifecycle/ (conversation id format)

**Vendor issues / SDK:**

- https://github.com/google-antigravity/antigravity-cli/issues/1508 — `agy acp` missing `usage_update`
- https://github.com/google-antigravity/antigravity-cli/issues/1302 — `/resume` fires no hook until the next prompt
- https://github.com/google-antigravity/antigravity-cli/issues/1053 — hook `allow` does not grant permission
- https://github.com/google-antigravity/antigravity-cli/issues/640 — PreToolUse deny ignored for `invoke_subagent` (older CLI)
- https://github.com/google-antigravity/antigravity-sdk-python/blob/main/google/antigravity/hooks/README.md — hooks fire inside subagent trajectories

**Local Pharos (read, not modified):**

- `docs/adr/0016-agent-status-via-hooks.md`, `docs/adr/0016-vendor-hook-status-mapping.md` (agy section), `docs/adr/0017-super-agent.md`
- `docs/operations/agent-status-hooks.md`, `docs/handoff.md` (2026-11-28 Phase 4 agy hooks)
- `examples/hooks/agy.status.hooks.json`
- `rust/crates/pharos-cli/src/session_commands.rs` (`conversationId`, `infer_agy_hook_event`)
- `rust/crates/pharos-adapter-agy/` (`agy acp --stdio`, `session/load`, `session/prompt`, statusline + `usage_update` + subagent ingest)
- `docs/2026-11-07_antigravity-session-validation.md`
- Local CLI: `agy` 1.5.19, `/opt/homebrew/bin/agy` on the company MacBook Pro; help only

**Out of scope / intentionally not done:** reading or listing `~/.gemini/**`, changing hook/statusline config, running `agy conversations list`, starting `agy`, `agy acp`, or `agy remote-control`, touching tmux `pharos` / `aisdkagents`, or committing this file.

## Machine quota wiring check — 2026-11-30

The official `/usage` (`/quota`) reference describes model quotas. Pharos reuses the pinned community AGY native-sign-in/direct-usage adapter. It preserves provider pool labels and reported reset timestamps; missing native sign-in/data remains unavailable, never a computed session-token quota. [Official reference](https://antigravity.google/docs/cli/commands/usage). Split Node now initializes both native readers using its private data root, matching the legacy combined-host setup. No vendor sign-in or renewal is performed by this change.
