---
summary: OpenCode serve exposes session events and context usage, and the OpenCode Go model catalog provides context limits for Super Agent.
---

# OpenCode vendor integration

Researched 2026-11-28, sources: Pharos `docs/adr/0016-vendor-hook-status-mapping.md`, `docs/adr/0016-agent-status-via-hooks.md`, `docs/adr/0015-chat-wake-via-node.md`, `docs/2026-11-16_http-agent-server-design.md`, `docs/providers/SURFACE-CAPABILITIES.md`, `docs/handoff.md`; Pharos adapters `rust/crates/pharos-adapter-opencode/src/opencode_http_adapter.rs` and `opencode_adapter.rs` (source relocation 2026-12-07; vendor behavior unchanged); official docs https://opencode.ai/docs/api, https://opencode.ai/docs/agents/, https://opencode.ai/docs/build/plugins/, https://opencode.ai/docs/build/plugins/server/, https://opencode.ai/docs/build/plugins/migrate-v1/, https://opencode.ai/docs/cli/commands/, https://opencode.ai/docs/cli/web/, https://opencode.ai/docs/compaction/, https://opencode.ai/docs/build/client; GitHub `anomalyco/opencode` (formerly `sst/opencode`) including `packages/schema/src/token-usage.ts`, desktop context-metrics formula, issue #55358, and historical `packages/opencode/src/tool/task.ts`; local read-only CLI `/Applications/OpenCode.app/Contents/Resources/opencode-cli` v2.2.6 (`--help` only; serve/service/API not started); local research clone `internal/research/opencode` @ `0ac0d7e` (package version 2.3.0, snapshot 2026-11-16).

Evidence classes follow ADR-0016: **Verified** means confirmed in current vendor docs, upstream source, or existing Pharos code/probes; **Unverified** means plausible but not live-probed in this research (no server was started). This note does not replace the 2026-11-16 HTTP-server design; it records how to layer status, context %, and sub-agents on that path.

This machine's login `PATH` does not contain an `opencode` binary. The Desktop app CLI is present at `/Applications/OpenCode.app/Contents/Resources/opencode-cli` (CFBundleShortVersionString 2.2.6, observed 2026-11-28). Pharos already resolves that path (then `PHAROS_OPENCODE_BIN`, then PATH / Homebrew). Global config is `~/.config/opencode` (no `opencode.json`, no `plugins/` directory today). Session data lives under `~/.local/share/opencode`. The user's background-service password file was not read.

