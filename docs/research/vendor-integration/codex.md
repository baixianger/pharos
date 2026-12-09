---
summary: Codex integration notes with versioned history and existing-daemon queue limits; queue reliability rechecked against official 0.174 source on 2026-12-06.
---

Session 读取、attach、恢复、发送及 T3 / Orca 对照统一维护在 [Session access quirks](../../providers/session-access-quirks.md)；本页旧日期的厂商资料不代表新版 TUI 已逐家验收。

## Read-only history — 2026-12-05

The [current app-server reference](https://learn.chatgpt.com/docs/app-server) documents `thread/turns/list` as a cursor-paginated history read that does not resume a thread. `itemsView: "full"` requests full items; a cursor is needed to retrieve older pages. `thread/read` also does not resume or subscribe, but loading full history through `includeTurns` is deprecated for paginated threads. The local CLI reports 0.174.0; this documents the vendor contract rather than a live acceptance test of that version.

Pharos's existing Codex reply-correlation fallback requests only a recent page and does not expose a history cursor. Discovery's source path and native ID alone do not prove which Codex home owns a thread. Do not treat that fallback as complete discovered history or use resume merely to display it.

## Resume ownership recheck — 2026-12-06

The installed CLI reports `codex-cli 0.174.0`. Official Codex main resolved to commit [`4a7cc49a2350e06aed1fcda8125a043bc18ed36b`](https://github.com/openai/codex/tree/4a7cc49a2350e06aed1fcda8125a043bc18ed36b) during this recheck. Its [resume path](https://github.com/openai/codex/blob/4a7cc49a2350e06aed1fcda8125a043bc18ed36b/codex-rs/thread-store/src/local/live_writer.rs) acquires the native writer lock before opening the rollout, and its [writer lock](https://github.com/openai/codex/blob/4a7cc49a2350e06aed1fcda8125a043bc18ed36b/codex-rs/rollout/src/writer_lock.rs) is scoped to Codex home and thread ID. This is a cooperative version-specific contract, not proof that arbitrary older writers cooperate. The development adapter now sends a resume once and rejects a missing or different returned thread ID; source-bound automatic adoption and queue fallback remain unimplemented.

The follow-up development branch adds a dedicated explicit-home source-bound resume primitive. It checks the provider's metadata and reply for the original thread ID, source path and cwd, rejects elevated approval modes, and attempts resume only once on that connection. It is not wired to user sends: cross-path durable receipts, compatible writer-version proof, real isolated provider acceptance and automatic queue selection remain open.

## Native queue reliability — 2026-12-06

Official `rust-v0.174.0` source (`2d42293d1d32079068f1e4ed8aa70fdbf146ec01`) confirms that every enqueue allocates a fresh submission ID, including calls with the same `clientUserMessageId` ([queue store](https://github.com/openai/codex/blob/2d42293d1d32079068f1e4ed8aa70fdbf146ec01/codex-rs/state/src/runtime/queued_items.rs#L79-L105), [service](https://github.com/openai/codex/blob/2d42293d1d32079068f1e4ed8aa70fdbf146ec01/codex-rs/ext/queue/src/service.rs#L275-L292)). That ID correlates messages; it does not make enqueue idempotent. Persist a Pharos request claim before the single RPC, and keep a lost response or crash as unknown without automatic resubmission. An enqueue receipt proves queued, not consumed; absence from queue/list does not prove execution.

Only connect to an already-running daemon in the verified Codex home. `codex app-server proxy` relays WebSocket bytes, requiring HTTP upgrade and masked frames; it is not JSONL. Do not automatically start a daemon, resume a thread, or acquire a second writer to make an external-session send work. A successful queue/list can include persisted unloaded threads, so it alone is insufficient to advertise live delivery. Keep prompts in RPC input, not CLI `--message` arguments.

**Queue alone does not wake anything (2026-12-09).** `codex queue --help` on the installed 0.174 states that after queueing, `--resume` "try to resume the thread on the local daemon or selected --remote server" and that "a failed resume produces a warning and the command still succeeds". So an enqueue is only a durable write: some app-server daemon must own or resume the thread for it to run. Whether a plain `codex` TUI drains the same queue was **not** established — a probe from an SSH session failed before the TUI started (`failed to open daemon operation lock …/app-server-daemon/daemon.lock: Operation not permitted`, and `--no-daemon` failed with the same EPERM), so that experiment needs the user's GUI session.

The Pharos Channel/Thread wake ledger currently uses `SessionService::send_message`; its existing `stored` / `consumed` / `uncertain` records do not establish native queue integration. The native queue request ledger and TUI are under implementation, not released or accepted as a real two-client delivery path. See [the maintained reliability boundary](../../providers/session-access-quirks.md#channel--thread-与-codex-原生队列的可靠性边界). The older recommendations below are constrained by this section; `--resume` is not an automatic fallback for another client's active session.

Researched 2026-11-28, sources:

- Official hooks: https://learn.chatgpt.com/docs/hooks (fetched 2026-11-28)
- Official app-server: https://developers.openai.com/codex/app-server (fetched 2026-11-28)
- Official CLI / developer commands: https://learn.chatgpt.com/docs/developer-commands.md and https://developers.openai.com/codex/cli/reference (fetched 2026-11-28)
- Official subagents: https://learn.chatgpt.com/docs/agent-configuration/subagents (fetched 2026-11-28)
- openai/codex GitHub (main, fetched 2026-11-28): `codex-rs/hooks/src/schema.rs`; `codex-rs/app-server-protocol/src/protocol/v2/thread.rs`; `codex-rs/tui/src/token_usage.rs`; PRs #22782, #22873, #22882, #38456, #39092
- Local CLI, read-only, on the local MacBook Pro: `codex-cli 0.172.0` (`codex --help`, `queue`/`resume`/`exec resume`/`app-server`/`app`/`features list`; hook-file presence only; no config writes, no rollout body reads, no secrets printed)
- Existing Pharos docs/adapters (read first, not re-derived): `docs/adr/0016-agent-status-via-hooks.md`, `docs/adr/0016-vendor-hook-status-mapping.md`, `docs/operations/agent-status-hooks.md`, `docs/examples/hooks/codex.status.hooks.json` (path: `examples/hooks/codex.status.hooks.json`), `docs/cli-daemon.md`, `docs/handoff.md`, `rust/crates/adapter-codex`, `rust/crates/pharos-cli/src/hook.rs`, `rust/crates/pharos-cli/src/session_commands.rs`

This note records how Pharos (cloud Server + local Node + web) should integrate **OpenAI Codex** across CLI, app-server, and the desktop app. It does not change vendor configs and is not a commit.

## Skill discovery paths (checked 2026-12-04)

The current [OpenAI skill documentation](https://learn.chatgpt.com/docs/build-skills) lists `$HOME/.agents/skills` for user skills, repository `.agents/skills` directories, and admin and system sources; it supports symlinked skill directories. An older [OpenAI changelog](https://learn.chatgpt.com/docs/changelog) listed `~/.codex/skills`. The older reference alone does not establish that the current host discovers that path. Pharos checks the `pharos/SKILL.md` file at the current user location and at the legacy `$CODEX_HOME/skills` location separately, reporting file presence only; repository, admin, system, and plugin sources remain unobserved. Presence does not prove that the host loaded or can invoke a skill.

## Summary

| Area | Codex surface (verified 2026-11-28) | Already in Pharos | Gap / recommendation | Effort |
| --- | --- | --- | --- | --- |
| 1. Status hooks | Command hooks on stdin JSON (`session_id`, `hook_event_name`, …). Events map cleanly to the five ADR-0016 states. | Step 1 done: wrapper, stdin parse, event map, example `~/.codex/hooks.json` template. Live E2E has seen all five states. | Install **user-global** hooks once; user must **trust** them in `/hooks`. Do not enable project hooks by default. Do not map `SubagentStart`/`Stop` onto the parent. | S (install + trust UX) |
| 2. Session / thread IDs | CLI session id, app-server `thread.id`, and rollout id share one UUID space. `thread.sessionId` is the live tree root (forks keep the root). Resume/attach via `codex resume`, `codex exec resume`, or `thread/resume`. | Adapter stores `session_id ↔ vendor thread.id`, resumes with `thread/resume`, starts turns with `turn/start`. Node translates `(vendor, vendorSessionId)` → `pharos_session_id`. | Always persist **both** `thread.id` and `thread.sessionId`. Bind hook `session_id` (parent id, even on subagent hooks) to that table; drop unbound updates. | S (already mostly done) |
| 3. Context % | Live: `thread/tokenUsage/updated`. Disk: rollout `event_msg` / `token_count` with `last_token_usage` + `model_context_window`. | Adapter already ingests the notification into `ContextUsageSection`. | **Bug:** ingest uses `total.totalTokens` (lifetime sum). Use **`last.totalTokens / modelContextWindow`**. If the window is missing, show “unknown”. Do not treat account `usedPercent` as context fill. | S |
| 4. Push into a running session | Idle/owned: `turn/start`. Active owned: `turn/steer`. Foreign live session: existing same-home daemon + `thread/queue/add`, subject to the 0.174 reliability boundary above. `thread/inject_items` does **not** start a user turn. | Adapter `send_prompt`: Queue waits until idle then `turn/start`; Steer uses `turn/steer` when a turn is active. | External native queue remains separate from the adapter's Queue mode and the Channel/Thread ledger. No automatic daemon start/resume or unknown-result retry. | M |
| 5. Sub-agents | Yes. `spawn_agent` (also matches hook tool name `Agent`) creates a **child thread**. Hooks: `SubagentStart` / `SubagentStop`. `agent_id` = child thread id; hook `session_id` stays the **parent**. Built-ins: `default`, `worker`, `explorer`. Custom agents in `~/.codex/agents/` or `.codex/agents/`. | Status CLI correctly **skips** `SubagentStart`/`Stop` so they do not rewrite the parent. Surface ingest already maps `subAgentActivity` / `spawnAgent` under the parent (`parent_id`, `child_session_id`). | Wire child threads as nested tasks: status/context/transcript keyed by `agent_id`. Optional later: hook those two events to upsert child status, not parent status. Do not auto-approve child tool calls. | M |
| 6. Limits / path | Hook **trust** blocks zero-touch. `features.hooks` is stable and on by default. Desktop and CLI share app-server + the same hook sources. Approvals and sandbox are inherited; they must not be bypassed. | ADR-0016: status is display-only. Fail-open hook wrapper. Example hooks are not installed in the repo project file (currently empty `{"hooks":{}}`). Local CLI was **0.172.0** at the original 2026-11-28 check; the 2026-12-06 recheck is 0.174.0. Adapter comments still say 0.167. | Recommended path below. Never use `--dangerously-bypass-hook-trust` outside isolated fixtures. Never let status hooks approve tools. | — |

**Recommended path:** keep command hooks as the zero-setup *sensor* for status (global `~/.codex/hooks.json`, one `/hooks` trust). Use **app-server** as the control and context plane for sessions the Node owns (`thread/resume`, `turn/start`, `turn/steer`, `thread/tokenUsage/updated`, subagent items). For a session the user already has open in the CLI/desktop daemon, *queue* with `thread/queue/add` / `codex queue` instead of starting a second writer. Fix context % to `last / window`. Nest subagents under the parent; do not treat them as a new Channel session unless the user opens that child thread.

---

## 1. Session status hooks

### Events and mapping (already in ADR-0016)

Official lifecycle (https://learn.chatgpt.com/docs/hooks):

| When | Events |
| --- | --- |
| During a turn | `PreToolUse`, `PermissionRequest`, `PostToolUse`, `PreCompact`, `PostCompact`, `UserPromptSubmit`, `SubagentStop`, `Stop` |
| Each model request attempt | `PreModelRequest`, `PostModelRequest` |
| User interrupts the main thread | `Interrupt` (does not run for subagents) |
| Session or subagent starts | `SessionStart`, `SubagentStart` |
| Main thread ends | `SessionEnd` (does not run for subagents) |

There is **no** Claude-style `Notification` event on Codex (**Unsupported**, already recorded in ADR-0016).

Pharos Step 1 map (verified in ADR-0016 + `session_commands.rs` + live E2E on 2026-11-28):

| Event | → ADR-0016 state | Notes |
| --- | --- | --- |
| `SessionStart` | `idle` | Matcher on `source`: `startup`, `resume`, `clear`, `compact`, `fork` |
| `UserPromptSubmit` | `working` | Matcher is ignored |
| `PreToolUse` / `PostToolUse` | `working` | Tool name; `AskUserQuestion` historically → `waiting_human`. Prefer `PermissionRequest` for approvals |
| `PermissionRequest` | `waiting_human` | Tool name (`Bash`, `apply_patch`, MCP, `*`) |
| `Stop` | `idle` | Turn finished, **not** process exit |
| `SessionEnd` | `offline` | `reason` is currently always `other`. Always synchronous, even if `async` is set. Default timeout 1s, max 3s |
| `Interrupt` | `unknown` | Conservative; matcher ignored |
| `SubagentStart` / `SubagentStop` | **skip** | Must not rewrite the parent session. Pharos already returns `{"skipped": true, "reason": "subagent"}` |
| `PreModelRequest` / `PostModelRequest` / compact hooks | omit in Step 1 | Would be `working` if used |

`Stop` hook `decision: "block"` means “continue the turn with `reason` as a new user prompt”. Status hooks must be fail-open and must **not** return blocking decisions.

### Stdin fields (official common input)

Every command hook receives one JSON object on stdin (official table, 2026-11-28):

| Field | Type | Meaning |
| --- | --- | --- |
| `session_id` | string | Current Codex session id. **Subagent hooks use the parent session id.** |
| `transcript_path` | string or null | Path to the (parent) session transcript, if any |
| `cwd` | string | Working directory |
| `hook_event_name` | string | Event name (`SessionStart`, `Stop`, …) |
| `model` | string | Active model slug (Codex-specific) |

Turn-scoped events also include `turn_id`. Extra fields by event (not exhaustive):

- `SessionStart`: `source`, `permission_mode`
- `SessionEnd`: `reason`
- `PermissionRequest` / `PreToolUse` / `PostToolUse`: `tool_name`, `tool_use_id`, `tool_input`
- `SubagentStart` / `SubagentStop`: `agent_id` (child thread id), `agent_type`. `SubagentStop` also has `agent_transcript_path`, `last_assistant_message`, `stop_hook_active`
- Hooks that fire *inside* a thread-spawned subagent also get optional top-level `agent_id` / `agent_type` (PR #22882). Root hooks omit them.

Pharos CLI already reads `session_id` + `hook_event_name` (+ `tool_name`) and does not invent a Pharos session id. Node looks up the binding table and drops unbound sessions.

### Hook trust

This is the main obstacle to true zero-touch.

- Non-managed hooks (user and project) **must be reviewed and trusted** before they run. Trust is recorded against the hook definition’s **hash**; any edit goes back to “needs review” and is skipped.
- In the CLI, `/hooks` inspects sources, trusts, or disables individual non-managed hooks. Startup prints a warning if review is pending.
- Managed hooks (system, MDM, `requirements.toml`) are trusted by policy and cannot be disabled in the user hook browser.
- `--dangerously-bypass-hook-trust` runs enabled hooks without persisted trust **for that invocation only**. Official docs and local `--help` mark it dangerous. Pharos already uses it only in isolated E2E scratch fixtures (`docs/operations/agent-status-hooks.md`). Do not use it on the user’s real Codex home.

### Global vs project config

Lookup order (official):

| Scope | `hooks.json` location |
| --- | --- |
| System (macOS/Linux) | `/etc/codex/hooks.json` |
| User | `$CODEX_HOME/hooks.json` (default `~/.codex/hooks.json`) |
| Trusted project | `.codex/hooks.json` (from project root down to cwd; only **trusted** project layers) |

The same events can also be declared inline under `[hooks]` in the sibling `config.toml`. Prefer one format per layer; both in one layer warns and loads twice. Matching hooks from multiple files all run; duplicate commands can run twice.

Other relevant flags:

- Hooks are enabled by default. `[features] hooks = false` disables them (`codex_hooks` is a deprecated alias). On this Pro, `codex features list` shows `hooks` as **stable / true**.
- User and system hooks can still load in untrusted projects; project hooks cannot.
- Commands run with the session `cwd`. Default timeout is 600s except `SessionEnd`/`Interrupt` (1s, max 3s). Status hooks should set `"async": true` and a short `timeout` (Pharos examples use 3s) plus `|| true`.
- Legacy `notify` in user `config.toml` still exists (turn-complete JSON as last argv). It is independent of lifecycle hooks and is **not** the Step 1 path. A project-local `notify` is ignored.

Observed on this machine (presence only, no config values dumped): `~/.codex/hooks.json` is **absent**. The Pharos repo project file `~/personal/pharos/.codex/hooks.json` exists and is empty (`{"hooks":{}}`), matching ADR-0016. User `config.toml` mentions `notify` and `[agents]` (values not recorded here).

### Zero-touch install

Closest practical path:

1. Merge `examples/hooks/codex.status.hooks.json` into **`~/.codex/hooks.json`** (user-global), not into the repo project file.
2. Command remains `pharos hook -- session status --owner-token-file /private/path/owner-token` with stdin forwarded. No hardcoded session id.
3. User (or a one-time guided `/hooks` step) **trusts** that exact command hash.
4. Restart or start a new Codex session so hooks reload.
5. Node maps hook `session_id` → `pharos_session_id`. Unbound sessions stay silent.

It is not fully zero-touch: hook trust is a human gate, and the owner-token file path still has to exist. That is acceptable. Do **not** commit project-local hook enablement unless intentionally dogfooding, and do not bypass trust on the real home.

`spawn_agent` is visible to `PreToolUse` as tool name `Agent` as well as `spawn_agent`. Status templates should not hook `PreToolUse` just to watch spawns; use `SubagentStart` later for child bookkeeping, and keep Step 1 on the events in the example file.

---

## 2. Session / thread id discovery, resume, attach, queue, app-server

### ID space

- CLI help (0.172.0): session id is a **UUID or exact session name**; UUIDs win if the string parses.
- App-server `thread/start` / `thread/resume` return a `thread` object with `id` and `sessionId`. Official docs: **`thread.sessionId` is the current live session tree root**. A root thread uses its own id as `sessionId`; a **fork** keeps the root’s session id. Clients must read `sessionId`, not derive it from `thread.id`.
- Rollout files live under `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-<timestamp>-<thread_id>.jsonl` (optional extra rollout id after a revert). Filenames observed on this machine match `rollout-<ISO-local>-<uuid>.jsonl`. Archived threads move to `$CODEX_HOME/archived_sessions/`. This research did not read rollout bodies.
- Hook `session_id` is this same session/thread id for the root, and the **parent** id for subagent hooks. Child id is `agent_id`.
- Official examples sometimes show `thr_123`; live Pharos fixtures and local rollouts use UUID-shaped ids. Treat the value as an opaque string.

Pharos Node should keep mapping `(vendor=codex, vendorSessionId=hook session_id or thread.id)` → `pharos_session_id`, and also store `thread.sessionId` when forked children appear.

### Resume / attach

| Surface | How |
| --- | --- |
| Interactive CLI | `codex resume [SESSION_ID] [PROMPT]`; `--last` (cwd-scoped unless `--all`); `--include-non-interactive`; `--remote ws://…\|wss://…\|unix://[PATH]` attaches the TUI to an app-server |
| Non-interactive | `codex exec resume [SESSION_ID] [PROMPT]` / `--last` / `--all` |
| App-server | `thread/resume` with `threadId`; `excludeTurns: true` returns metadata + live state, history via `thread/turns/list` and `thread/items/list`. `thread/read` does **not** load or subscribe. `thread/fork` mints a new thread id. `thread/loaded/list` lists in-memory threads; `thread/unsubscribe` can later emit `thread/closed`. |
| Desktop | `codex app [PATH]` launches the desktop app. CLI `/app` continues the chat there. Desktop, IDE, and TUI are app-server clients over the same persisted threads. |
| Daemon | `codex app-server daemon` / default shared background server (`daemon_auto_start` is stable/true here). `--no-daemon` runs a private server. |

Pharos `CodexSessionAdapter` implements `thread/start` and `thread/resume`; the 2026-12-06 development change does not replay a resume after transport failure and requires the returned thread ID to match. Source-bound automatic adoption is not implemented. This only prevents replay inside one adapter call; ordinary errors still release the caller gate, and a later independent revive or process restart can retry. A durable unknown-outcome fence and explicit reconciliation are still required before automatic adoption. Adapter comments still say “App Server 0.167”; local CLI reports **0.174.0** on 2026-12-06. `thread/read {includeTurns:true}` historically needed a `thread/turns/list` fallback (`thread_turns.rs`); keep that hardening.

### Queue and app-server protocol (push-related IDs)

App-server is JSON-RPC 2.0 with the `"jsonrpc":"2.0"` member omitted. Transports: stdio JSONL (default), experimental WebSocket (`ws://IP:PORT`), Unix socket. Remote WebSocket must use `--ws-auth` plus a token file or signed bearer; do not expose an unauthenticated listener.

Relevant methods:

- `thread/start`, `thread/resume`, `thread/fork`, `thread/read`, `thread/list` (optional experimental `parentThreadId` / `ancestorThreadId` for spawned descendants)
- `turn/start`, `turn/steer`, `turn/interrupt`
- `thread/queue/add` / `list` / `update` / `delete` / `reorder` / `start` — `QueuedSubmission` is marked experimental in the protocol crate; CLI `codex queue` is the supported wrapper (PR #39092)
- `thread/inject_items` — append raw Responses items **without** starting a user turn
- Notifications: `thread/started`, `thread/status/changed` (`idle` vs `active` + `activeFlags` such as `waitingOnApproval`), `thread/tokenUsage/updated`, `thread/queue/changed`, item lifecycle including `subAgentActivity` and `collabToolCall`/`collabAgentToolCall`

CLI queue (0.172.0 + official developer-commands):

```text
codex queue --thread <SESSION_ID> --message "Run the remaining checks"
```

`--thread` is a UUID or exact name. Text only, no images. Queued messages use the session’s model. `--resume` also tries to resume the thread on the local daemon or `--remote` server; a failed resume warns but the command still exits successfully.

---

## 3. Context window usage

### Live notification (preferred)

App-server emits `thread/tokenUsage/updated` with `{ threadId, turnId, tokenUsage }`. The captured Pharos fixture (`frame-token-usage-updated.json`) shows:

```json
"tokenUsage": {
  "total": { "totalTokens": 14978, "inputTokens": 14904, "cachedInputTokens": 12288, "outputTokens": 74, "reasoningOutputTokens": 0, "cacheWriteInputTokens": 0 },
  "last":  { "totalTokens": 14978, "...": "same shape as total" },
  "modelContextWindow": 475000
}
```

Official TUI code (`codex-rs/tui/src/token_usage.rs`):

- `last_token_usage.total_tokens` = **latest active context size**
- `total_token_usage.total_tokens` = **accumulated session total** (can exceed the window)
- `model_context_window` = model limit

**Pharos display percent should be:**

```text
context_used_pct = 100 * last.totalTokens / modelContextWindow
```

If `modelContextWindow` is missing or zero, show **unknown**, do not guess.

Note: the official TUI “percent remaining” also subtracts a 12 000-token baseline from both the window and usage. Pharos should show the raw fill ratio (closer to what users mean by “62% / 200k”) and, if matching Codex’s footer exactly, document the 12k reserve separately. Do **not** use account rate-limit `usedPercent` (primary/secondary windows on `account/rateLimits/*`) as context fill; that is quota, not the session window.

### Rollout fallback

When the Node is not subscribed to app-server, it can parse the current rollout JSONL (path from hook `transcript_path`, or `$CODEX_HOME/sessions/…/rollout-*-<thread_id>.jsonl`). Usage is persisted as an `event_msg` whose payload is a `token_count` / `TokenCountEvent` with `info.total_token_usage`, `info.last_token_usage`, and `info.model_context_window` (see app-server test helper `create_fake_rollout_with_token_usage`). Paginated history may also store `token_usage_record`. Readers should take the **latest** record and apply the same `last / window` formula. Resume already replays the latest persisted usage to app-server clients. Do not ship rollout *contents* off-machine; only the normalized percentage and window size belong on the Server status payload.

### Pharos today

`CodexSurfaceAccumulator::ingest_token_usage` already maps `modelContextWindow` → `context_window` and token breakdowns, but it sets `used_tokens` from **`total.totalTokens`**. After several turns that overstates fill and can exceed 100%. Fix: prefer `last.totalTokens`, fall back to `total` only when `last` is absent. Then have Node include `{ used, window, pct }` next to ADR-0016 status for the session page and Agent avatar detail.

`/status` in the CLI already shows current token usage; that is the UX to mimic (a ring or bar that changes color near full), not the account `/usage` screens.

---

## 4. Pushing messages into a running session

Pick the path from who already owns the live thread:

| Situation | Do this | Do not do this |
| --- | --- | --- |
| Thread is idle and Pharos already has an app-server subscription (Node-owned session) | `turn/start` with `{ threadId, input: [{ "type": "text", "text": "…" }] }` | — |
| Thread has an in-flight turn that Pharos started | `turn/steer` with `expectedTurnId` + input. Official: no new `turn/started`. Adapter already implements this as `PromptMode::Steer`. | A second `turn/start` (adapter comments: known race, empty rollout / immediate failed turn). Adapter Queue mode waits up to 45s for idle first. |
| User has the session open in TUI, desktop, or the shared daemon, and Pharos is not the sole client | Verify the existing same-home daemon, native identity and loaded thread, then `thread/queue/add` (`threadId`, `input`, `clientUserMessageId`) with a durable one-submit claim. Unsupported or unavailable stays read-only. | `thread/start`, blind `turn/start`, automatic daemon start/resume, or retrying enqueue after a lost response. |
| Need to plant hidden model context, not a user message | `thread/inject_items` | Using inject as a “send to chat” API — it does not start a turn |
| Session only exists as a rollout on disk | Explicit adoption/resume after source/native identity and sole-writer eligibility are established; use original identity and CWD. This is separate from queue delivery. | Assuming hook `session_id` alone proves a live or unowned thread; silently resuming to read history or enable queue. |

`codex debug app-server send-message-v2` exists for development; product code should use the documented RPCs or `codex queue`.

Delivery replies: the adapter already inspects `thread/read` / `thread/turns/list` and posts only `phase == "final_answer"` agent messages (`reply.rs`). Keep that, or commentary leaks into Channel chat.

Approvals stay on the human path (`thread/status/changed` with `waitingOnApproval`, `PermissionRequest` hooks). Pushing a message must not auto-approve tools.

---

## 5. Sub-agents

### Does Codex spawn them?

Yes. Official subagent docs (https://learn.chatgpt.com/docs/agent-configuration/subagents): current local Codex releases spawn when the user (or `AGENTS.md` / a skill) asks to delegate, e.g. “spawn two agents”. Ultra in ChatGPT Work may also delegate proactively; local Codex does not, unless instructed.

Each subagent works in its **own agent thread**. The main thread folds summaries back. This exists in the ChatGPT desktop app, Codex CLI, and the IDE extension. `/subagents` in the CLI switches the active thread. Desktop/IDE show a background-agent panel (status, stop all, open one thread).

Built-in agent types: `default`, `worker`, `explorer`. Custom agents are TOML files under `~/.codex/agents/` or `.codex/agents/` (`name`, `description`, `developer_instructions` required; optional model / effort / skill disables). `[agents]` in config:

| Key | Role |
| --- | --- |
| `agents.enabled` | Default true; false removes multi-agent tools |
| `agents.max_concurrent_threads_per_session` | Cap on spawned threads, excluding the primary (`max_threads` is a legacy alias) |
| `agents.default_subagent_model` / `default_subagent_reasoning_effort` | Defaults unless the spawn request overrides |
| `agents.interrupt_message` | Default true; leave a model-visible note when a child turn is interrupted |

On this Pro, `features.hooks` is on; `multi_agent` is deprecated/true; `multi_agent_v2` is stable but currently **false**. Do not flip feature flags as part of this research.

Tooling: `spawn_agent` (hook matcher also `Agent`). App-server items: `subAgentActivity` (`agentThreadId`, `agentPath` / kind), and `collabAgentToolCall` / `collabToolCall` with `tool: "spawnAgent"`, `senderThreadId`, `receiverThreadIds`, per-child `status` / `message`. `thread/list` can filter `parentThreadId` or experimental `ancestorThreadId`. Archive/delete of a parent attempts to include spawned descendants.

**Internal/system** subagents (Review, Compact, MemoryConsolidation, Other) do **not** run `SessionStart`/`Stop` or `SubagentStart`/`SubagentStop`. Only thread-spawned agents do.

### IDs, status, context, transcripts

| Item | Where to get it |
| --- | --- |
| Parent id | Hook `session_id`; app-server `threadId` / `senderThreadId` |
| Child thread id | Hook `agent_id`; item `agentThreadId` / `receiverThreadIds` / `newThreadId` |
| Role / type | Hook `agent_type`; item `agentPath` (e.g. `reviewer`) |
| Child transcript | `SubagentStop.agent_transcript_path` (parent path stays in `transcript_path`) |
| Child status | `subAgentActivity.kind`, `agentsStates[].status`, or subscribe/resume the child thread (`thread/status/changed`) |
| Child context % | Same token-usage notification/rollout on the **child** `threadId`, not the parent’s cumulative total |
| Nesting | Always under the parent Pharos session / Channel agent. Opening the child in the right-hand session detail can use `agent_id` as `vendorSessionId` if the user drills in |

Subagents inherit the parent’s sandbox, approval policy, provider, and MCP servers. A custom agent file cannot override those. Approvals can surface from a background child while the user is on the main thread; the CLI overlay labels the source thread (`o` opens it). In non-interactive flows, an approval that cannot be shown fails back to the parent. Pharos must not bypass this.

### Hooks for sub-agents, and control

- `SubagentStart`: matcher on `agent_type`; can add developer context (`additionalContext` or plain stdout). `continue: false` does **not** prevent the child from starting.
- `SubagentStop`: matcher on `agent_type`; same continue/block semantics as `Stop`, scoped to the child.
- `Interrupt` and `SessionEnd` never run for subagents.
- Tool hooks inside a child include `agent_id` / `agent_type`.

Pharos today: parent status correctly ignores `SubagentStart`/`Stop`. Surface ingest already upserts a `SubagentTask` with `parent_id` and `child_session_id`. Next step is product wiring (web nest + optional child status from those hooks or from `subAgentActivity`), plus child context %.

Control from Pharos, if ever needed and only with the same approval rules: `turn/steer` / `turn/interrupt` on the child `threadId`; or ask the parent to stop/close children. `thread/delete` on the parent also deletes descendants — treat as destructive.

---

## 6. Limits, risks, recommended path, effort

### Limits and risks

- **Hook trust** is a hard gate for user and project hooks. Hash changes re-trigger review. This is why “install once, no per-session setup” still needs one human trust (or a managed/system hook, which is an admin path, not the default user path).
- **Display-only status.** `PreToolUse` / `PermissionRequest` hooks can deny or auto-allow tools. Pharos status commands must stay fail-open, silent, and decision-free. Never use hook output to approve.
- **Two writers.** A second `turn/start` against a live TUI/desktop session is unsafe. Queue or steer instead.
- **`thread/queue/*` is experimental** in the protocol crate; prefer it through `codex queue` or behind a capability check. `codex queue --resume` succeeds even when resume fails.
- **ID confusion.** Forks: `thread.id ≠ thread.sessionId`. Subagent hooks: `session_id` is the parent, `agent_id` is the child. Mapping the child id onto the parent binding would drop or mis-route updates.
- **Context math.** Using `total.totalTokens` overstates fill. Account rate-limit percents are not context fill. Missing `modelContextWindow` → unknown.
- **Version drift.** Adapter and fixtures are labeled 0.167; this machine reported 0.172.0 on 2026-11-28 and 0.174.0 on 2026-12-06. Re-probe `thread/read` includeTurns and queue APIs for the installed version before relying on new fields. Official hook schemas on `main` may be ahead of the installed release; the hooks doc is the release reference.
- **SessionEnd** is short and synchronous; keep the hook body tiny.
- **WebSocket app-server** is experimental; unauthenticated non-loopback listeners are a security issue. Prefer stdio to a Node-spawned or local daemon, or Unix + auth.
- **Token cost.** Each subagent has its own model/tool loop; workflows cost more than a single agent. Show that honestly in the UI.
- **Do not** scrape user rollout transcripts into the Server. Persist only ids, status, and normalized usage.
- **Project hook file** in this repo is empty on purpose. Leave it empty.

### Recommended path (priority)

1. **Status (now):** keep the existing `pharos hook -- session status` path. Install the checked-in Codex example into `~/.codex/hooks.json` when the user is ready, then complete one `/hooks` trust. Extend the template later with `SubagentStart`/`SubagentStop` only as child sensors (still skipped for parent state).
2. **Context % (now, small fix):** change ingest to `last.totalTokens / modelContextWindow`; attach the ratio to the status payload; render a Claude-like ring on the session / Agent detail pane. Fallback: latest rollout `token_count` when no live subscription exists.
3. **Push (next):** keep `turn/start` + `turn/steer` for Node-owned app-server sessions. Add an existing-daemon-only `thread/queue/add` path with durable one-submit claims, honest queued/unknown states and no automatic retry. Channel/Thread routing and consumption correlation require their own acceptance; native queue support in a Session input box does not close that work.
4. **Sub-agents (next):** nest `SubagentTask` in the web session detail (id, type, status, transcript link, own context %). Optional hook-driven upsert keyed by `agent_id`. Do not auto-create Channel-level agents for every spawn.
5. **Desktop:** treat it as another app-server client on the same threads and hook sources, not a third integration. Prefer daemon attach over driving the GUI.

### Effort

| Work item | Size | Notes |
| --- | --- | --- |
| Global hook install + documented `/hooks` trust | S | Mostly operational; code already exists |
| Context % fix + status payload + UI ring | S | One ingest bugfix plus API/UI |
| Existing daemon + `thread/queue/add` for foreign sessions | M | 0.174 source rechecked; durable receipt, live identity/capability probe and real two-client acceptance needed; no second writer or automatic resend |
| Subagent nesting in session detail | M | Ingest already has the fields; web + Node binding work |
| Managed/system hook zero-trust-friction path | L / later | Admin-only; not needed for personal Node |

---

## What this note does not redo

Already settled in-repo (see ADR-0016 companion, operations hook doc, hook wrapper, Codex adapter): fail-open `pharos hook --`, stdin field names, Step 1 event map, empty project `hooks.json`, Node id translation, app-server start/resume/steer/delivery, surface ingest of token usage and subagent items, and the rule that status never grants authorization. This file adds official 0.172-era hook trust, `session_id` vs `agent_id`, `thread.sessionId` vs `thread.id`, queue/inject semantics, the **last vs total** context formula, and a concrete sub-agent nesting plan.

## Machine quota wiring check — 2026-11-30

Pharos projects account quota windows separately from Session token totals. The pinned Magpie helper is installed beside the Node executable and uses the Node's private data root. If Magpie cannot resolve the native sign-in, the helper starts Codex app-server over stdio, checks `account/read` without requesting a token refresh, and projects the windows present in `account/rateLimits/read`. Codex manages its own credentials. The helper keeps only normalized quota observations and never records the account response or requests a sign-in. [App-server reference](https://developers.openai.com/codex/app-server/). [Protocol source](https://github.com/openai/codex/blob/main/codex-rs/app-server-protocol/src/protocol/v2/account.rs).

The fallback now reads account metadata on both sides of the quota request and discards the result when the account changes during sampling. It projects the multi-bucket view when available, falling back to the single-bucket view on older responses. It keeps account identity fields inside the helper. [Account and rate limit protocol](https://learn.chatgpt.com/docs/app-server#6-rate-limits-chatgpt). [Protocol source](https://github.com/openai/codex/blob/main/codex-rs/app-server-protocol/src/protocol/v2/account.rs).

## Authentication diagnosis — 2026-12-01

The current [authentication](https://developers.openai.com/codex/auth/) and [app-server](https://developers.openai.com/codex/app-server/) references were rechecked. A successful owner API call or a local `codex login status` does not prove that the app-server process used by a Node turn has usable authentication. During a real Node probe the vendor returned an OpenAI Responses 401 for a missing authentication header, although the user's default Codex login reported ChatGPT. The direct app-server probe using the user home completed a turn, while Node used a separate home. Node app-server stderr reported the machine policy forces Keyring credential storage, so copying `auth.json` into a separate home did not establish the matching keyring identity. Node now defaults to the native user home. An explicitly configured `PHAROS_CODEX_HOME` remains a separate identity and must already have its own credentials; Pharos does not copy or fall back. Existing sessions in the former Node home remain in that source and require explicit source-aware recovery. Before a default-home resume, Pharos checks the former home's session and archive rollout filenames and refuses matching IDs, including collisions, or unreadable source directories. This cannot identify an old session if its source files have been moved or deleted; durable source identity remains necessary. Verify the changed Node with a completed real turn before declaring authentication healthy.
