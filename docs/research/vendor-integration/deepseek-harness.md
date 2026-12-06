---
summary: DeepSeek Harness uses a managed HTTP Host for Session history and prompts; native-discovery TUI support is tracked separately in Session access quirks.
---

# DeepSeek Harness integration

Session 读取、attach、恢复、发送及 T3 / Orca 对照统一维护在 [Session access quirks](../../providers/session-access-quirks.md)；本页旧日期的厂商资料不代表新版 TUI 已逐家验收。

Researched 2026-11-28, sources: Pharos `docs/adr/0016-agent-status-via-hooks.md`, `docs/adr/0016-vendor-hook-status-mapping.md`, `docs/adr/0017-super-agent.md`, `docs/2026-11-16_http-agent-server-design.md`, `docs/2026-11-07_dsh-session-validation.md`, `docs/providers/SUPPORT-AUDIT.md`, `docs/handoff.md`, `internal/research/2026-11-22_dsh-superagent-ticket-handoff.md`, `internal/research/2026-11-22_dsh-team-task-handoff.md`, `internal/research/2026-11-22_dsh-github-source.md`, `rust/crates/pharos-adapter-dsh` (especially `transport.rs`, `host.rs`, `history.rs`, `surface_ingest.rs`, `mux.rs`, surface fixtures), `integrations/dsh-plugin-pharos`; official `deepseek-ai/deepseek-harness` master `4b399c39a6d1479cd84ca591b4d7c88e24d38a96` (pushed 2026-11-22 09:50 Europe/Copenhagen; tagged in-tree as 0.2.3-alpha.2), docs `agent-lifecycle.md`, `docs/user/develop/framework/events.md`, `packages/llm/token-meter/README.md`, `packages/client/ui-subagent/README.md`, `packages/session/session-persistence-jsonl/README.md`, discussions #9665 / #6219 / #10447; read-only `~/.dsh/sessions` layout (names and sizes only) on Xiang’s MacBook Pro and Mac mini; `DeepSeek Harness.app` Info.plist version only (0.2.2-rc.5 on both machines). This note does not replace those earlier documents; it registers how the six Channel/status/context/sub-agent questions map onto them.

This research did not launch `DeepSeek Harness.app` or `desktop-host` `cli.js`, did not contact the shared dsh Host on :3080 or its token / `ipc.sock` / `workspace.json`, did not read `~/.dsh` credential files or `~/.gemini`, did not use ports 8787 or 18791, did not touch tmux `pharos` / `aisdkagents`, and did not commit or push.

Installed desktop on Pro and mini: **0.2.2-rc.5**. Pharos live evidence in SUPPORT-AUDIT is **0.2.2-rc.3** (2026-11-16). Upstream master is already **0.2.3-alpha.2**. dsh CLI is absent from PATH on the Pro; on the mini it is `/opt/homebrew/bin/dsh` (existence only; not executed).

# Summary

