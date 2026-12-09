---
summary: Vendor integration sources and machine quota wiring, rechecked 2026-11-30.
---

# Claude Code (Anthropic CLI) — Pharos vendor integration research

Session 读取、attach、恢复、发送及 T3 / Orca 对照统一维护在 [Session access quirks](../../providers/session-access-quirks.md)；本页旧日期的厂商资料不代表新版 TUI 已逐家验收。

- **Date:** 2026-11-28
- **Vendor slug:** `claude-code`
- **Vendor / product:** Claude Code (Anthropic CLI; also Desktop / IDE / cloud sessions)
- **Versions checked:**
  - Pro CLI: **2.1.328** at `/Users/baixianger/.local/bin/claude` (resolves under `~/.local/share/claude/versions/` per existing pitfall) — **Verified (probe)**
  - Pro Desktop live metadata (`~/.claude/sessions/<pid>.json` `version` field): **2.1.331**, `entrypoint: claude-desktop` — **Verified (on-disk, 2026-11-28)**
  - Pharos SUPPORT-AUDIT baseline: **2.1.319**; live session/approvals/queue evidence: **2.1.328** (audit date 2026-11-22)
  - Mac mini (`Xiangs Mac mini`): `claude` **not on PATH**; `~/personal/pharos` checkout is older (no `docs/adr/0016-vendor-hook-status-mapping.md`, no `docs/research/`). Adapter source `rust/crates/pharos-http/src/services/claude_adapter.rs` is present. No additional mini-only research to merge.
- **This file's status:** Registered so this research is not repeated. Complements ADR-0016; does not replace it.

## Managed stream and model flag (2026-12-08)

Read-only local `claude --version` / `claude --help` on Claude Code 2.1.339 confirms `--model` and `--include-partial-messages` for print-mode stream JSON. The managed adapter passes a requested startup model and consumes partial native stream events as previews; final assistant/result frames remain authoritative. Provider input catalogs and reasoning-effort mutation are not established by these flags and remain unadvertised until independently supported.