2026-12-07 correction: v1 abort and v2 interrupt are Session-scoped and accept no expected-turn fence in the [official API](https://opencode.ai/docs/build/api#session). The adapter therefore does not advertise exact `turn.interrupt` or correlated interruption. Session-level stopping and SSE outcome observation remain distinct; an acknowledgement does not prove which turn was stopped. Offline regression covers both HTTP versions; no fresh live interruption was run for this correction.

## Summary

| Topic | What OpenCode provides | Pharos mapping | Status of wiring | Effort |
| --- | --- | --- | --- | --- |
| Status | No shell `hooks.json`. V2 server events + HTTP: `session.execution.{started,succeeded,failed,interrupted}`, `permission.asked` / forms, `GET /api/session/active`. Plugin `ctx.event.subscribe()`. `session.idle` / `session.status` are in the schema but were **not emitted** on 2.0.28 (issue #55358; fix PRs existed, **Unverified** on 2.2.6). | `working` ← execution started / present in `/active` / `busy`; `waiting_human` ← pending permission or form; `idle` ← execution settled or absent from `/active`; `offline` ← serve process or SSE dead; `unknown` ← ADR-0016 expiry (~2 min). Display only; no auth change. | HTTP adapter already consumes the execution/permission/form events for turn completion. ADR-0016 Channel status feed **not wired**. | S (1–2 days) on Pharos-owned serve |
| Session id / resume / serve | Ids look like `ses_…`. `POST /api/session` creates; `GET /api/session/{id}` resumes; CLI `--session` / `--continue`. Pharos owns `opencode serve --hostname 127.0.0.1 --port {port}` with HTTP Basic (`opencode` + `OPENCODE_PASSWORD`). V2 list filter `parentID`. | Node maps `(opencode, vendorSessionId)` → `pharos_session_id`. Drop unbound updates. Resume already implemented (`supports_resume = true`) and checks workspace match. | **Verified** in Pharos HTTP adapter and 2026-11-16 probes (1.14.19 and 2.2.4). ACP kept only as a fallback. | Done for owned serve; S to expose ids in the Channel/session UI |
| Context % | Assistant message `tokens`: `{input,output,reasoning,cache.{read,write}}`. Official desktop % = last assistant `TokenUsage.total` / `model.limit.context`. Event `session.usage.updated`. `GET /api/session/{id}/context` returns post-compaction messages. `GET /api/model` has limits. Session-level `tokens` is **cumulative** and does **not** drop after `/compact`. | Report `%` of the **current window**, not lifetime tokens. If limit missing → `unknown`. Refresh on `session.usage.updated` or after `session.execution.*`. Children have their own window. | **Not implemented.** Formula Verified in upstream UI source; live payload on 2.2.6 **Unverified**. | M (2–4 days) including a live probe |
| Push into a running session | `POST /api/session/{id}/prompt` queues a user message and returns immediately (body `{"parts":[{"type":"text","text":…}]}` on V2). Wait on `session.execution.*` or experimental `POST /api/experimental/session/{id}/wait`. `POST …/interrupt`. CLI `opencode run --session ses_…`. | Already the "send to an Agent" path on the Node-owned server. Steer is explicitly rejected (`unsupportedOperation`) until verified. Adapter also refuses a second prompt while a turn is active. | **Verified** for queue/follow-up on Pharos-owned 1.x and 2.x. Steer / busy-409 **Unverified**. | S to keep; M if steer/queue-while-busy is required |
| Sub-agents | Built-ins: `general`, `explore` (`mode: subagent`). Custom agents in `~/.config/opencode/agents/` or `.opencode/agents/`. V2 tool name is `subagent` (V1 was `task` + `subagent_type` / `task_id`). Child session created with `parentID`, fresh context, background execution; parent gets a report when the child goes idle. `GET /api/session?parentID={id}` lists children. Same status / messages / context / prompt / interrupt / permission APIs apply to the child id. `DELETE` of a parent deletes children. `general` cannot launch further sub-agents. | Nest children under the parent vendor session in the session detail / right rail. Do **not** auto-bind a child as its own Channel Agent. Reuse the same status and context % pipeline keyed by child id. HITL on the child must not be bypassed. | Child HTTP APIs **Verified** in current docs. Adapter does not yet list or display children. Live tool-name/`metadata.sessionID` **Unverified** on 2.2.6. | M–L (3–7 days) with UI nesting |
| Zero-touch install | Global plugin: `opencode plugin add <pkg>` or `~/.config/opencode/plugins/` or `plugins` in global `opencode.json(c)`. Auto-load, no per-session setup; session id arrives on each event. Pharos-owned `serve` needs **no** plugin: Node already has the SSE stream. | Prefer owned-serve SSE. Use a **one-time global** plugin only if product must observe user-launched TUI/Desktop sessions. Never per-repo `.opencode/plugins/` for zero-touch. Never read or reuse the user's background-service password. | Owned-serve path already starts a private child. Plugin bridge not designed (open item in ADR-0016). | S if owned-serve only; M for a global plugin bridge |

## What Pharos already has (do not redo)

Recorded so later work does not re-research the transport.

- **2026-11-16 product decision:** Pharos starts and owns OpenCode (and DSH) HTTP servers itself, following T3 Code (`OpenCodeRuntime` / `OpenCode2Server`). No tmux hosts these services. Credentials stay in memory. Never touch the user's DSH Host on port 3080, and never use ports 8787 or 18791. Same isolation applies here: do not attach to the user's `opencode service` or read `~/.config/opencode/service.json`.
- **Version gate (Verified, adapter code):** HTTP requires OpenCode **1.14.19+** or any **2.x**. V1 health `GET /global/health` + `OPENCODE_SERVER_PASSWORD`; V2 health `GET /api/info` + `OPENCODE_PASSWORD`. Username is always `opencode`. Launch: `opencode serve --hostname 127.0.0.1 --port {port}`. Multiple instances via `PHAROS_OPENCODE_INSTANCES` / `providerInstanceId`.
- **Live evidence already on file (2026-11-16):** OpenCode 1.14.19 and 2.2.4 passed real HTTP approval and queued follow-up probes; 2.x multi-instance routing and recovery also passed. ACP approval probes exist but are superseded as the default transport.
- **HTTP adapter capabilities today:** `session.list`, `message.send`, `session.observe`; create/resume; SSE (`/global/event` on V1, `/api/event` on V2, Basic auth); permission and form HITL (including location-scoped / "global" forms). Turn completion is taken from the event stream, not from the prompt HTTP status.
- **Legacy CLI adapter** still exists (`opencode run --format json --session …`) and is not the recommended path.
- **ADR-0016 (2026-11-27):** OpenCode is **not** a Step-1 `pharos hook --` vendor. Official surface is TypeScript plugin events / hooks, not `hooks.json`.

## 1. Status via plugin events / server SSE (not shell hooks)

### Surfaces

| Surface | How | Zero-touch? | Notes |
| --- | --- | --- | --- |
| Pharos-owned `opencode serve` SSE | Node already GETs `/api/event` (V2) or `/global/event` (V1) with Basic auth. First event is `server.connected`; heartbeats exist. | Yes, for sessions Pharos created on that server. No hook file, no plugin. | **Recommended.** Adapter already connected. |
| Server plugin | V2: `Plugin.define({ setup(ctx) { for await (const ev of ctx.event.subscribe({ types, signal })) …; return () => abort }})`. V1 used an `event` callback; migration is required. Plugins never receive `server.connected`. | Yes if installed **once** in the **global** config / `~/.config/opencode/plugins/`. | Needed only for user-launched TUI/Desktop / shared `opencode service`. |
| Pull / resync | `GET /api/session/active` — "sessions whose agent is running right now"; missing ids are idle. `GET /api/permission/request` and `GET /api/form` list pending HITL. Older 1.x `GET /session/status` mapped non-idle sessions as `busy` or `retry` and omitted idle ones. | N/A | Use after SSE reconnect (streams are live-only, no replay). Experimental `GET /api/experimental/session/{id}/log?follow=true&after=` can catch up on one session (**Unverified** stability). |
| JS SDK | `client.event.subscribe({ types })` — same bus; `/api/event` is authenticated (401 without credentials, issue #55358). | N/A | Same events as the plugin. |

There is still **no** Claude/Codex-style command hook. Do not invent a `hooks.json` wrapper.

### Event names to use (V2)

Observed in a reproduced upstream report on 2.0.28 / then-current `dev` (issue #55358, still open as of 2026-10-14, with fix PRs #55380 / #55756). Treat as **Verified historical fact**; re-probe on the installed 2.2.6 before coding against `session.status`.

**Use these:**

- `session.execution.started` → `working`
- `session.execution.succeeded` / `session.execution.interrupted` / `session.execution.cancelled` → `idle`
- `session.execution.failed` → `idle` after the turn fails (connection still up); include the error in raw status
- `permission.asked` (and pending forms: `form.created`, unanswered until `form.replied`) → `waiting_human`
- `session.usage.updated` → refresh context % (not a status change)
- SSE / child-process death → `offline`

**Do not rely on these until a live probe says they fire:** `session.idle` (deprecated, declared, often never published on V2), `session.status` (declared replacement, also unpublished on 2.0.28). The V1→V2 plugin migration guide still shows `session.idle`, which is a trap. If `session.status` starts landing, map `busy` / `retry` → `working` and the idle variant → `idle`.

Other useful events (names Verified in docs or the #55358 log, payloads not re-probed here): `session.created`, `session.deleted`, `session.inbox.enqueued` / `session.inbox.delivered`, `session.text.*`, `session.step.*`.

### ADR-0016 mapping

| Pharos state | OpenCode signal | Class |
| --- | --- | --- |
| `idle` | `session.execution.succeeded` / `interrupted` / `cancelled`; id absent from `GET /api/session/active`; (optional) `session.status` idle or deprecated `session.idle` if they actually emit | Verified (execution / `/active` docs + existing adapter). `session.idle` itself Unverified on current 2.x |
| `working` | `session.execution.started`; id present in `/active`; `session.status` `busy` or `retry` if present | Verified names; `session.status` publish Unverified on 2.2.6 |
| `waiting_human` | `permission.asked` or pending form; `GET /api/permission/request`, `GET /api/form`, or `GET /api/session/{id}/permission` | Verified (docs + Pharos HITL adapter) |
| `offline` | Serve child exit, SSE abort / `stream_dead`, endpoint identity change (`is_disconnected`) | Verified in adapter |
| `unknown` | No fresh signal for ~2 minutes (ADR-0016); also a failed stream mid-turn must not be reported as `idle` (adapter already fails the turn as unknown, not completed) | Policy already agreed |

Status remains display-only: it must not grant authorization or change delivery (ADR-0016). Pending permissions still go through the existing HITL path.

### Zero-touch recommendation

1. **Default (owned serve):** extend the existing SSE mapper to publish ADR-0016 states to the Node → Server status API. Session id is the vendor `sessionID` already on the event. No user setup, no plugin, no project hook.
2. **Optional (user TUI/Desktop):** one global plugin, installed once (`opencode plugin add` or a file under `~/.config/opencode/plugins/`), which subscribes to the same events and POSTs to the local Node (or `pharos hook -- session status` if a stdin JSON bridge is added). The plugin must include both V2 `setup()` and a V1 `server()` export if 1.x must stay supported. Reload with `opencode reload` (running sessions continue at the next step boundary).
3. Do not write per-project hook/plugin files. Do not scrape the user's `service.json` password to attach to their background service.

## 2. Session id discovery, mapping, resume, serve API

### Identity

- Vendor session ids in official CLI examples are `ses_…` (e.g. `ses_4f2a1c`). The HTTP create response's `id` is the source of truth; Pharos stores it as `vendor_thread_id` / native session id.
- CLI `opencode session list` lists **top-level** sessions only (newest first; `--format json`, `--max-count`). Children are hidden from that default list.
- HTTP `GET /api/session` (operation `session.list`) supports `parentID` (`Session.ID` or `"null"` for roots only), `directory`, `project`, `archived`, `search`, `limit` (default 50), cursors. Use this to discover children.
- `GET /api/session/{sessionID}` (`session.get`) is what the HTTP adapter uses to **resume**: it must return the same workspace (`/location/directory` on V2, `/directory` on V1) or resume is rejected.
- CLI resume / continue: `opencode --session ses_…`, `opencode --continue`, `opencode run --session ses_…` (`--session` creates the id if missing). `opencode session export` / `import` move transcripts (`--sanitize` redacts). Import requires parents before children if `parentID` is set.

### Serve API (V2, current docs)

The experimental HttpApi (`https://opencode.ai/docs/api`, "195 operations") is the documented V2 surface. It may change. Pharos already uses a subset.

Relevant operations:

- `POST /api/session` — create. Body may include `location.directory` and `model`. **`parentID` creates a linked child at the parent's location.**
- `POST /api/session/{id}/prompt` — queue a user message; returns once queued, not when the agent finishes. Archived sessions are unarchived. Can 409 Conflict.
- `POST /api/session/{id}/interrupt` — stop the in-process agent; `interrupted=false` means nothing was running. Query `resume=true` continues pending steer / compaction.
- `POST /api/experimental/session/{id}/wait` — wait until idle in this process. Experimental. Issue #55227 reported it returning too early on some builds; prefer `session.execution.*`.
- `GET /api/session/{id}/message` — transcript (filterable by type; inbox items excluded).
- `GET /api/session/{id}/context` — messages after the last compaction.
- `GET /api/session/active` — in-process running sessions.
- `POST /api/session/{id}/fork` — child **with copied history** (not a fresh sub-agent).
- `DELETE /api/session/{id}` — deletes the session **and its child sessions**.
- Permissions: `GET /api/permission/request`, `POST /api/session/{id}/permission/{requestID}/reply`.
- Auth: HTTP Basic `opencode:<password>`. `OPENCODE_PASSWORD` is the V2 variable. `opencode serve` generates a new password each start unless the env is set. `opencode api GET /api/session` is a convenience client against the running server (not used in this research).

V1 differences the adapter already special-cases: `/session` (not `/api/session`), `prompt_async`, `abort`, `directory` query / `x-opencode-directory`.

### Mapping rule

Unchanged from the Channel/Node design: Node translates `(vendor=opencode, vendorSessionId)` to `pharos_session_id`. Updates from sessions that are not bound are dropped. A child session is a **distinct** vendor id; bind it only as a nested object of the parent unless product later makes it a first-class Agent.

`opencode acp` still exists, but the 2026-11-16 decision is HTTP `serve`, not ACP, for new work.

## 3. Context window usage

### OpenCode Go inference (2026-12-01)

Super Agent uses the latest inference response’s token usage and the exact model’s `limit.context` from the public Go model catalog. When the catalog omits the limit, the context window and percentage stay unknown. The catalog returned a window of 1,000,000 tokens for `glm-5.3-flash` on 2026-12-01. [OpenCode model list API](https://opencode.ai/docs/console/api/models/)

### Data (Verified in upstream source and docs)

Token object (`TokenUsage.Info`):

```ts
{ input, output, reasoning, cache: { read, write } }
total = input + output + reasoning + cache.read + cache.write
```

OpenCode Desktop's session context widget (`session-context-metrics.ts`) computes **usage %** as:

```text
usage = round( tokenTotal(lastAssistantWithTokens) / model.limit.context * 100 )
```

where `lastAssistantWithTokens` is the newest assistant message with `tokenTotal > 0`, and `limit` comes from the provider/model catalog (`GET /api/model` / provider list). If the limit is missing, the UI shows no percentage (`null`) — Pharos should show `unknown`.

**Do not** use session-level cumulative `session.tokens` for the ring/bar. That counter only grows (and even increases at compaction) and is the subject of upstream issue #36515. After `/compact`, the **percentage** must drop because the last assistant message now describes the smaller window.

Compaction (official docs): automatic summary when the window approaches the limit; default keep ~15k recent tokens; `buffer` default `"15%"` (at least 16k) left free. `POST /api/session/{id}/compact` can force a summary (steers by default).

`GET /api/session/{id}/context` returns the **active** context messages (everything after the last compaction) — the right message set for the % calculation. `GET /api/session/{id}/message` is the full transcript, including pre-compaction history.

V2 also emits `session.usage.updated` with `cost` and `tokens: TokenUsage.Info`. Treat this as a hint to refresh; confirm whether a given payload is **window** usage or **session cumulative** before displaying it as a percentage (Unverified on 2.2.6).

`opencode stats --cost --json` is aggregate/shareable usage, not a live per-session window.

### Normalization for Pharos

- Store `{ used, limit, percent, source, updatedAt }` on the vendor session (and on each child).
- `percent = min(100, round(used / limit * 100))` with `used = TokenUsage.total(last assistant in active context)`.
- `source = "opencode-last-assistant"` when the formula succeeds; otherwise `unknown` (no fake 0%).
- Color like Claude's meter (warn near the compaction buffer, e.g. when `used` exceeds `limit * (1 - buffer)`).
- Models can differ per sub-agent; never reuse the parent's limit for a child.
- If the catalog has no `limit.context`, leave the percent unknown and still show raw `used` if available.

A short live probe on a Pharos-owned 2.x serve (read assistant message tokens + `/api/model` + `/context` + `session.usage.updated`) should be the first implementation task. No probe was run in this research.

## 4. Pushing messages into a running session

Already the supported HTTP path:

1. Ensure the session exists (`POST /api/session` or `GET /api/session/{id}` resume).
2. `POST /api/session/{id}/prompt` with V2 body `{"parts":[{"type":"text","text":"<prompt>"}]}` (adapter also attaches a selected model when set). V1 uses `POST /session/{id}/prompt_async` and `{"text":…}`.
3. The POST only **admits** the message. Wait for `session.execution.*` (adapter) then read `GET /api/session/{id}/message`.
4. Interrupt with `POST /api/session/{id}/interrupt`.

CLI equivalent: `opencode run --session <id> "…"`, optionally `--server http://127.0.0.1:<port>` to target a specific serve, or `--standalone` for a private server.

### Gaps / risks

- **Steer** (inject into a busy turn): official prompt hooks distinguish `delivery: "steer" | "queue"`. Pharos currently **rejects** `PromptMode::Steer` as unverified, and also rejects a second prompt while `active` is set. Official `POST …/prompt` may 409 when conflicting. Do not enable steer without a dedicated probe.
- **`/wait` reliability** is experimental and has had idle-detection bugs; keep using SSE.
- Prompt returns an input / inbox id on V2; items still in the inbox do not appear in `message.list` until delivered (`session.inbox.delivered`).
- Auth and loopback-only bind remain mandatory. Do not bind Pharos-owned serve to `0.0.0.0` unless that is an explicit later decision.

## 5. Sub-agents

### Model

OpenCode "agents" are named profiles (prompt, model, permissions, mode), not Pharos Channel Agents.

| Mode | Meaning |
| --- | --- |
| `primary` | Can run as the session's main agent (`build`, `plan`, custom). |
| `subagent` | Runs only in a **child session** via the sub-agent tool (`general`, `explore`, custom). |
| `all` | Either. |

Built-ins (current docs): **Build** (`build`, primary), **Plan** (`plan`, primary), **General** (`general`, subagent, broad tools, **cannot launch more sub-agents**), **Explore** (`explore`, subagent, read-only search). Hidden maintenance agents (`compaction`, `title`, `summary`) are not user-selectable.

Definitions live in `~/.config/opencode/agents/<name>.md`, project `.opencode/agents/<name>.md` (nested paths become ids, e.g. `team/reviewer`), or `agents` in `opencode.json(c)`. `GET /api/agent` lists them.

The parent agent's `subagent` permission rules control **which** agents it may launch; the child uses its own permissions. Launching is also a permission-gated tool call (HITL may fire on the parent).

### How a child is created

- V2 docs/tooling use the **`subagent` tool** (V1 / older source used the **`task` tool** with `description`, `prompt`, `subagent_type`, optional `task_id` to resume the same child). Implementers must detect both names during the live probe. Community reports the V2 rename `task` → `subagent` and metadata `sessionID`.
- The child session is created with `parentID = parent session id`, a title like `<description> (@<agent> subagent)`, and a **fresh context**.
- The tool result includes `task_id: <childSessionId>` for later resume. Passing that id continues the same child instead of opening a new one.
- Children **always run in the background**. The parent receives a report when the child goes idle, and again after later rounds.
- `POST /api/session` with `parentID` can also create a linked child directly (API-level, not necessarily a tool launch).
- **Fork** (`POST /api/session/{id}/fork`) is a different kind of child: it **copies history**. Do not treat forks as fresh sub-agents.

### Observability and control

| Need | How |
| --- | --- |
| Discover children | `GET /api/session?parentID={parentId}` |
| Identify parent | `parentID` on `session.get` / list items (schema assumed from create/list docs; confirm field name in the live `GET` body) |
| Status | Same events and `GET /api/session/active`, keyed by **child** `sessionID` |
| Context % | Child's own messages + the child's model limit |
| Transcript | `GET /api/session/{childId}/message` and `/context`; `opencode session export {childId}` |
| Events | Each event carries `sessionID` of the session it belongs to; filter/group by id, then nest by `parentID` |
| Nesting depth | `general` cannot spawn further children; custom agents can if the tool is not denied on the child. Walk `parentID` rather than assuming a single level. |
| Prompt / steer / interrupt | Same `/prompt` and `/interrupt` on the child id |
| HITL | Permissions/forms can belong to the child id; reply on that id. Do not auto-approve. |
| Teardown | `DELETE /api/session/{parentId}` deletes descendants. `opencode session delete` does the same. |

### Pharos product mapping

- Show sub-agents in the session detail / right rail, nested under the parent, with their own status dot and context meter — not as extra Channel members.
- Do not auto-create Channel Agents or Super Agent instances for children.
- If a child is still running after the parent goes idle, keep the parent visually "busy with children" or show a split state in the rail; do not hide the child. Exact UX is open; data model should keep both ids.
- Tool-call metadata should capture `{ parentId, childId, agentName, tool: "subagent"|"task" }` when present.

## 6. Limits, risks, recommended path, effort

### Limits and risks

- **Protocol split:** 1.x and 2.x differ in paths, auth env, prompt body, event names, and plugin API. Pharos already branches on major version; keep doing so.
- **Experimental HttpApi** is explicitly unstable. Prefer the event names and routes the adapter already uses; treat `/api/experimental/*` as optional.
- **`session.idle` / `session.status` reliability** on V2 is a known footgun. Code against `session.execution.*` + `/api/session/active`.
- **Version drift on this machine:** Desktop CLI **2.2.6** (2026-11-07 bundle), research clone **2.3.0** @ 2026-11-16, docs fetched **2026-11-28**. Re-check events and the `subagent` vs `task` tool on the binary actually launched.
- **`opencode` not on PATH** here; the app-bundle CLI is. Fine for the adapter, easy to miss in manual tests.
- **Auth:** every `/api/*` and `/api/event` call needs Basic auth. Lost password = lost stream. Use the in-memory password of the Pharos-owned child only.
- **No replay on SSE.** After a gap, resync with `/active`, pending permission/form lists, and optionally the experimental session log.
- **Steer and busy-prompt 409** are not verified. A naive second `prompt` can fail or queue unexpectedly.
- **Context % pitfalls:** cumulative vs window tokens; missing `limit.context`; compaction changing the window; child models differing from the parent.
- **Cascading delete** of children; **fork vs sub-agent** confusion; **CLI list hiding children**.
- **Plugin API V1 vs V2** and the stale `session.idle` migration example. Global plugin install edits user config — do it only with an explicit product decision, once, and never in this research pass.
- **Do not** attach to the user's `opencode service`, read `service.json`, or bind reserved ports (8787, 18791, DSH 3080). Do not weaken HITL because a child is "just a sub-agent".

### Recommended path

1. Stay on the **Pharos-owned `opencode serve` HTTP + SSE** adapter (2026-11-16). Do not reintroduce ACP or shell hooks as the default.
2. **Status (next, small):** map existing SSE events + `/api/session/active` + pending permission/form onto ADR-0016 states and the Node → Server status API. Live-probe `session.status` / `session.idle` on 2.2.6+ and record the result in this folder if the behavior changed.
3. **Context % (next, medium):** live-probe last-assistant tokens, `/api/session/{id}/context`, `/api/model` limits, and `session.usage.updated`; implement the desktop formula; never show cumulative tokens as a fill percentage.
4. **Sub-agents (after status + %):** list `parentID` children, nest them in session UI, reuse status/context/HITL/prompt on the child id. Probe the actual tool name and metadata field.
5. **Message push:** keep queue + event wait; leave steer closed until a dedicated probe.
6. **Plugin bridge:** only if we must observe sessions the user started in Desktop/TUI. One global install, V1+V2 entrypoint, event names from §1. Not required for Pharos-bound Channel members.

### Effort

| Slice | Size | Notes |
| --- | --- | --- |
| ADR-0016 status on owned-serve SSE | S (1–2 days) | Mostly a mapper + tests; events already parsed for turns |
| Live probe of 2.2.6+ events, tokens, tool name | S (half day) | Isolated Pharos-owned serve, ephemeral port, in-memory password; do not use reserved ports |
| Context % in Node + web meter | M (2–4 days) | Includes catalog lookup and compaction refresh |
| Child session discovery + right-rail nesting | M–L (3–7 days) | Data model is straightforward; UI and HITL routing are the work |
| Steer-into-busy prompt | M | Only if product requires it; currently rejected |
| Global plugin for user-owned TUI/Desktop | M | Optional product path; config-install + V1/V2 + reconnect |

**Suggested order of work:** probe → status feed → context % → sub-agent nesting. Message push is already good enough for queued Channel delivery.