| Area | Official / on-disk surface | How Pharos should integrate | Already in Pharos? | Gap for ADR-0016 / Channel UI | Effort |
| --- | --- | --- | --- | --- | --- |
| 1. Status events | No Claude/Codex-style `hooks.json`. Cordis events: live `agent/status` (`running` / `idle`), `agent/created`, `agent/disposed`, `agent/pre-step` waterfalls, `tools/pre-execute`. Durable journal types observed via `session/event` (`turn/start`, `turn/end`, `tool/call`, `approval/request`, …). Human-wait is not an `agent/status` value; it shows up as `$events` waterfalls (`user-questions/request`) and `projections.values.userQuestions.active`. | Adapter-observed status feed (ADR-0016 decision 7), optionally plus the existing Cordis plugin inside a **Pharos-owned** Host. Do not invent a Step-1 `pharos hook --` template. | Partial. Plugin maps `running`/`idle`/`disposed` and treats archive as presence `offline`. Surface ingest maps `running` / in-progress turn → `working`, else `idle`, and `userQuestions.active` → attention `waitingForInput`. ADR-0016 still lists the 5-state feed as **Unverified**. | Wire those observations into Node’s `(vendor=dsh, vendor_session_id)` → `pharos_session_id` status path, including `waiting_human` and a careful `offline` (dispose vs archive vs process death). Plugin today never reports `waiting_human`. | M (2–4 days) |
| 2. Session id / resume | `session/create` returns `sessionId` (usually `session-<uuid>`; bare UUIDs also appear on disk). Logs live under `$DSH_HOME/sessions/--<normalized-cwd>--/<id>/session.v4.jsonl.zstd` plus empty `session.lock`. Resume is “same isolated `DSH_HOME` + native id”: the agent loop replays the log and appends interrupted-turn closers. `session/list` and `session/page` are the HTTP discovery/transcript APIs. Archive is a hide flag, not process death. | Keep the 2026-11-16 isolated managed `dsh web` Host. Map `(dsh, native sessionId)` in the Node bind table. Discover with `session/list`; resume by restarting the managed Host on the same private home and addressing the same id. Never attach to the user’s :3080 Host. | Yes, for the managed-Host path. `session/create`, `workspace/archiveSession` / `unarchiveSession`, `session/list`, `session/page`, same-native-id Host recovery verified on 0.2.2-rc.3 (2026-11-16). | Confirm id forms (prefixed vs bare UUID), and that children are listed and bindable. dsh CLI is still missing on the Pro, so live re-verification belongs on the mini or an isolated temp home there. | S (verification) / already implemented |
| 3. Context window usage | Three different numbers: `contextPressure` (`pressureTokens`, `projectedTokens`, `contextWindow`) for occupancy; `contextBreakdown` (heuristic system/tools/messages, not billed size); `tokenUsage` (cumulative uncached input / cache read / cache write / output — session-local billing, **not** occupancy, **does not include sub-agents**). Journal also carries `request/context.contextWindow` and per-message `usage`. | Display occupancy as `projectedTokens` (fallback `pressureTokens`) / `contextWindow`, with a warning color near full. Show breakdown as composition only. Keep `tokenUsage` as a separate cost figure. Do not use parent occupancy for a child, and do not treat parent `tokenUsage` as task-tree cost. | Mapper already fills `used_tokens` + `context_window` + breakdown from `session/list` projections (`surface_ingest.rs` `collect_projection_context`). SUPPORT-AUDIT “Context Summary” is a different Chat Completions feature and is marked n/a for the bound adapter. | Expose the ratio on the Channel / session detail UI. Optional later: sum descendant `tokenUsage` for a labeled task-tree cost. | S (1 day) for the parent % |
| 4. Push into a running session | HTTP RPC `session/prompt` `{sessionId, mode: "queue"\|"steer", content:[{type:"text",text}], requestId}`. In-process: `agent.followup(message)` (plugin delivery path). `session/cancel` stops a turn. `commands/execute` runs slash commands (e.g. `/goal`). | Product path: `session/prompt` on the isolated Host for the bound native id. Queue vs steer already match Pharos `PromptMode`. Plugin `followup` is only for a Pharos-owned Host that has the plugin mounted — not for the shared desktop Host. | Yes on the isolated Host (`DshHttpTransport::send_prompt`, queue/steer, cancel). Plugin delivery loop: `delivery.poll` → `agent.followup` → ack `consumed`. Queue drain and approval probes passed on 0.2.2-rc.3; active-turn steer still unverified (SUPPORT-AUDIT). | Re-verify steer while a turn is running; decide whether child sessions accept `session/prompt` when marked continuable (vendor docs say yes). | S–M |
| 5. Sub-agents | Each local sub-agent is its **own durable session** (`meta.parentSession`, `origin: 'subagent'`), with its own journal, `tokenUsage`, and context window. Parent log gets `subagent/catalog` `{childId, childCreatedAt, mode, label}` (no tokens). `session/list` projections: `subagentCatalog`, `subagentTiming`. Modes include fresh `subagent`, `subagent_fork` (inherit completed-turn prefix), and one-shot vs continuable. Nesting is a catalog tree. Continuable children accept follow-up and Stop; historical one-shot opens read-only. External ACP/Codex/Claude/DSH-SDK backends are non-navigable leaves with no local child session. | Show the parent catalog in the right panel. For a selected child, `session/page` / `session/list` that child id for transcript, status, and occupancy. Bind child ids only if Pharos needs independent dots or push. Never confuse these with (a) bundled Agent Teams `team_task_*` or (b) the separate `dsh-superagent-prototype` Ticket/Worker design, or (c) Pharos ADR-0017 Channel Super Agent. | Surface ingest already builds a Subagents section from the catalog, but status is an **honest aggregate** from `subagentTiming.active` / `settledMs` (same status copied onto every row). Channel/child-thread live contract is **unverified**. | Per-child status, context %, transcripts, and optional bind/control. Live catalog walk on current 0.2.2-rc.5. | M (3–5 days) |
| 6. Limits / recommended path | See below. | **Recommended path:** keep the isolated managed HTTP Host from the 2026-11-16 OpenCode/dsh decision; feed ADR-0016 from adapter (+ plugin only inside that Host); display `contextPressure` occupancy; push with `session/prompt`; treat sub-agents as child sessions discovered from the catalog. | Isolated Host, prompt, journal, projections, and plugin already exist. | Status 5-state wiring, occupancy UI, first-class children, live tests on a machine that has the CLI (mini), never the :3080 Host. | Overall M; not a green-field adapter |

