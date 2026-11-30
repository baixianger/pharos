---
summary: Vendor integration sources and machine quota wiring, rechecked 2026-11-30.
---

# Cursor vendor integration (CLI `agent` + IDE Agent)

Researched 2026-11-28, sources:

- Official Cursor docs (fetched 2026-11-28): [Hooks](https://cursor.com/docs/hooks), [Third Party Hooks](https://cursor.com/docs/reference/third-party-hooks), [Customize Cursor](https://cursor.com/docs/customize-cursor), [Subagents](https://cursor.com/docs/subagents), [CLI overview](https://cursor.com/docs/cli/overview), [Using Agent in CLI](https://cursor.com/docs/cli/using), [Headless CLI](https://cursor.com/docs/cli/headless), [Parameters](https://cursor.com/docs/cli/reference/parameters), [Output format](https://cursor.com/docs/cli/reference/output-format), [Slash commands](https://cursor.com/docs/cli/reference/slash-commands), [ACP](https://cursor.com/docs/cli/acp), [CLI changelog](https://cursor.com/docs/cli/changelog)
- Local CLI (read-only, Pro): `agent --version` = `2026.11.22-e9042b2` at `/Users/baixianger/.local/bin/agent`; `agent --help`, `agent acp --help`, `agent persist --help`, `agent create-chat --help`, `agent ls --help`
- Local `~/.cursor` (read-only; no hook/config writes; no auth/token files opened; no message bodies copied): layout of `chats/`, `acp-sessions/`, `projects/*/agent-transcripts/`, `cli-config.json` keys, `agent-cli-state.json` keys. This machine has **no** Cursor desktop app (`/Applications/Cursor.app` and `~/Library/Application Support/Cursor` are absent), so IDE composer storage was not observed here.
- Pharos repo (read-only): `docs/adr/0016-agent-status-via-hooks.md`, `docs/adr/0016-vendor-hook-status-mapping.md`, `docs/adr/0017-super-agent.md`, `docs/handoff.md`, `docs/operations/agent-status-hooks.md`, `examples/hooks/cursor.status.hooks.json`, `Scripts/verify_agent_status_hooks.py`, `Scripts/run_agent_status_e2e.sh`, `Scripts/run_agent_status_e2e_hosted.sh`, `rust/crates/pharos-cli/src/hook.rs`, `rust/crates/pharos-cli/src/session_commands.rs`, `rust/crates/pharos-adapter-cursor/` (`cursor.rs`, `cli.rs`, `acp.rs`), `docs/providers/SUPPORT-AUDIT.md`
- Third-party (labeled **Unverified** against today's official schema unless noted): [Harness Notes ACP comparison](https://harnessnotes.com/acp) (Cursor Agent checked 2026.10.12 / 2026-10-15), Cursor forum threads on `subagentStop` (2026-07, staff-confirmed) and hook token fields, rimz `cursor-reference.md` (CLI build 2026.10.01, checked 2026-10-12)

Evidence labels match ADR-0016: **Verified (vendor docs)**, **Verified (Pharos)**, **Unverified**, **Unsupported**.

This note does not claim Cursor status reporting is fully production-ready end-to-end. It records how to integrate Cursor into Pharos (hosted Server + local Node + web) without per-session hook setup.

## Summary

| Topic | What we can use | Gaps / risks | Effort |
| --- | --- | --- | --- |
| 1. Hooks | Command hooks, stdin JSON, stdout JSON. User `~/.cursor/hooks.json` and project `.cursor/hooks.json`. CamelCase event names, `{version:1, hooks:{...}}`. Existing Pharos template + CLI mapper. Zero-touch = install once in **user** hooks; session id comes from stdin (`conversation_id` / `session_id`). | Schema differs from Claude/Codex. Live `agent --print` on 2026-11-28 only proved **user** hooks; project hooks for CLI are **Unverified**. Hosted Cloud Agents **do not** load user hooks, and skip `sessionStart` / `sessionEnd`. No first-class `waiting_human` hook. `preCompact` must not be mapped to status `unknown`. | Low — template already in-tree; leftover is install, `preCompact` skip, and optional waiting_human via ACP |
| 2. Session / chat id | Stable id is `conversation_id` (hooks also send `session_id`, documented as the same value). CLI chats are UUIDs from `agent create-chat` / `--resume` / `/copy-conversation-id`. Stored under `~/.cursor/chats/<workspace-hash>/<uuid>/`. | **ACP sessions are a separate store** (`~/.cursor/acp-sessions/<uuid>/`). A CLI `--resume` id is not safely assumed loadable via `session/load`, and vice versa. `generation_id` is per-turn, not the bind key. IDE composer ids were not observed on this machine (no Cursor.app). | Low — already split as `cursor` (argv) vs `cursor-acp` (ACP) in Pharos |
| 3. Context % | Official **Verified** source: `preCompact` stdin has `context_usage_percent` (0–100), `context_tokens`, `context_window_size`. Use percent directly; else `100 * context_tokens / context_window_size`. | Fires only when compaction starts (auto or `/summarize`), so the value goes stale. Transcripts on disk have no token fields. Official hook common schema has no live usage. Headless `json` result docs omit usage; changelog mentions `usage` on `stream-json` (**Unverified** vs current output-format docs). | Medium — add a context-only hook + Node field; show "unknown" until first `preCompact` or a verified usage event |
| 4. Push into a session | **Managed path:** ACP `session/prompt` on a live `agent acp` connection (Pharos `cursor-acp`, already live-verified). **Queue path:** `agent -p --trust --resume <uuid> "…"`. New chat: `agent create-chat` then `--resume`. Interactive TUI: `/resume`, `--continue`, `agent persist attach`. | **No mid-turn steer** on argv (`PromptMode::Steer` is rejected by design). No official way to inject into a running IDE composer or an already-open interactive TUI from Node. Headless `-p` auto-runs allowlisted actions and rejects the rest unless `--force`. Concurrent `--resume` while a TUI/ACP session is live is unsafe. | Low for ACP/argv (already built); high / not recommended for IDE puppeteering |
| 5. Sub-agents | Two different things: (A) **Task-tool subagents** (Explore, Browser, custom `.cursor/agents/`); (B) **Cloud / persist / worker "background agents"** (`is_background_agent`, `&` handoff, `agent persist`, `agent worker`). Hooks: `subagentStart` / `subagentStop`. Child transcripts at `…/agent-transcripts/<parent>/subagents/<subagent_id>.jsonl`. Isolated context windows. Pharos already **skips** these events for parent status. | `subagentStop` often **does not fire for background Task subagents** (forum, staff-confirmed 2026-07; not retested today). Documented `summary` / `modified_files` / `agent_transcript_path` have been missing in the wild. User `~/.cursor/agents/` is **not** loaded by CLI or hosted Cloud Agents. No good remote mid-run control API. | Medium — observe + display as children; do not drive parent status or auto-dispatch |
| 6. Limits / recommended path | Keep hooks display-only (ADR-0016). Prefer ACP for sessions Pharos owns (HITL, prompt, cancel). Use user hooks for status (and later context) on CLI + IDE + self-hosted workers. Treat argv and ACP id spaces as separate vendor bindings. | `waiting_human` hook sensor **Unsupported**. Cloud offline is weak (no `sessionEnd`). Do not parse `store.db` or auth files. Do not send hook `text` / tool payloads to Server. Do not change Cursor configs from automation except a deliberate, reversible user-hook merge. | See §6 |

## 1. Hooks

### Surfaces

Cursor hooks are spawned processes: one JSON object on stdin, optional JSON on stdout ([Hooks](https://cursor.com/docs/hooks)). They apply to the **IDE Agent** and the **CLI `agent`**, and (with the limits below) to Cloud Agents and self-hosted workers.

This is **not** the Claude/Codex nested `hooks: { Event: [ { hooks: [ { type, command } ] } ] }` shape. Cursor's file is:

```json
{
  "version": 1,
  "hooks": {
    "sessionStart": [{ "command": "…", "matcher": "optional-regex", "timeout": 30 }]
  }
}
```

**Verified (vendor docs, 2026-11-28)** and already recorded in `docs/adr/0016-vendor-hook-status-mapping.md`. Pharos example: `examples/hooks/cursor.status.hooks.json`.

### Install locations (user vs project vs cloud)

| Source | Path | Editor | CLI | Hosted Cloud Agent | Self-hosted worker |
| --- | --- | --- | --- | --- | --- |
| User hooks | `~/.cursor/hooks.json` | Yes | Yes | **No** (VM has no home config) | Yes, from the **worker machine** home |
| Project hooks | `.cursor/hooks.json` | Yes (trusted workspaces) | Documented Yes; **Unverified** for live `agent --print` in Pharos (2026-11-28 E2E had to use user hooks) | Yes (command-based) | Yes |
| Team / Enterprise | dashboard / MDM | Yes | Yes (prompt hooks fixed in CLI v2026.11.17) | Yes (Enterprise) | Yes (Enterprise) |
| Claude Code imports | `~/.claude/settings.json`, `.claude/settings.json` | If third-party imports enabled | Mapped names (see below) | Follow Cursor third-party rules | Follow Cursor third-party rules |

Merge order (highest wins on conflicting hook **responses**; all matching hooks still **run**): Enterprise → Team → project `.cursor/hooks.json` → user `~/.cursor/hooks.json` → Claude project local / project / user ([Third Party Hooks](https://cursor.com/docs/reference/third-party-hooks)).

Paths: project hook commands are relative to the **project root**; user hook commands are relative to **`~/.cursor/`**. Cursor watches the files and reloads on save. The Hooks tab / Hooks output channel in the desktop app is the debug surface (not available on this Pro, no IDE installed).

**Zero-touch recommendation (Pharos):** merge the example into **`~/.cursor/hooks.json` once per machine**, not into each repo, and not with a hardcoded session id. That matches ADR-0016 and `docs/operations/agent-status-hooks.md`. Remaining per-machine (not per-session) setup: `pharos` must be on `PATH` or use an absolute binary path (user-hook cwd is `~/.cursor/`), plus `--owner-token-file` / `--node-token-file`. Do not commit project hooks unless intentionally dogfooding.

Hosted Cloud Agents will **not** see that user install. If Pharos later cares about Cloud Agent status, project (or team) hooks are required, and `sessionStart` / `sessionEnd` still will not fire there (see below).

This Pro currently has **no** `~/.cursor/hooks.json` and no `~/.cursor/hooks/` directory (read-only check, 2026-11-28). The example template is in the repo only.

### Events (agent session)

From official docs, Agent Chat hooks:

| Event | Role | Pharos status map today (`session_commands.rs`) | Notes |
| --- | --- | --- | --- |
| `sessionStart` | New conversation; fire-and-forget. Input: `session_id`, `is_background_agent`, `composer_mode`. Output may set `env`, `additional_context`. | `idle` | Cloud Agents: **not available**. Self-hosted workers: fires when a session claims the worker. |
| `beforeSubmitPrompt` | Before a user prompt is submitted; can validate / block | `working` | Claude name `UserPromptSubmit` maps here. |
| `preToolUse` / `postToolUse` / `postToolUseFailure` | All tools (Shell, Read, Write, MCP, Task, …); matchers filter | `working` | Cursor `preToolUse` does **not** special-case AskUserQuestion in the current mapper (Claude `PreToolUse` does). |
| `beforeShellExecution` / `afterShellExecution` | Permission / audit for shell | not in the Step-1 template | These **control** allow/ask/deny; they are a weak, unverified `waiting_human` sensor. |
| `beforeMCPExecution` / `afterMCPExecution` | MCP gate | not in template | Missing on hosted Cloud Agents; present on self-hosted workers for locally run MCP. |
| `beforeReadFile` / `afterFileEdit` | File policy | not needed for status | |
| `stop` | Agent loop ended (`status`: completed / aborted / error). May return `followup_message` (loop limit default 5). | `idle` | Turn finished, **not** process exit — same ADR rule as Claude/Codex `Stop`. |
| `afterAgentResponse` | After an assistant message. Input includes `text`. | `idle` | Do not forward `text` to Server. |
| `afterAgentThought` | After a thinking block (`text`, `duration_ms`) | would fall through to **`unknown`** if hooked | Do **not** add this to status hooks. |
| `sessionEnd` | Conversation ended (`reason`, `duration_ms`, `is_background_agent`, `final_status`, …) | `offline` | Cloud Agents: **not available** (tied to IDE session lifetime). Workers: fires when the claim is released. |
| `preCompact` | Observational, cannot block compaction | would fall through to **`unknown`** if hooked | **Use for context % only.** Skip for status. |
| `subagentStart` / `subagentStop` | Task-tool subagent lifecycle | **skipped** (`None`) | Must not rewrite the parent session state. Already tested. |
| `workspaceOpen` | IDE/CLI workspace open; no session id | n/a | Not a session status event. |
| Tab hooks | `beforeTabFileRead`, `afterTabFileEdit` | n/a | IDE Tab only; not Agent / CLI session. |

Claude Code name mapping (if third-party imports are on): `PreToolUse`→`preToolUse`, `PostToolUse`→`postToolUse`, `UserPromptSubmit`→`beforeSubmitPrompt`, `Stop`→`stop`, `SubagentStop`→`subagentStop`, `SessionStart`→`sessionStart`, `SessionEnd`→`sessionEnd`, `PreCompact`→`preCompact`. Claude `Notification` and `PermissionRequest` are **not** supported in Cursor ([Third Party Hooks](https://cursor.com/docs/reference/third-party-hooks)). That is why a dedicated `waiting_human` hook is **Unsupported / Unverified** in ADR-0016.

Exit codes: `0` = use JSON; `2` = deny; other = fail-open. Pharos `pharos hook --` is itself fail-open (1s deadline, silent stdout/stderr, always exit 0) and **forwards stdin** (`hook.rs`). Status commands must stay well under 1s.

### Stdin schema (common + session)

**Verified (vendor docs).** Every session hook also gets a common object (plus event-specific fields):

- `conversation_id` — stable conversation id (**this is the vendor session id to bind**)
- `generation_id` — changes every user message; do not bind on this
- `model`, optional `model_id`, optional `model_params` (e.g. `thinking`, `context`, `effort`, `fast`) — `context` here is the **selected window size** (e.g. 1m), not current usage
- `hook_event_name` — camelCase event name
- `cursor_version`, `workspace_roots`, `user_email`, `transcript_path` (null if transcripts disabled)

`sessionStart` / `sessionEnd` also document `session_id`, "same as `conversation_id`". The CLI executor is widely reported to inject `session_id` (= `conversation_id` unless overridden) on other events too (rimz, **Unverified** vs the common-schema table). Pharos already accepts, in order: `session_id`, `conversation_id`, `conversationId` (`session_commands.rs`). Keep that.

`workspaceOpen` omits `conversation_id` / `session_id` / `transcript_path`.

Environment variables on hook processes: `CURSOR_PROJECT_DIR`, `CURSOR_VERSION`, `CURSOR_USER_EMAIL` (if logged in), `CURSOR_TRANSCRIPT_PATH` (if enabled), `CURSOR_CODE_REMOTE`, `CURSOR_PLUGIN_ROOT`, plus `CLAUDE_PROJECT_DIR` alias. `sessionStart` `env` values are passed to later hooks in that session.

**Do not** ship `user_email`, prompt text, thinking text, tool_input, or transcript contents to Server. ADR-0016: status is display-only and must not include prompts or tool payloads.

### Cloud Agent hook caveats

Hosted Cloud Agents: project / team / enterprise hooks only; **no user hooks**. Missing: `sessionStart`, `sessionEnd`, MCP execution hooks, Tab hooks, `workspaceOpen`. Early read-only exploratory turns run **no hooks at all**. So Cloud Agent liveness will age out to `unknown` unless some other sensor exists.

Self-hosted workers (`agent worker`, "My Machines" or a pool) **do** run user hooks from that machine's `~/.cursor/hooks.json`, and `sessionStart` / `sessionEnd` fire on claim / release. CLI changelog v2026.11.19: worker hooks now receive `conversation_id`, `session_id`, `generation_id`, `model`, `user_email` (previously empty / unknown).

## 2. Session / chat id discovery, mapping, resume

### Canonical id

Bind Pharos `vendor_session_id` to Cursor **`conversation_id`** (UUID). Treat `session_id` as an alias when present. Never use `generation_id`.

How to obtain it:

- Hooks stdin (zero-touch).
- Interactive CLI: `/copy-conversation-id`.
- Headless: `session_id` on the `system` init event and on the terminal `result` object (`--output-format json` or `stream-json`).
- `agent create-chat` prints a new empty chat UUID (Pharos argv adapter already uses this; `is_chat_id` = ASCII hex / hyphen, length ≤ 128).
- Resume: `agent --resume <uuid>`, `agent --continue` (alias `--resume=-1`), `agent resume` (latest), `agent ls` (picker), slash `/resume`, `/fork`.

### Two (actually three) stores — do not mix

Observed on this Pro (read-only):

| Store | Path pattern | Id shape | Used by |
| --- | --- | --- | --- |
| CLI / terminal chats | `~/.cursor/chats/<workspace-hash>/<uuid>/store.db` | UUID | `agent`, `agent -p --resume`, `create-chat` |
| Transcripts (tooling / hooks) | `~/.cursor/projects/<workspace-slug>/agent-transcripts/<uuid>/<uuid>.jsonl` | same parent UUID | `transcript_path` / `CURSOR_TRANSCRIPT_PATH`; also `compaction/` and `subagents/` |
| ACP sessions | `~/.cursor/acp-sessions/<uuid>/meta.json` + `store.db` | UUID | `agent acp` (`session/new`, `session/load`) |

`meta.json` keys observed: `cwd`, `schemaVersion`, optional `title` only (no tokens opened).

**Verified (Pharos) + third-party ACP research:** argv adapter and ACP adapter are already separate (`cursor` vs `cursor-acp` in SUPPORT-AUDIT). Harness Notes (Cursor Agent 2026.10.12, not retested on 2026.11.22) states ACP sessions live under `~/.cursor/acp-sessions/`, and terminal `--resume` ids are **not** listed or loadable via ACP (and vice versa). Until a live cross-load test says otherwise, Node must **not** translate a CLI chat UUID into `session/load` or an ACP `sessionId` into `agent --resume`.

Resume in the argv adapter: `resume_session` rebinds the chat id and later runs `agent --print --trust --workspace … --resume <id>`. It does not attach to an already-running process.

`agent persist` is a fourth, process-lifetime concept (`persist`, `persist list`, `persist attach <session>`, `persist stop <session>`), for sessions that survive terminal / SSH disconnect. It is not a substitute for hook id mapping.

IDE composer chats: official hooks use the same `conversation_id` / `session_id` fields. This Pro has no Cursor.app, so the IDE on-disk layout was not verified here. Do not assume IDE composer ids share the CLI `~/.cursor/chats/` store without a later check on a machine that has the desktop app.

Pharos Node already drops updates from unbound `(vendor, vendorSessionId)` pairs. Register the id when the session is published, from `create-chat`, hook `sessionStart`, or ACP `session/new` / `session/load`.

## 3. Context window usage → percent

### What is actually available

**Best official signal (Verified vendor docs, 2026-11-28):** the `preCompact` hook, fired before automatic or manual (`/summarize`, alias `/compress`) compaction. It cannot block or change compaction. Event-specific stdin:

- `trigger`: `"auto"` or `"manual"`
- `context_usage_percent`: number 0–100
- `context_tokens`: current tokens
- `context_window_size`: max tokens
- `message_count`, `messages_to_compact`, `is_first_compaction`

**Normalize:** prefer `context_usage_percent` as reported. If only the two token fields are present and `context_window_size > 0`, use `round(100 * context_tokens / context_window_size)` and clamp to 0–100. If the window is missing or zero, report **unknown**. Attach `context_tokens` / `context_window_size` as optional detail for the session side panel (the "62% / 200k" treatment).

This value is a **snapshot at compaction time**. Between compactions it goes stale; after compaction the next official number arrives only at the next `preCompact` (or if another live source is later verified). Until the first `preCompact`, show **unknown** rather than inventing a percentage from transcript byte size.

### What does *not* currently give a reliable %

- **Common hook schema** has no usage fields (only `preCompact` does, officially).
- **On-disk transcripts** inspected here (`agent-transcripts/**.jsonl`) are `{role, message}` plus occasional `{type: "turn_ended", status: "success"}`. No token / usage keys. `compaction/INDEX.md` is a segment index (file, turns, approx bytes, keywords), not a token meter. Do not scrape message text to estimate tokens.
- **`store.db`**: SQLite under `~/.cursor/chats/` and `acp-sessions/`. The argv adapter's own crate comment says it does **not** read `~/.cursor` private databases, GUI state, or tokens. Keep that rule.
- **Headless output-format docs (current):** the `json` / `stream-json` terminal `result` object documents `duration_ms`, `result`, `session_id`, `request_id` — **not** usage. CLI changelog claims `reasoningTokens` / per-turn `usage` on headless `stream-json` (v2026.10.28 and earlier "token usage for scripts"). Treat stream-json `usage` as **Unverified** until a live `-p` payload is captured (do not parse and store raw token dumps in git).
- **`model_params` `context`:** selected window (e.g. 1m), not fill level. Useful as the denominator **if** a live token count appears elsewhere.
- **Slash `/context`:** mentioned in older changelog text; **not** listed on the current [slash-commands](https://cursor.com/docs/cli/reference/slash-commands) page (2026-11-28). Interactive only even if still present. `/usage` in older notes is account billing, not session window fill.
- **Custom CLI `statusLine`:** changelog and third-party write-ups describe a command that receives live window usage on stdin. This Pro's `cli-config.json` has **no** `statusLine` key. Do not add one from research automation (`don't change configs`). Optional later experiment, user-approved.

Third-party reports that `afterAgentResponse` / `stop` carry `input_tokens` / `output_tokens` / cache fields are **Unverified** against today's official event schemas (those events document `text` / `status` only). A later live stdin capture can confirm; until then do not depend on them.

### Recommended Pharos plumbing

1. Add `preCompact` to the Cursor hook example as a **context** report (or the same `pharos hook -- session status` path with extra optional fields), and teach the mapper to **skip** `preCompact` for the five-state machine (today an unmapped event becomes `unknown`, which would be wrong).
2. Node stores latest `{percent, tokens, window, source, at}` next to status; web shows a Claude-like ring / bar; stale after the ADR ~2 min clock only if we later get a continuous source — for `preCompact`, show "last measured at compaction" rather than flipping the % to unknown.
3. For Pharos-owned ACP / argv turns, optionally parse `usage` from `stream-json` **after** a one-off live confirmation; divide by the model window from `model_params` or a small vendor window table. If missing, leave unknown.
4. Subagents have **their own** windows; do not add child tokens into the parent bar. If a child `preCompact` fires, attribute it to `subagent_id`, not the parent.

## 4. Pushing messages into a running session

There is no single "type into the live TUI / IDE composer from the outside" API. Pick the transport Pharos already owns.

### A. ACP (recommended for sessions Pharos manages)

`agent acp` is a hidden command (in `agent --help`? **not listed** in the default command list; documented and `agent acp --help` works). JSON-RPC 2.0, newline-delimited, stdio.

Flow: `initialize` → `authenticate` (`cursor_login`, or pre-auth via `agent login` / `CURSOR_API_KEY` / `CURSOR_AUTH_TOKEN`) → `session/new` or `session/load` → `session/prompt` → handle `session/update` and `session/request_permission` (`allow-once` / `allow-always` / `reject-once`) → optional `session/cancel`.

Modes: `agent`, `plan`, `ask`. Cursor extension methods: blocking `cursor/ask_question`, `cursor/create_plan`; notifications `cursor/update_todos`, `cursor/task` (subagent), `cursor/generate_image`.

**Verified (Pharos):** `pharos-adapter-cursor` ACP adapter — start, resume via `session/load`, `send_prompt`, HITL, queue/steer/recovery — live on `2026.11.13-eacade1` (SUPPORT-AUDIT). This is the path that can answer `waiting_human` (permission / plan / question) correctly.

Limits: team-dashboard MCP is not supported in ACP mode; session id space is **not** the CLI chat store (see §2). Switching teams mid-run fails subsequent session methods (changelog v2026.11.19).

### B. Headless CLI (`-p` / `--print`)

`agent -p --trust --workspace <dir> --resume <uuid> "<prompt>"` with `--output-format json|stream-json`. Pharos argv adapter does exactly this (`cli.rs`). `--force` / `--yolo` auto-approves; without it, allowlisted/sandboxed actions run and the rest are rejected. Team admins can disable headless mode (policy, not a hard security boundary). `--force` errors if the team disabled "Run Everything".

This starts a **new process turn** on a stored chat; it does not attach to an already-running interactive process. The argv adapter **rejects mid-turn steer** ("use Queue + --resume"). Interrupt is process-group signal, not an in-band steer.

Interactive-only conveniences (`/resume`, queued follow-ups, `agent persist attach`) are for a human at the TUI, not for Node.

### C. Interactive CLI / IDE composer

**Unsupported** as an external inject target: no documented stdin/IPC to a running `agent` TUI or IDE Agent chat. Pharos should observe those via **user hooks** (status / context) and, if the user wants Node to *send* mail, bind a Pharos-managed ACP or argv session instead of scraping the IDE.

`sessionStart.additional_context` can inject context at creation only, not later user messages.

## 5. Sub-agents (and "background agents")

Keep two families separate in the UI and in Node.

### A. Task-tool subagents (parent Agent delegates)

Official [Subagents](https://cursor.com/docs/subagents) docs:

- Each subagent has an **isolated context window** and does not see parent history unless the parent put it in the prompt.
- Modes: **foreground** (blocks parent until done) vs **background** (returns immediately; long/parallel work).
- Built-in: **Explore**, **Browser**. Custom files:

  | Location | Where it loads |
  | --- | --- |
  | `.cursor/agents/` (also `.grok/agents/` if third-party imports on) | Editor, CLI, and Cloud Agents, this project |
  | `~/.cursor/agents/` | **Editor** and **self-hosted workers** only — **not** CLI, **not** hosted Cloud Agents |

  This Pro has no `~/.cursor/agents/` directory. Front matter can set `name`, `description`, `model` (`inherit` or an id), `is_background`, tools, etc.

- Hooks: `subagentStart` can allow/deny (`ask` is treated as deny). Input includes `subagent_id`, `subagent_type` (e.g. `generalPurpose`, `explore`, `shell`), `task`, `parent_conversation_id`, `tool_call_id`, `subagent_model`, `is_parallel_worker`, optional `git_branch`. `subagentStart` has no official `additional_context`; a `preToolUse` matcher on `^Task$` returning `updated_input.prompt` is the documented workaround (forum, 2026).
- `subagentStop`: `status` completed / error / aborted; `summary`, `duration_ms`, `message_count`, `tool_call_count`, `loop_count`, `modified_files`, `agent_transcript_path`. Output `followup_message` (same loop limit as `stop`).
- ACP notifies via `cursor/task` (`subagentType`, optional `agentId` to **resume** a previous subagent, `durationMs`). Changelog: completed subagents keep checkpoints across parent resume.

**Local transcript layout (Verified on this Pro):**

```text
~/.cursor/projects/<workspace-slug>/agent-transcripts/<parent-uuid>/
  <parent-uuid>.jsonl
  compaction/          # only after compaction
  subagents/<subagent-uuid>.jsonl
```

Subagent UUIDs also appear as sibling folders under `~/.cursor/chats/<workspace-hash>/` (same UUID as the jsonl file name). Status in jsonl: `turn_ended` + `status=success` when the child finished cleanly.

**Known bugs / holes (not retested today):**

- `subagentStop` **does not fire for background subagents** in multiple 2026-07 forum reports; Cursor staff confirmed. Foreground start+stop worked. Plan for missing stops: time out the child to `unknown`, or infer completion from the child's `turn_ended` / parent `cursor/task` notification.
- Documented `summary`, `modified_files`, and `agent_transcript_path` have been reported missing or null even when stop does fire.

**Pharos policy already right:** `subagentStart` / `subagentStop` (and Claude `SubagentStart` / `SubagentStop`) return `skipped=subagent` and must not move the parent among the five states. Display children under the parent session (id, type, status, duration, optional context % if a child `preCompact` arrives, link to transcript path). Do not use subagent quality as Super Agent dispatch (ADR-0017 v1 reputation is display-only anyway).

**Control:** deny at `subagentStart`; optional stop follow-up (usually leave unset). No clean "kill this background Task" API from Node. Resume via Task `resume` / ACP `agentId`. Nesting (a subagent spawning another) is **not documented as a supported product feature**; subagents inherit tools (including MCP, and possibly Task), so treat nesting as **Unverified**. Parallel subagents multiply token cost (official docs).

### B. Cloud / persist / worker "background agents"

Different product:

- `sessionStart.is_background_agent` / `sessionEnd.is_background_agent`
- Interactive `&` handoff to a Cloud Agent; continue at cursor.com/agents
- `agent persist` detach/attach/stop
- `agent worker` (My Machines or Enterprise pool)

These are **sessions**, not Task children. Map them with the same status hooks when hooks actually run (user hooks work on self-hosted workers; hosted Cloud Agents need project hooks and will not emit `sessionStart` / `sessionEnd`). Do not file them under the Task subagent tree unless `parent_conversation_id` says otherwise.

## 6. Limits, risks, recommended path, effort

### Limits and risks

- **Id spaces:** mixing CLI chat UUIDs with ACP `sessionId` will resume the wrong conversation or fail. Keep `cursor` and `cursor-acp` bindings separate.
- **`waiting_human`:** no Cursor equivalent of Claude/Codex `PermissionRequest` / `Notification`. Hook-only IDE/CLI sessions will mostly show `working` / `idle`. Use ACP `session/request_permission` (and plan / ask_question) when Pharos owns the session.
- **Status accuracy:** `stop` is idle, not offline. Cloud sessions may never emit `sessionEnd`. Rely on the ~2 minute expiry → `unknown`. Hooks can be missing, delayed, or spoofed; status must not gate authorization or delivery (ADR-0016).
- **Mapper pitfall:** unmapped events, including `preCompact` and `afterAgentThought`, currently become `unknown`. Do not hook them for status. Teach the mapper to skip them.
- **Privacy:** hook stdin can include email, thinking, tool args, assistant `text`. Forward only ids, event name, mapped state, and later compact context numbers. The 1s fail-open wrapper must stay fail-open.
- **Headless `--force`:** powerful and dangerous; keep Pharos argv default in line with existing allowlist behavior. Do not enable `--force` just to "make status tests easier" on a real repo.
- **Project hooks vs CLI:** official docs say project hooks work in CLI; Pharos hosted E2E (2026-11-28) found `agent --print` did not load project `.cursor/hooks.json` and used a temporary user-hook file instead. Until re-verified, zero-touch install = **user** hooks.
- **Do not** parse `mcp-auth.json`, `cli-config.json` `authInfo`, `ai-tracking` DBs, or `store.db` for integration. Do not print or commit credentials.
- **IDE not on this Pro:** desktop-composer specifics (UI context meter, composer storage path) remain **Unverified** locally. Official hooks still apply to the IDE on machines that have it.
- **Concurrent writers:** do not `--resume` / `session/load` a chat that a human TUI or another ACP client still owns.

### Recommended path

1. **Status (now):** keep `examples/hooks/cursor.status.hooks.json` as the user-level install (`sessionStart`, `beforeSubmitPrompt`, tool hooks, `stop`, `afterAgentResponse`, `sessionEnd`). One-time merge into `~/.cursor/hooks.json`. Node continues to translate `(cursor, conversation_id)` → `pharos_session_id` and drop unbound sessions. Prefer **adapter-observed** status on `cursor-acp` connections when both exist (ADR-0016 decision 7, newest timestamp wins).
2. **Context (next):** add `preCompact` as a context-only hook; skip it in the five-state mapper; show % + tokens/window in the session detail pane; unknown until the first compact. Optional later: confirm `stream-json` `usage` live, then fill % during Pharos-owned turns.
3. **Send to an Agent:** ACP `session/prompt` for Pharos-managed Cursor sessions (HITL included). Argv `-p --resume` only as the no-HITL queue transport already implemented. Do not try to type into the IDE or a foreign TUI.
4. **Subagents (next UI):** subscribe to `subagentStart` / `subagentStop` for **child rows only**; list `…/subagents/*.jsonl` when hooks are quiet; tolerate missing background stops; never let them flip parent status.
5. **Cloud Agents:** out of band unless product asks; would need project hooks and an expiry-based offline story.
6. **Docs:** this file is the registry. Update it when project-hook CLI behavior, stream-json usage, or `subagentStop` background bugs are retested — do not redo the whole vendor survey.

### Effort (engineering, after this research)

| Work item | Size | Notes |
| --- | --- | --- |
| User-hook install + verify on a real CLI and (on a machine with the IDE) one composer chat | 0.5–1 day | Template and mapper already exist |
| Mapper: skip `preCompact` / `afterAgentThought` / other non-status events | small | Prevents false `unknown` |
| Context % from `preCompact` + web meter | 1–2 days | Stale-until-compact copy must be honest |
| Confirm stream-json `usage` with one isolated `-p` capture | 0.5 day | Only after a scratch workspace test |
| Subagent child list (hooks + transcript dir) | 2–3 days | Include background-stop hole |
| ACP `waiting_human` overlay for `cursor-acp` | 1 day if not already surfaced | Permission / plan / question already in the adapter |
| Cross-load test CLI id ↔ ACP `session/load` | 0.5 day | Expected fail; document result here |
| Inject into IDE composer | **avoid** | No official API; high cost, low reliability |

Overall: Cursor is already a **Step-1-adjacent** vendor for status (example + mapper + live user-hook E2E 2026-11-28, idle/offline proven; `waiting_human` not). The highest-value remaining work is context % via `preCompact`, subagent child display, and keeping ACP as the managed send/HITL path.

## Appendix: local environment snapshot (2026-11-28, this Pro)

- CLI: `/Users/baixianger/.local/bin/agent` `2026.11.22-e9042b2`
- `~/.cursor/` top-level: `acp-sessions/`, `ai-tracking/`, `chats/`, `plugins/`, `projects/`, `skills-cursor/`, `agent-cli-state.json`, `cli-config.json` (keys only; `authInfo` not read). **No** `hooks.json`, **no** `hooks/`, **no** `agents/`
- `cli-config.json` notable non-secret settings: `approvalMode=allowlist`, `sandbox.mode=disabled`, `steering=true`, default model Auto / `modelId=default`
- Cursor desktop app: not installed on this machine
- Pharos hook example and CLI camelCase mapping: present on branch work as of this research; operations doc already tells operators to merge into `~/.cursor/hooks.json`

## Machine quota wiring check — 2026-11-30

Cursor documents account plan usage and limits. Pharos reuses the pinned community native-token/usage adapter; it requires the JavaScript bundle alongside the native reader. CLI presence accepts `agent` or `cursor-agent`; a limited daemon PATH is insufficient for detection. [Official reference](https://cursor.com/help/models-and-usage/usage-limits). Split Node now initializes both native readers using its private data root, matching the legacy combined-host setup. No vendor sign-in or renewal is performed by this change.