Managed preview belongs to the Pharos-owned process and active Session/turn. Reading an older external transcript is a separate, bounded read-only history path; it does not attach to the external writer or prove token streaming. No model request or live Session was run for this documentation check. See [Anthropic streaming event semantics](https://platform.claude.com/docs/en/build-with-claude/streaming) and [Claude Code headless output](https://code.claude.com/docs/en/headless).

## Evidence classes

| Label | Meaning |
| --- | --- |
| **Verified (vendor docs)** | Confirmed against official docs fetched 2026-11-28 |
| **Verified (CLI help / probe)** | Confirmed against `claude --help` / `--version` / flag parse on Pro 2.1.328 |
| **Verified (Pharos)** | In-repo ADR, code, templates, pitfalls, or last-night E2E |
| **Verified (on-disk)** | Read-only inspection of transcript / session-metadata *structure* on the Pro (no secrets, no message text quoted) |
| **Unverified** | Plausible; no live Pharos proof, or docs/implementation gap |
| **Unsupported / do-not-use** | Not a supported Pharos path |

## Official sources (fetched 2026-11-28)

- Hooks reference: https://code.claude.com/docs/en/hooks
- Hooks guide: https://code.claude.com/docs/en/hooks-guide
- Status line: https://code.claude.com/docs/en/statusline
- CLI reference: https://code.claude.com/docs/en/cli-reference
- Headless / programmatic: https://code.claude.com/docs/en/headless
- Sessions (resume + transcript location): https://code.claude.com/docs/en/sessions
- Agent SDK overview: https://code.claude.com/docs/en/agent-sdk/overview
- Agent SDK streaming / send to a running agent: https://code.claude.com/docs/en/agent-sdk/streaming-vs-single-mode
- Docs index: https://code.claude.com/docs/llms.txt

## Existing Pharos research (read first; not repeated as new discovery)

- `docs/adr/0016-agent-status-via-hooks.md` — five display states; zero-touch `pharos hook -- session status`; Node translates `(vendor, vendor_session_id)` → `pharos_session_id`; unbound dropped; display-only; ~2 min → `unknown`
- `docs/adr/0016-vendor-hook-status-mapping.md` — Claude event map (docs fetched 2026-11-27); Step-1 candidate
- `docs/operations/agent-status-hooks.md` — install/verify; isolated-HOME gotcha
- `examples/hooks/claude-code.status.settings.json` — illustrative global hooks (not installed into this repo's project settings)
- `docs/cli-daemon.md`, `rust/crates/pharos-cli/src/hook.rs`, `session_commands.rs::map_hook_event_to_state`
- `rust/crates/pharos-adapter-claude/src/lib.rs` — stdio stream-json control protocol adapter (Pharos source relocation, 2026-12-07; vendor behavior unchanged)
- `rust/crates/pharos-adapter-claude/src/history.rs` — bounded native text-history reader; Node HTTP retains authorization and the outer Session-bound cursor
- `docs/providers/SUPPORT-AUDIT.md` — transport labeled `tool-callback`; **Context Summary = n/a** (not implemented)
- `integrations/claude-channel/README.md` — MCP Channel contract; **does not write Claude's private inbox-socket protocol**
- Pitfalls: `internal/pitfalls/2026-11-17_threads-binding-hook-lifecycle.md` (Stop ≠ process exit), `2026-11-17_claude-exit-recovery.md`, `2026-11-20_claude-ssh-login-context.md`
- Last-night (2026-11-28) real hook E2E on Pro: Claude produced **idle / working / offline / unknown**. `waiting_human` was **not** live-fired for Claude (Codex reached it via `PermissionRequest`). Script: `Scripts/run_agent_status_e2e.sh`
- **Auth pitfall (owner 2026-11-28):** macOS OAuth is in the **login Keychain**, not `~/.claude.json`. Isolated HOME E2E wrongly looked “expired.” Live turns must use **real HOME**; isolate hooks via temp project / `--settings` only. `-p --output-format stream-json` also needs `--verbose`.

User global `~/.claude/settings.json` on the Pro currently has **no hooks** (only `theme`, `skipWorkflowUsageWarning`) — **Verified (on-disk keys only)**.

---

## 1. Session identity

**Stable id.** A Claude session is a UUID.

- Hook / status-line stdin field: `session_id` — **Verified (vendor docs)**
- Transcript records use `sessionId` (camelCase) on every JSONL line — **Verified (on-disk)** in Pharos evidence transcripts and last-night E2E workspace
- Live process metadata uses `sessionId` — **Verified (on-disk)** in `~/.claude/sessions/<pid>.json`
- CLI can pre-assign it: `--session-id <uuid>` (must be a valid UUID) — **Verified (CLI help)**
- Resume by id, name, or **absolute `.jsonl` path**: `claude --resume <id|name|path>` — **Verified (vendor docs + CLI help)**
- Rechecked 2026-12-02: [Claude Code's session documentation](https://code.claude.com/docs/en/how-claude-code-works) describes resume as reopening an existing conversation with its existing ID. A Pharos `claude-<uuid>` process key is not that vendor ID; do not pass it to `--resume`.
- `--continue` / `-c` resumes the most recent session in the **current directory** — **Verified (CLI help)**
- `--fork-session` (with `--resume` / `--continue`) and `/branch` mint a **new** session id — **Verified (vendor docs)**
- `--name` sets a display name used by the picker / resume-by-name — **Verified (CLI help)**

**Where transcripts live.** Default: `~/.claude/projects/<encoded-cwd>/<session-uuid>.jsonl`, where `<encoded-cwd>` is the working-directory path with non-alphanumeric characters replaced by `-` — **Verified (vendor docs: sessions page)** and **Verified (on-disk)** (e.g. `/Users/baixianger/personal/pharos` → `~/.claude/projects/-Users-baixianger-personal-pharos/`; last-night scratch: `.../-Users-baixianger-personal-pharos--tmp-pharos-p5-e2e-workspace/<uuid>.jsonl`).

- Subagent transcripts: `.../<parent-uuid>/subagents/agent-*.jsonl` — **Verified (on-disk)**
- Override root with `CLAUDE_CONFIG_DIR`; optional `CLAUDE_CODE_PROJECT_DIR_NAME` (only honored when `CLAUDE_CONFIG_DIR` is set) — **Verified (vendor docs)**
- `--no-session-persistence` (print mode) does not save / cannot resume — **Verified (CLI help)**
- `claude purge` deletes a project's local transcripts/tasks/file-history and its `~/.claude.json` entry — **Verified (CLI help)**; do not run as part of research
- Hooks and the status line also receive `transcript_path` — **Verified (vendor docs)**

**Live process index (undocumented).** `~/.claude/sessions/<pid>.json` holds `sessionId`, `cwd`, `status` (observed: `idle`), `kind` (`interactive`), `entrypoint` (`claude-desktop` or similar), `hostSessionId`, and a `messagingSocketPath`. Companion `.key` files exist — **do not read or use them**. The index is written by the **Desktop** app (every entry observed on Pro was `entrypoint: claude-desktop`); a TUI session does not appear there, so this file is an observation aid, **not** the source of truth for whether a session can receive messages. — **Verified (on-disk structure, 2026-12-09)**

**Cross-session messaging is documented and TUI sessions bind a socket too.** Claude Code ≥ 2.1.224 (macOS/Linux/WSL 2; ≥ 2.1.234 native Windows) binds a per-session inbox socket for every session with messaging enabled: interactive sessions and long-running `claude -p` workers do, bare mode does not. The official handles are `/status` → `Peer address` (`uds:<path>`, on Pro observed `uds:/tmp/cc-socks/66797.sock` on 2.1.339) and the `CLAUDE_CODE_MESSAGING_SOCKET` environment variable. The socket is user-scoped; native Windows requires an auth line with `CLAUDE_CODE_MESSAGING_TOKEN`. Delivery runs through the receiving session's `crossSessionInbound` (`accept` / `hold` / `refuse`); a poster that is not the session's own child — such as an external Node — is treated as a peer message, so a bypass-mode receiver holds it for approval. Messages are plain text (no approvals, commands never execute), about 1M characters max, with burst and loop throttles. — **Verified (vendor docs, fetched 2026-12-09) / Verified (probe: TUI 2.1.339 `/status` showed a `uds:` peer address)**

**Resume caveats.**

- `-p` / Agent SDK sessions are omitted from the session picker and from `claude --continue`, but can still be resumed **by session id** — **Verified (vendor docs)**
- Since **v2.1.285**, `claude --resume <id>` of a **still-running background** session attaches (`claude attach`) and can send a command-line prompt as the next turn; several flags (piped IO, `--permission-mode`, `--output-format json`, etc.) change this and may exit 1 instead — **Verified (vendor docs)**
- Two concurrent writers on the same session id can lose messages; fork instead — **Verified (vendor docs)**
- Desktop / claude.ai/code / VS Code keep their own session lists; Desktop can resume a CLI session. A `hostSessionId` (`local_…`) is distinct from the UUID `sessionId` — **Verified (docs + on-disk)**
- Pharos adapter captures `session_id` / `sessionId` / `new_session_id` from init/system/reset/result frames and supports `--resume` on spawn — **Verified (Pharos)**

**Pharos mapping.** Hooks report the vendor UUID as `vendor_session_id`. Node looks up the binding and emits `pharos_session_id`. Unbound updates are dropped (ADR-0016).

---

## 2. Status hooks

**Surface.** Command hooks are first-class and already the ADR-0016 Step-1 path. Official docs: hooks fire in terminal, IDE, Desktop, and cloud sessions (cloud sessions do **not** read the user's local `~/.claude/settings.json`).

**Config loci** — **Verified (vendor docs)**:

| Location | Scope |
| --- | --- |
| `~/.claude/settings.json` | User, all projects (recommended Pharos install) |
| `.claude/settings.json` | Project, shareable |
| `.claude/settings.local.json` | Project, typically gitignored |
| Managed / enterprise policy | Org-wide; can set `allowManagedHooksOnly` and **suppress** user/project/plugin hooks |
| Plugin `hooks/hooks.json` | While the plugin is enabled |
| Skill / subagent frontmatter | Limited to that skill/subagent |

Schema: `hooks` → event name → matcher groups → `{ "type": "command", "command": "...", "timeout": N }` — **Verified (vendor docs + Pharos template)**.

**Trust / suppressors.**

- Workspace trust dialog is required for hooks and for `statusLine` (same rule). Until accepted, status line is blank (`Status line command skipped: workspace trust not accepted`) — **Verified (vendor docs)**
- `claude -p` / non-TTY **skips the workspace trust dialog** — **Verified (CLI help)**; only use in trusted dirs
- Last-night E2E: global/enterprise `~/.claude` settings can suppress **project** hooks; the script used an isolated `HOME` that kept auth material and installed the example hooks — **Verified (Pharos)**
- `/hooks` is a read-only browser of configured hooks — **Verified (vendor docs)**
- `"disableAllHooks": true` disables non-managed hooks; `--settings '{"disableAllHooks": true}'` wins for one run; managed hooks cannot be disabled from user/project settings — **Verified (vendor docs)**
- `--bare` and `--safe-mode` skip user/project/plugin hooks (managed / built-in hooks still apply) — **Verified (CLI help)**
- Hook stdout is a **decision channel** on several events (`PermissionRequest` can `allow` / `deny`). Pharos `pharos hook --` **discards stdout/stderr**, 1s deadline, always exits 0 — **Verified (Pharos)**. Keep it that way: status hooks must never auto-approve.

**Common stdin fields** (command hooks) — **Verified (vendor docs, 2026-11-28)**:

`session_id`, `hook_event_name`, `cwd`, `transcript_path` (may lag the in-memory turn), `prompt_id` (after first user input), `permission_mode`, `effort`, optional `scratchpad_dir` (≥ 2.1.257), `agent_id` / `agent_type` inside a subagent. Event-specific: `tool_name` / `tool_input`, `notification_type`, SessionStart `source`, etc. Hook payloads do **not** include context-window percentages.

**ADR-0016 / CLI map** (`session_commands.rs`, unit-tested) — **Verified (Pharos)**:

| Event | → state | Notes |
| --- | --- | --- |
| `SessionStart` | `idle` | Reconcile, not create. `source`: `startup` \| `resume` \| `clear` \| `compact` \| `fork` |
| `UserPromptSubmit` | `working` | |
| `PreToolUse` | `working`, or `waiting_human` if `tool_name` is `AskUserQuestion` / `ask_question` | |
| `PostToolUse` / `PostToolUseFailure` / `PostToolBatch` (+ CLI also maps `PreInvocation` / `PostInvocation` / `PreModelRequest` / `PostModelRequest`) | `working` | Coalesce under Node rate limits |
| `PermissionRequest` | `waiting_human` | Fires immediately (docs) |
| `Notification` + `permission_prompt` \| `agent_needs_input` \| `elicitation_dialog` \| `elicitation_url_dialog` | `waiting_human` | `permission_prompt` waits ~6s (docs) |
| `Notification` + `idle_prompt` \| `agent_completed` | `idle` | Matcher names verified in docs; last-night live fire **Unverified** |
| `Notification` + anything else | `unknown` | CLI conservative default |
| `Stop` | `idle` | **Turn finished, not process exit** (docs + pitfall). Never map to `offline` |
| `StopFailure` | `unknown` | |
| `SessionEnd` | `offline` | `reason`: `clear` \| `resume` \| `logout` \| `prompt_input_exit` \| `other` |
| `SubagentStart` / `SubagentStop` | **skip** (`None`) | Must not rewrite the parent session |

**Last-night live:** Claude hooks produced `idle`, `working`, `offline`, `unknown`. `waiting_human` live fire for Claude is still **Unverified (Pharos)** (template and unit map are in place; Codex did live-fire `PermissionRequest`). Notification matcher live fire remains **Unverified**.

**Newer hook events** documented 2026-11-28 but **not** in the Step-1 template / CLI map: `Setup`, `UserPromptExpansion`, `PreSkillShellCommand`, `PermissionDenied`, `MessageDisplay`, `TaskCreated`, `TaskCompleted`, `TeammateIdle`, `InstructionsLoaded`, `PreModelSwitch`, `PostModelSwitch`, plus others on the hooks reference (`CwdChanged` / `FileChanged` appear in env-file notes). Recommendation: **do not wire them in Step 1**; if they are later wired with the same command, unknown events currently map to `unknown` (except subagent skip). Do not invent `waiting_human` from `PermissionDenied`.

**`waiting_human` sources (priority):**

1. `PermissionRequest` hook — best sensor (immediate) — docs verified; live Claude **Unverified**
2. `Notification` matchers above — delayed / ancillary
3. `PreToolUse` + `AskUserQuestion`
4. Adapter `control_request` / `can_use_tool` (HITL path in `claude_adapter.rs`) — **Verified (Pharos, live 2.1.328 in SUPPORT-AUDIT approvals cell)**; this is the question/approval channel, not the display-status hook. Can *inform* display if hooks are missing (ADR-0016 decision 7) — wiring as a status feed is **Unverified** today
5. Do **not** treat hook-based `waiting_human` as authorization; approvals stay on HITL

**`offline`:** `SessionEnd` hook; adapter `is_disconnected` / process exit (pitfall: report disconnect **before** writing a new prompt so the session service can resume the same native id). ~2 min silence → `unknown`, not `offline`.

**Hook types beyond command.** Official docs also describe HTTP hooks, MCP-tool hooks, prompt/agent hooks, async hooks, and in-process plugin “mod” hooks. Pharos Step 1 stays on **command** + `pharos hook --`.

---

## 3. Context window usage

**Best source: `statusLine` command stdin** — **Verified (vendor docs)**. This is the same surface Claude's own UI uses for the context ring.

Configure in `~/.claude/settings.json` (or project settings):

```json
{
  "statusLine": {
    "type": "command",
    "command": "…",
    "padding": 0,
    "refreshInterval": 30
  }
}
```

Notable stdin fields: `session_id`, `transcript_path`, `model.id` / `model.display_name`, `context_window.*`, costs, rate limits, `exceeds_200k_tokens`.

`context_window` fields:

| Field | Meaning |
| --- | --- |
| `total_input_tokens` | Tokens currently in the window (input + cache write + cache read) |
| `total_output_tokens` | Output tokens from the most recent response |
| `context_window_size` | Max window size (docs example: 200000; actual size is model/account-specific) |
| `used_percentage` | **Pre-calculated** percent used |
| `remaining_percentage` | Pre-calculated remaining |
| `current_usage.{input,output,cache_creation_input,cache_read_input}_tokens` | Breakdown; `null` before first API response and after `/compact` until the next call |

**Official formula (match Claude's ring):**

```
used = input_tokens + cache_creation_input_tokens + cache_read_input_tokens
     = context_window.total_input_tokens
pct  = used_percentage   # or used / context_window_size * 100
```

Use **input-only**. Do **not** add `output_tokens`. Do **not** use `params.max_tokens` from transcripts (observed **128000** on evidence runs — that is the **output cap**, not the context window) — **Verified (on-disk + vendor docs)**.

`used_percentage` / `remaining_percentage` may be `null` early in a session; `/context` can read slightly higher than the status line until the next API response — **Verified (vendor docs)**. Workspace trust is required; scripts must exit 0 quickly; 300ms debounce; `refreshInterval` keeps updates alive while idle.

**Fallback: transcript JSONL** — **Verified (on-disk)** on Pharos evidence and last-night E2E files.

- Assistant records: `message.usage.{input_tokens,cache_creation_input_tokens,cache_read_input_tokens,output_tokens}`
- `cost-state` records: `modelUsage.<model>.{inputTokens,cacheReadInputTokens,cacheCreationInputTokens,outputTokens,…}` (session-cumulative; prefer the latest **assistant** `message.usage` for *current window*, or status-line totals)
- Hooks give `transcript_path` but not usage; a `Stop` hook may read the path (it can lag — docs recommend `last_assistant_message` for final text, not for tokens)

Window **limit** is not stored as a dedicated field on the assistant usage object. Without `statusLine.context_window_size`, inferring 200k is only a fallback (`exceeds_200k_tokens` is a **fixed 200k flag**, “regardless of actual context” — docs). Prefer the status-line size.

**Not in hook stdin.** SUPPORT-AUDIT **Context Summary** for Claude is `offline:n/a / n/a` — Pharos has no context-% pipeline yet.

**Recommended Pharos path:** add a zero-touch `statusLine` command (or extend `pharos hook` / a sibling) that POSTs `{vendor, vendor_session_id, used, limit, pct}` to the Node, same binding/drop rules as status, display-only. Fallback: Node tails `transcript_path` after `Stop` / assistant events. Do not scrape the TUI.

---

## 4. Message delivery IN and replies OUT

### Into a Pharos-managed session (recommended)

Existing `ClaudeCliAdapter` already drives a long-lived `claude` process:

```
claude --print --verbose
       --input-format stream-json --output-format stream-json
       --permission-prompt-tool stdio
       --permission-mode default|bypassPermissions
       [--resume <vendor-session-id>]
```

- `--permission-prompt-tool` is still accepted on 2.1.328 (`argument missing` if no value) even though `claude --help` lists it only inside `--permission-prompts` text; official CLI reference still documents it. The Agent SDK uses the same stdio `can_use_tool` control channel — **Verified (CLI probe + Pharos + unofficial/SDK writeups; official CLI reference 2026-11-28)**
- Inbound user text: write a stream-json user message on stdin (`send_prompt`) — **Verified (Pharos)**
- Permissions / `AskUserQuestion`: `control_request` → Node/HITL → `control_response`; `control_cancel_request` withdraws — **Verified (Pharos)**
- Interrupt / wait for `result` frames; capture drifting native ids (`conversation_reset` / `new_session_id`) — **Verified (Pharos)**
- After process death: report disconnected **before** the next write; session service resumes the same native id — **Verified (pitfall + live 2.1.319/2.1.328)**
- SSH vs GUI can disagree on OAuth visibility; auth status alone does not prove a real turn — **Verified (pitfall 2026-11-20)**. Last-night: Claude login later expired and needs a human re-login on the Pro.

This is the ADR-0015 “Send to an Agent” path: Node pushes into the session it owns.

### Into a user-owned interactive TUI / Desktop session

| Mechanism | Verdict |
| --- | --- |
| `claude --resume <id> "prompt"` / `claude attach` on a **running background** session (≥ 2.1.285) | Documented; still messy with flags / waiting-for-human (prompt is not sent while a question is pending) — **Verified (docs)**; Pharos live wiring **Unverified** |
| `claude -p --resume <id>` when the session is **not** a running bg session | Documented follow-up for headless/SDK sessions — **Verified (docs)** |
| Agent SDK streaming input (`query()` with streaming mode) | Official “send messages to a running agent” — **Verified (docs)**; it wraps the same CLI |
| MCP Channel (`integrations/claude-channel`) | Supported research-preview channel; requires `claude --dangerously-load-development-channels` — **Verified (Pharos README)**; treat as optional, not Step-1 |
| tmux paste | Works as a last-resort tty hack; not structured, races with the TUI — **Inferred**; do not make this the primary path |
| `/tmp/cc-socks-<uid>/<pid>.sock` inbox socket | Documented cross-session messaging (≥ 2.1.224); interactive and `-p` sessions bind one, bare mode does not. Usable for delivery subject to `crossSessionInbound`; an external poster is not an own-child, so a bypass-mode receiver holds it. — **Verified (docs + probe 2026-12-09)** |
| Remote Control | Official cross-device attach to a local session — **Verified (docs exist)**; not a Node API |

### Replies OUT

- Agent → Channel/Thread: the agent (or a skill) runs `pharos … --to` (ADR-0015) — intended product path
- Node can also forward assistant text from the stream-json `assistant` / `result` frames of a **managed** process — already how the adapter accumulates a turn
- Hook stdout is not a message bus (and is discarded by `pharos hook --`)
- MCP tools can post out if an MCP server is configured; that is optional

---

## 5. Programmatic control surfaces

| Surface | Role | Verdict for Pharos |
| --- | --- | --- |
| Interactive CLI (default) | Human TUI | Status via hooks; inbound delivery is weak |
| Headless `-p` / `--print` + `stream-json` stdio | **Primary managed-session control plane** | Already implemented in `claude_adapter.rs` |
| `--permission-prompt-tool stdio` + `control_request`/`control_response` | Approvals / questions | Already implemented |
| `--permission-mode` (`acceptEdits`, `auto`, `bypassPermissions`, `manual`→runtime `default`, `dontAsk`, `plan`) | Session policy | Use `default` unless the user chose yolo; never silently bypass |
| `--permission-prompts host\|none` (≥ 2.1.259) | Who answers prompts in print mode | `host` for managed sessions |
| Agent SDK (Python / TypeScript) | Library that **spawns the same Claude Code binary** | Useful reference; no need to add a second runtime if the Rust adapter already speaks stdio |
| MCP | Tools the agent can call; also hook type | Optional outbound / Channel preview; not the status path |
| ACP / app-server JSON-RPC | — | **Claude Code has no first-party ACP or app-server flag** on 2.1.328 help or official docs index. SUPPORT-AUDIT transport is `tool-callback`, not `acp-stdio`. Third-party wrappers may add `--acp`; that is not this vendor |
| Background sessions (`--bg`, `claude attach/logs/stop/rm/agents/respawn`) | Detached CLI jobs | Possible future “user left a session running” path; live Pharos use **Unverified** |
| `--include-hook-events` on stream-json | Hook lifecycle on the stdout stream | Could correlate status without shell hooks inside a managed process — **Unverified** as a Pharos feed |
| Cloud / `--cloud` / `--environment` | Hosted sessions | Hooks there do not read local user settings |

There is **no** Claude equivalent of Codex app-server that Pharos should adopt instead of stdio stream-json.

---

## 6. Recommended Pharos integration path

**Already in place (keep):**

1. Zero-touch command hooks → `pharos hook -- session status` → Node bind/translate → Server display (ADR-0016). Install the checked-in template into **user-global** `~/.claude/settings.json` when the operator is ready (not into the repo project file). Isolated-HOME / managed-policy suppression is a known install gotcha.
2. Managed sessions via `ClaudeCliAdapter` stream-json + stdio permission tool (Send-to-Agent, HITL, resume, exit recovery).
3. Replies to Channel/Thread via CLI `--to`.
4. Display-only: status never authorizes and never auto-approves via hook stdout.

**Do next (this research's incremental work):**

1. **Context %:** add a `statusLine` reporter (same Node endpoint family, binding required) using `context_window.used_percentage` + `context_window_size`; transcript `message.usage` as fallback. This fills the SUPPORT-AUDIT “Context Summary = n/a” gap and the Channel right-rail “session details” UI.
2. **Live-prove Claude `waiting_human`** once OAuth on the Pro is refreshed (PermissionRequest and/or a real approval prompt). Keep Notification matchers as backup.
3. Optionally observe adapter `can_use_tool` / outstanding questions as a status fallback when hooks are missing (ADR-0016 #7).
4. Do not build on undocumented sockets; do not treat MCP Channels preview as required; do not use tmux paste as the primary inbound path.

**Effort:** **Low–medium.** Status hooks + managed stdio delivery are largely implemented and live-tested (except Claude `waiting_human` and context %). Context % is a well-documented, bounded slice. Interactive-TUI inbound remains a separate, higher-uncertainty product decision.

**Risks**

- OAuth / keychain context (GUI vs SSH vs LaunchAgent); expired login blocks live proof
- Managed/enterprise policy or `disableAllHooks` can silently disable user hooks
- Project hooks may not fire if global/enterprise settings suppress them — prefer global install + isolated tests
- Hook stdout can approve tools — wrapper must stay fail-open and silent
- Subagent hook events share parent `session_id` plus `agent_id`; already skipped in the mapper — keep it that way
- Concurrent `--resume` of one id corrupts the transcript
- `--bare` / `--safe-mode` / `--no-session-persistence` hide hooks or history
- Status and context % are hint-quality; they must not drive approval or delivery
- Private session sockets and `.key` files are out of bounds

**Open questions**

- Should context % ride the existing `POST /sessions/status` body or a sibling field/endpoint?
- After hook install, does `statusLine` need its own one-click merge into `~/.claude/settings.json` without clobbering the user's current status line?
- Live Claude `PermissionRequest` / Notification `permission_prompt` still need a post-login E2E on 2.1.328+
- Whether to surface Desktop-only sessions (same UUID transcripts, different `entrypoint`) automatically in Node discovery
- Whether `--include-hook-events` can replace shell hooks **inside managed -p processes** (probably not for user TUI/Desktop)
- Newer hook events (`PermissionDenied`, team/teammate, model switch) — map later or ignore
- Background-session attach as a way to inject into a user-started `--bg` job, vs requiring Pharos to own the process

## Compact summary

| Topic | Result |
| --- | --- |
| Session id | UUID (`session_id` / `sessionId`); transcripts `~/.claude/projects/<encoded-cwd>/<uuid>.jsonl`; resume `--resume` / `--continue` / `--session-id` / `--fork-session` |
| Status hooks | Command hooks in user/project/managed/plugin settings; stdin `session_id` + `hook_event_name` (+ `notification_type` / `tool_name`); template + CLI map exist; last-night live: idle/working/offline/unknown |
| waiting_human | Map: `PermissionRequest`, selected `Notification` matchers, `PreToolUse`+`AskUserQuestion`; Claude live fire still Unverified; HITL `can_use_tool` is a separate verified path |
| Context % | **statusLine** `context_window.used_percentage` / `context_window_size` (official formula: input+cache_write+cache_read); fallback transcript `message.usage`; not implemented in Pharos yet |
| Delivery in | Managed: stream-json stdin + `--permission-prompt-tool stdio` (existing adapter). User TUI: weak (bg attach ≥2.1.285, MCP channel preview). No ACP. Do not use private sockets or tmux as primary |
| Recommended path | Keep hooks + existing stdio adapter; add statusLine context %; prove Claude waiting_human after re-login; install hooks globally when ready |
| Effort | Low–medium (status mostly done; context % is the main new slice) |

## Machine quota wiring check — 2026-11-30

Official costs documentation describes `/usage` for plan usage. Pharos already delegates its native usage read to the pinned Magpie Claude CLI reader; session-token sums do not supply five-hour or weekly limits. [Official reference](https://code.claude.com/docs/en/costs). Split Node now initializes both native readers using its private data root, matching the legacy combined-host setup. No vendor sign-in or renewal is performed by this change.

## Interrupted tool marker (2026-12-02)

A dedicated local Claude turn produced the exact journal marker `[Request interrupted by user for tool use]` after its tool result. The existing correlated-interrupt check accepts that marker and `[Request interrupted by user]` only when descended from the submitted prompt UUID without a later ordinary user turn. An [Anthropic Claude Code issue](https://github.com/anthropics/claude-code/issues/86001) independently reports this tool-use variant and cautions that interruption does not establish that a running tool had no side effects. Marker evidence establishes the interrupted turn, not reversal of effects.

## Local transcript reading recheck (2026-12-06)

[Claude's session browser guide](https://platform.claude.com/cookbook/claude-agent-sdk-05-building-a-session-browser) describes `get_session_messages` as a local file read that does not require the agent to be running. This does not need a model login; an unreadable or inaccessible local file is a separate filesystem problem. The [current Python SDK implementation](https://github.com/anthropics/claude-agent-sdk-python/blob/main/src/claude_agent_sdk/_internal/sessions.py) reconstructs the main `parentUuid` chain, handles compaction boundaries, and recovers parallel tool results. It currently reads the transcript into memory before reconstruction; its `limit` and `offset` do not establish bounded file I/O or memory.

Pharos discovered Claude Session history is not yet implemented: Node `history-page` explicitly rejects non-Codex discovered sources. A `502 unsupportedOperation` from that path is therefore not evidence that a Claude company account was rejected. A future reader must bind the local discovered identity, config home, project cwd and transcript path; use bounded reads and a cursor stable across appends; reject changed/truncated sources and ambiguous chains; and preserve branch, compaction and parallel-tool semantics. It must not resume, attach, or send messages merely to read history. Until tested against representative real transcripts, this remains a design, not supported functionality.