# 1. Status events (Cordis / adapter / plugin)

There is **no** vendor shell `hooks.json` comparable to Claude Code or Codex. ADR-0016 already records this as **Unsupported** for Step-1 `pharos hook --` templates. Official docs (`docs/user/develop/framework/events.md`, `docs/agent-lifecycle.md`) split two layers:

- **Live Cordis API** (`agent/*`): `agent/status` is the coordination signal. The published lifecycle sequence emits `agent/status running` when a turn starts and `agent/status idle` when `turn/end` is written. Also relevant: `agent/created`, `agent/disposed`, `agent/inbox/*`, `agent/pre-step` (waterfall; can reject a step), `agent/request`, `agent/request-error`, `agent/turn-stopping`, `tools/pre-execute` (decision waterfall). Hook plugins are ordinary Cordis plugins; they are not an external command protocol.
- **Durable session records** (`turn/*`, `step/*`, `tool/call`, `tool/result`, `compaction/*`, plus Pharos-captured `approval/request`, `goal/change`, `todo/write`, `request/context`, `assistant/message` usage, `session/title`, `session/end-seed`). These are **not** same-named Cordis events. Observe them by listening to `session/event` and reading `event.type`, or by polling `session/page` / the JSONL log.

Suggested ADR-0016 map (adapter-observed; **Unverified** as a live 5-state feed today):

| Signal | → state | Notes |
| --- | --- | --- |
| `agent/status` `idle`; `turn/end`; `session/list.running=false` | `idle` | Plugin already reports activity `idle`. |
| `agent/status` `running`; `turn/start` / in-progress turn; `running=true` | `working` | Surface ingest already does this. |
| `userQuestions.active` non-empty; `$events` `user-questions/request`; journal `approval/request` | `waiting_human` | Display only; HITL content still goes through the mux / existing approval path. Plugin currently forces `attention: 'none'` and never emits this state. |
| `agent/disposed`; managed Host process gone | `offline` | |
| Stale / insufficient events; ~2 minute timeout | `unknown` | Per ADR-0016. |
| Workspace `archivedSessionIds` | **not** a clean `offline` | Archive is a durable hide flag; the plugin comments that an archived session can still run in the background. Plugin currently advertises presence `offline` so Pharos does not show it as running/idle. Keep that distinction in the UI (archived vs really gone). |

The existing Cordis plugin (`integrations/dsh-plugin-pharos`) already listens to `agent/created`, `agent/status`, `agent/disposed`, and `domain/changed`, and calls Host Runtime `updateConversationState` with `vendorSessionID = agent.session.id`. That is the right *identity* hook, but it is **not** yet the ADR-0016 `pharos hook -- session status` pipeline, and it under-reports human-wait.

# 2. Session id discovery, mapping, and resume

**Create / list / history (isolated Host HTTP):**

- `session/create` `{request:{cwd}}` → `sessionId`
- `session/list` → items with `sessionId`, `running`, `cwd`, and projection values
- `session/page` `{request:{address:{kind:"session",sessionId}, maxMessages, beforeSeq?}}` → journal `records`, `hasMore`, `cursor`
- `workspace/archiveSession` / `unarchiveSession`
- `session/cancel`

Pharos Node should continue to treat the native id as `vendor_session_id` and translate only bound sessions to `pharos_session_id` (ADR-0016). Unbound sessions are dropped.

**On-disk layout** (official `dsh-session-persistence-jsonl`; confirmed by name-only listing of `~/.dsh/sessions`):

```text
$DSH_HOME/sessions/
  --<normalized-cwd>--/          # cwd with slashes turned into '-', wrapped in '--'
    <encoded-id>/                # usually session-<uuid>; bare UUIDs also exist
      session.lock               # 0-byte advisory lock file (not read beyond size)
      session.v4.jsonl.zstd      # current durable log on both machines
```

Official master README still diagrams `session.v3.jsonl.zstd` as “current”; installed 0.2.2-rc.5 and both home directories store **v4**. The plugin comments that session format v4 rejects the retired generic `kind: 'plugin'` on injected user messages. Runtime picks the highest canonical generation; ids are injectively escaped to one path segment. Logs are not deleted by the backend.

Read-only layout counts (no file contents, no secrets):

- Pro (`~/.dsh/sessions`): 4 workspace directories, 8 sessions, all `session-<uuid>`.
- Mini: 21 workspace directories, 127 sessions, 121 `session-<uuid>`, 6 bare UUIDs (under user workspaces, not inspected). Several `--var-folders-…-pharos-e2e-dsh-ws-*` and `--tmp-…` trees are leftover isolated/e2e homes.

**Resume:** For Pharos-owned sessions, resume means restart the managed Host with the **same isolated `DSH_HOME`** and address the same native id. The agent loop reads the log through its write handle, appends synthetic interrupted-turn closers (`tool/result` errors, open `step/end`, `turn/end {interrupted}`), and composes the current system prompt/tools for the next request. Same-native-id Host recovery is already live-verified on 0.2.2-rc.3. ACP `session/resume` (no transcript replay, no `session/load`) is a different surface and is **not** the recommended Pharos path.

**Do not** discover or resume by opening the user’s shared desktop Host. `pharos-adapter-dsh` already refuses to use `~/.dsh` as `DSH_HOME` for a managed instance and documents that it never touches the 3080 Host / token / `ipc.sock` / `workspace.json`. Isolated homes may copy `~/.dsh/.credentials.yaml` to seed auth; that file was not read in this research.

# 3. Context window usage

Use **occupancy**, not cumulative billing, for the Channel “context %” ring.

| Field | Meaning | Use in Pharos |
| --- | --- | --- |
| `contextPressure.contextWindow` | Route capacity from the newest `request/context` | Denominator |
| `contextPressure.projectedTokens` | Estimated size of the *next* prompt | Preferred numerator |
| `contextPressure.pressureTokens` | Newest provider-reported prompt size | Fallback numerator |
| `contextBreakdown.*` | Heuristic composition (system / tools / messages); independent of billed usage | Secondary breakdown, never the headline total |
| `tokenUsage.{uncachedInput,cacheRead,cacheWrite,output}Tokens` | Durable billed usage for **this session log only** | Optional cost pill, not the % |
| Journal `assistant/message.usage` + `request/context.contextWindow` | Same facts, per turn | Fallback if projections lag |

Adapter mapping already prefers `projectedTokens` then `pressureTokens` for `used_tokens`, and copies `contextWindow`. Journal parser also keeps the latest `contextWindow` for usage parts.

**Caveats (official + discussions #9665, #6219, #10447):**

- Parent `tokenUsage` does **not** include sub-agent sessions. Task-tree cost can be several times the parent pill (measured examples: 17.8M vs 41.1M; 43.0M vs 69.9M). If a cost total is shown, sum descendant `tokenUsage` with a cycle guard, and for `subagent_fork` only count the child’s own suffix (inherited prefix would double-count).
- Occupancy is **per session window**. Child context never enters the parent request; parent % must stay parent-only and should say so.
- `tokenUsage` does not fold `compaction/summary.usage` in the discussed master snapshot; do not treat the projection as a perfect billing audit.
- Heuristic breakdown underprices CJK / JSON; official docs tell UI authors to present it as approximate composition.

# 4. Pushing messages into a running session

**Recommended (isolated Host):** `POST /api/session/prompt` with the `/connect` cookie, body

```json
{
  "request": {
    "requestId": "<uuid>",
    "sessionId": "<native-id>",
    "mode": "queue",
    "content": [{ "type": "text", "text": "<prompt>" }]
  }
}
```

`mode` is `queue` or `steer` (`PromptMode` in the adapter). Acceptance is `accepted=true` or a `turnId`. `session/cancel` stops the session’s current turn. `commands/execute` `{agentId, line, submittedAttachments}` is for native slash commands, not ordinary chat delivery.

**Plugin path** (only if the plugin is mounted in a Pharos-owned Host): poll Host Runtime deliveries, then `agent.followup(buildUserMessage(text))`. A successful followup means the **durable inbox** owns the message; it does not mean the assistant turn finished or that a Channel reply should be published. Archived sessions must not be followed up.

SUPPORT-AUDIT: queue drain and crash recovery passed on 0.2.2-rc.3; **managed-path active-turn steer remains unverified**. Historical 2026-11-07 work also validated remote journal follow, questions, and permissions against isolated/remote Hosts — not against the shared :3080 instance.

# 5. Sub-agents (and what is *not* a sub-agent)

Keep three (plus one Pharos) concepts separate. Earlier 2026-11-22 notes already recorded this; do not re-blend them.

1. **Native sub-agents (product, this section).** The lead session spawns child sessions. Catalog and journals are first-class. This is what Channel right-panel “session detail / descendants” should show.
2. **Bundled Agent Teams** (`team_task_create` / `team_task_update`, inspected from the 0.2.2-rc.5 app archive on 2026-11-22). Shared task board, claim/reassign, explicit `send_message`. A task record is not a Thread and is not automatically a dispatch. Optional later; not required for occupancy or status v1.
3. **`deepseek-ai/dsh-superagent-prototype`** (commit `8c32a9dc`, 2026-11-22 research). Ticket / Thread / Assignment / Main Session / persistent `worker-<ticketId>` Worker Session. Workers may *use* native sub-agents underneath. This is a prototype, not the shipped desktop runtime, and is not ADR-0017.
4. **Pharos ADR-0017 Super Agent** is a Channel-scoped hosted router, not a dsh process.

**IDs.** Catalog entries expose `id` / `childId` (adapter also accepts `agentId`) and optional `parentId`. Child transcripts are the child’s own `session.v4.jsonl.zstd` and are readable with the same `session/page` address. Sidebar omits sub-agent conversations in the official UI; Pharos should list them under the parent rather than as peer Channel members unless a child is explicitly bound.

**Status.** Official catalog UI reads each child’s own running/completion/token figures when a branch is prepared. Pharos’s current mapper does **not**: it copies one aggregate (`subagentTiming.active` → all rows `running`, else `completed` / `pending`). That is honest but too coarse for per-child dots. Better: `session/list` (or open the child) and map each child with the same rules as §1.

**Context and transcripts.** Each child has its own `contextPressure` / `tokenUsage` / journal. Open the child for the detail pane. Parent occupancy stays parent-only; optional task-tree cost is a separate labeled sum (§3).

**Nesting and control.** Catalog is recursive (grandchildren exist). Continuable local children accept follow-up (`session/prompt` / composer) and Stop (`session/cancel` / current-turn Stop). Historical one-shot conversations are read-only. `@label` mentions are display text only and do not grant continuation. External one-shot backends have no local child session to bind, stream, or meter.

**Live verification gap.** SUPPORT-AUDIT Channel / child-thread for dsh is `unverified` on this tree (dsh CLI historically absent on the Pro). Re-run catalog + child `session/page` + occupancy against 0.2.2-rc.5 on the mini, still using a **temporary isolated home**, never the shared Host.

# 6. Limits, risks, recommended path

**Hard boundaries (unchanged):** Pharos starts and owns isolated `dsh --profile web --no-open --host 127.0.0.1 --port 0` processes under a private `DSH_HOME`, shares a live instance, and idles it out after the last borrower (2026-11-16 design, T3-style). It must not use the user’s desktop Host on :3080, must not read or log that Host’s token, must not touch `ipc.sock` / `workspace.json` / `~/.gemini`, and must not bind reserved ports 8787 or 18791. Credentials for isolated homes stay in memory after a one-time copy; never log them.

**Other risks:**

- Version skew: desktop 0.2.2-rc.5, last Pharos live gate 0.2.2-rc.3, upstream 0.2.3-alpha.2, on-disk journal v4 vs docs that still mention v3.
- Two integration seats (isolated HTTP adapter vs in-process Cordis plugin) must not both drive the same user session, and the plugin must not be installed into the shared desktop profile as the product path.
- `agent/status` has no `waiting` enum; human-wait has to be derived.
- Archive ≠ process exit.
- Parent usage under-reports delegated work; occupancy and cost must be labeled.
- Forked children inherit a log prefix; naive sums double-count.
- ACP resume/load gaps are irrelevant only if Pharos stays on HTTP `session/page`.
- SUPPORT-AUDIT still marks managed-path steer and current child-thread contract unverified; some 2026-11-12 live evidence paths are missing on the Pro.

**Recommended sequence:**

1. Keep the isolated managed Host as the only product runtime for dsh.
2. Map adapter (+ optional plugin-in-owned-Host) observations into the ADR-0016 5-state Node feed, including `waiting_human` from questions/approvals.
3. Ship parent context % from `contextPressure` (already mapped).
4. Show sub-agent catalog in the session detail pane; open a child for transcript / % / status; bind children only when independent control is needed.
5. Live-test on the mini with a throwaway `DSH_HOME`, covering status, occupancy, prompt queue/steer, and one nested catalog. Do not use the shared login Host.

# Pointers (do not redo)

| Topic | Where it already lives |
| --- | --- |
| Hook policy and 5 states | `docs/adr/0016-agent-status-via-hooks.md`, `docs/adr/0016-vendor-hook-status-mapping.md` (dsh section) |
| Isolated HTTP Host vs OpenCode, idle/share policy | `docs/2026-11-16_http-agent-server-design.md` |
| Capability matrix and live evidence dates | `docs/providers/SUPPORT-AUDIT.md` (dsh rows) |
| Historical session/journal/HITL validation | `docs/2026-11-07_dsh-session-validation.md` |
| Native sub-agent vs Agent Teams vs SuperAgent prototype | `internal/research/2026-11-22_dsh-team-task-handoff.md`, `…/2026-11-22_dsh-superagent-ticket-handoff.md`, `…/2026-11-22_dsh-github-source.md` |
| Adapter / plugin implementation | `rust/crates/pharos-adapter-dsh`, `integrations/dsh-plugin-pharos` |

## Installed CLI resolution — 2026-12-01

The [upstream provider guide](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/user/guide/providers.md) was rechecked. On the Pro, Node discovery recognizes the desktop app's packaged CLI at `/Applications/DeepSeek Harness.app/Contents/Resources/runtime/cli/bin/dsh`; the managed adapter must resolve that same executable as well as PATH and standalone installations. The adapter now includes that path. Discovery of an executable alone does not establish that the isolated managed host starts or that its configured model credentials work; verify both with a real turn.

## Exact cancellation boundary — 2026-12-01

The current upstream [session controller](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/api/session-controller/src/commands.ts) cancels the Agent selected by session ID and retains its inbox; it accepts no expected turn ID and does not compare the active turn before dispatch. A Pharos-side lock or a prior journal read cannot atomically fence the Host's own turn transitions. Therefore the managed adapter must not advertise exact correlated cancellation on this interface. The Host's acknowledgement is not proof of a terminal cancellation; inspect the target turn's durable `turn/end` for its outcome. Real Node acceptance on 2026-12-01 confirmed send and history but exact interruption returned an error and the target turn completed; it is not a cancellation pass.

## Cancellation recheck — 2026-12-02

Upstream master `841f76d3c51966375ebed9b25512ebce4ac02079` [controller](https://github.com/deepseek-ai/deepseek-harness/blob/841f76d3c51966375ebed9b25512ebce4ac02079/packages/api/session-controller/src/commands.ts) still resolves `request.sessionId` and invokes `agent.cancel(..., { keepInbox: true })`; the acknowledgement only says cancellation was requested. It has no expected turn fence. Retained queued work and autonomous Host transitions also mean a Pharos-side lock cannot make the check and cancellation atomic. The DSH adapter therefore does not advertise `turn.interrupt`; an exact cancellation request is refused before contacting the provider. Inspect the requested turn's terminal journal record for its actual outcome. A provider-side atomic compare-and-cancel or a demonstrably exclusive turn lifecycle would be required to support this contract; neither is established by the current gateway.

## Native command boundary — 2026-12-06

The upstream [command registry](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/interaction/commands/README.md) scopes listing and execution to an Agent and returns a command result rather than necessarily creating a model turn. Its [SDK server](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/sdk/server/README.md) documents a limited command-aware `session/query`; low-level `session/prompt` does not route slash commands. The existing Pharos HTTP transport has `commands/execute`, but an HTTP catalog endpoint and the installed Host's wire behavior have not been established. Do not expose a fabricated catalog, pass an unknown slash as a chat prompt, or report a command result as a model turn. A timed-out execution has an unknown outcome and must not be retried automatically.
