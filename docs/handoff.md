---
summary: Overnight ADR-0016/0017 progress log; historical handoff content remains in git history.
---

# Handoff / overnight progress

Retired historical work-record content lives in git (`git show cca8b7d9d5e16d51a2081e44c5783eee3c91508a:docs/handoff.md`). Current component contract: [components.md](components.md).

## Progress log

Current runtime uses the one `pharos` CLI for `serve`, `serve --role node`, `node connect`, and `node-worker`. See [CLI and daemon](cli-daemon.md) for startup and the S4 static UI archive.

### 2026-11-29 — Baseline merge (`baseline-2026-11-29`)

- **Tag:** `baseline-2026-11-29` → `09a200c655510e2e4768e5b208eb94740a24e8ea` (annotated).
- **Local `main`:** fast-forwarded to the same commit **without checkout** (`git branch -f main HEAD`). **No push, no PR.**
- **Working tree:** clean except iOS Cursor WIP under `apps/ios/` + `docs/ios/` (excluded from this merge).

**Path-limited commits (this baseline batch):**
- `ac6eab37` docs(adr): ADRs 0001–0015
- `eed79fc1` docs(architecture): identity/workspace contracts
- `2dbae794` docs: deployment/runbooks/design notes
- `83174607` feat(magpie): MagpieReader session readonly
- `7c4fbb43` chore(ci): server image workflow + Deploy/pharos-server + gates
- `d4b85a6d` feat(replica): node/authority stores
- `9806eba8` feat(mesh): pairing + daemon lease fences
- `35c234be` feat(cli): Node worker / tenant / human commands
- `f450dcbe` fix(adapters): Cursor/DSH + HTTP routes
- `4b1b8084` feat(server): pharos-server / host / identity + better-auth vendor (crates only)
- `94fec52b` feat(web): hosted workspace shell
- `0cd7cb8c` chore(webui): **KEEP** `webui/` + `webui-build/` + `Tests/WebCanvas` (still required by apps/web CI / dsh-session / pharos-web)
- `b9b92183` test: CLI/Contracts/Deployment gates
- `7b204b37` fix(chat): Human nick for default owner membership
- `2fc59223` docs(research): Connections survey
- `fa1f416e` / `c8b58a91` chore: gitignore pycache + bulky better-auth trees
- `4b81624e` / `09a200c6` test: nonblocking accept + approval-lease reopen races

**Tests (green):**
- `cargo test --locked --workspace --no-fail-fast` → **0 FAILED** (log `/tmp/cargo-ws-DONE.log`)
- `apps/web`: Vitest **410/410**; `tsc` + production `vite build` green
- `./Scripts/export_openapi.sh --check` → snapshots match

**Legacy removal:** Swift/legacy apps already removed earlier (`d7b1e8a5`). `webui*` **not** `git rm`'d — live dependency (documented in `docs/cleanup/legacy-removal-2026-11-29.md`).

**Left uncommitted / listed (not discarded):**
- iOS Cursor WIP: `apps/ios/**`, `docs/ios/**`
- Intentionally ignored bulky vendor trees: `rust/third_party/better-auth/{tests,compat-tests,docs,examples}/` (path dep uses `crates/` only)

**NEEDS OWNER (follow-ups, not blockers for this tag):** migrate static root off `webui/` so legacy stack can be deleted; whether to vendor better-auth test trees.

### 2026-11-28 — Claude live ephemeral: real HOME (Keychain)

- Owner correction: Pro Claude is logged in (CLI 2.1.328). Prior “OAuth expired” was from E2E **isolated HOME**; Keychain credentials are not in `~/.claude.json`.
- Adapter: `claude -p --verbose --output-format stream-json` (stream-json requires `--verbose`); optional workspace `--settings`.
- Live test **green**: `PHAROS_EPHEMERAL_LIVE=1 cargo test -p pharos-agent-session --test ephemeral_cli_adapters live_claude_print_ephemeral -- --ignored` → Delivered `conclusion=claude-live-ok`. Real HOME + temp project settings only; no credential print/copy.
- E2E script `Scripts/run_agent_status_e2e.sh` Claude path updated the same way (no fake HOME).

### 2026-11-28 — Phase 6: Skill store + extension registry (ADR-0022)

- **What:** `SkillExtensionRegistry` is an in-memory prototype for skill and MCP extension metadata, approval state and audit. It is not connected to HTTP routes, the worker, or Super Agent MCP calls; `credential_ref` is only a reference field, not credential resolution.
- **Tests:** distill→approve→brief ids; extension pending until admin approve.
- **Open:** durable persistence; HTTP routes; MCP client and OAuth lifecycle; worker and Super Agent wiring; Node export to vendor skill dirs.

### 2026-11-28 — Phase 5: Bridge connector contract (ADR-0020)

- **What:** `BridgeConnector` + `MemoryBridgeHub` (dedup, credential refs only); Slack Events skeleton (`chat.postMessage` outbound shape); WeChat ClawBot 1:1 stub (`notGroupBridge`).
- **Tests:** slack dedup/outbound; clawbot not-group.
- **NEEDS OWNER:** (1) Bridge plan scope — paid Organization only vs Personal partial? (2) May external platforms complete HITL approve/reject, or Pharos-only?
- **Open:** Live tokens / Node workers; mount HTTP; other platform connectors.

### 2026-11-28 — Phase 4: Node reconnect + status/context e2e

- **What:** `pharos node connect` failure streak only (success resets); exponential backoff capped at 10s; receipt cache kept across reconnects.
- **Tests:** `reconnect_backoff_doubles_until_cap`, `receipt_cache_survives_across_logical_reconnects`; `node_status_context_reconnect` (Hello → AgentStatus+context → Hello again → updated percent).
- **Open:** Live enrolled WSS fixture still optional; production mount unchanged.

### 2026-11-28 — Phase 3: Super Agent context + Compact (ADR-0021)

Historical prototype entry. The current durable worker uses per-user thresholds (default85%, null resets), documented in [the current interface](api/superagent-context.md) and [ADR-0021](adr/0021-super-agent-context-and-compaction.md); this older in-memory default-off switch is not mounted.

- **What:** `SuperAgentContextHub` + HTTP routes for `status` / `compact` / `auto-compact` settings; percent from used/window; durable summary + compaction event; auto threshold **default off**; vendor `compactionSupported` flags (claude/codex/cursor/opencode/dsh).
- **Tests:** hub unit (member forbidden on compact; admin reduces percent; auto off until set).
- **Open:** Persist on PG Super Agent instance; Node vendor compact adapters; mount on production host.

### 2026-11-28 — Phase 2: Server ephemeral dispatch + Thread cards

- **What:** `MemoryEphemeralHub` (dispatch/claim/progress/result/cancel + authz), objective envelope, progress/final Thread message cards; HTTP router `pharos-server-http::ephemeral_runs`; OpenAPI schemas/routes for ephemeral run APIs; `HostedCommand.operation` allows `ephemeral.run`.
- **Tests:** hub unit authz; `ephemeral_server_loopback` (fake runner + real `/bin/sh` CLI → Thread messages); `ephemeral_runs` HTTP oneshot (dispatch → execute-local → Conclusion message). Live Codex hub path `#[ignore]`.
- **Open:** Wire hub into PG collaboration / worker_grants (still memory hub). Mount router in production host binary. Node `node_worker` still uses `session.send` until claim branch lands.

### 2026-11-28 — Phase 1: Ephemeral runner core (ADR-0019)

- **What:** `pharos-agent-session::ephemeral` — `EphemeralVendor` + capability flags, `ProcessOwnership` busy/approval guards, task brief template, structured report parser (JSON / stream-json), `run_ephemeral` (teardown on deliver; undelivered → retry once → escalate). Adapters: Codex `exec --json`, Claude `-p --output-format stream-json`, Cursor `agent -p` (no `--resume`), OpenCode `run --format json`.
- **Tests:** lib `ephemeral::*`; `tests/ephemeral_cli_adapters.rs` scripted CLI + OpenCode missing-bin; live Codex/Cursor/Claude `#[ignore]` (`PHAROS_EPHEMERAL_LIVE=1`).
- **Claude auth (owner 2026-11-28):** Pro is logged in (CLI 2.1.328). macOS OAuth is in the **login Keychain**, not `~/.claude.json`. Live Claude tests must use **real HOME**; isolate only via temp project + `--settings`. Do not fake HOME / copy credentials.
- **Open:** Server dispatch / Thread progress-card (phase 2). OpenCode binary not on this machine. No app-server shared-process path yet (oneshot `exec` first).

### 2026-11-28 — Phase 0: Agentation DEV overlay (UI tooling exception)

- Added npm `agentation@3.1.2` (devDependency) to `apps/web`. Toolbar mounts only when `import.meta.env.DEV` is true via lazy `src/dev/agentation-overlay.tsx` (no static `agentation` import in `App.tsx`; production Vite build DCE-drops the chunk).
- **How to use:** `cd apps/web && npm run dev` → bottom-right Agentation toolbar → activate → click / select elements → add notes → **Copy** structured markdown (selectors, path, bounding box). Paste that markdown into the coding-agent chat.
- **Optional MCP sync:** run `npx -y agentation-mcp server` (default HTTP `http://localhost:4747`), set `VITE_AGENTATION_ENDPOINT=http://localhost:4747` when starting Vite, then ask the agent to call `agentation_get_all_pending` after creating a test annotation. Without `endpoint`, copy/paste is the handoff path.
- **Tests:** `src/dev/agentation-gate.test.ts` (DEV gate); `agentation-app-gate.test.ts` (App has no static `agentation` import; lazy DEV path only).
- **Open:** none for this phase. Production profile (`VITE_PHAROS_PROFILE`) is unrelated; DEV gate is Vite `import.meta.env.DEV` only.

### 2026-11-28 — Server/Node focus plan (web UI paused)

**Priority:** stop web UI polish (layout/styling/placeholders). Finish ADRs, then implement **Server / Node / protocol only** with tests. UI for new surfaces is deferred.

| Track | ADR | Next Server/Node work (no UI) |
| --- | --- | --- |
| Ephemeral headless members | [0019](adr/0019-ephemeral-headless-members.md) (exists; cites [t3code.md](research/vendor-integration/t3code.md)) | Per-vendor headless/ephemeral runner on Node; adopt T3 process-ownership / approval-cancel / busy-guard patterns; progress card + structured result delivery; authz on spawn/teardown |
| External chat bridges | [0020](adr/0020-external-chat-bridges.md) | Connector contracts + Node relay inbound/outbound; WeChat ClawBot 1:1 admin↔Super Agent poller path |
| Super Agent context + compaction | [0021](adr/0021-super-agent-context-and-compaction.md) | SA context feed (same % as ADR-0016); Compact API; optional auto threshold; vendor compact where supported |
| Super Agent skills / extensions | [0022](adr/0022-super-agent-skills-and-extensions.md) | Channel-scoped skill store + MCP extension registry; admin approve installs; distillation draft→review; secrets never logged |

**Hardening (parallel):** reliable Node reconnect; status + context feeds end-to-end; authz on every new endpoint; integration tests against real local CLIs where available. Always re-check vendor source/docs per `AGENTS.md` before coding.

**Done this step:** screenshot stock JPG replaced with real `apps/web` captures (`4c795c17`). Web UI work paused after that commit.

### 2026-11-28 — Two-column Channel shell (reviewer corrections)

- No persistent Channel details column. Left-bottom navigator selects Chat / Super Agent / Threads / Kanban / Files into the right main area; Thread only temporarily splits chat | thread with **Close**; member/agent detail is a Sheet.
- Codex context fill uses `last.totalTokens / modelContextWindow` (earlier). Agent-status coalesce compares `context_percent` only.
- UI screenshots (real `apps/web` renders — not mockups). Produced 2026-11-28 by running Vite (`VITE_PHAROS_PROFILE=production`, port 5179) and a one-off Playwright capture under `.tmp/capture-web-ui/capture.mjs` (not checked in). That script route-mocks same-origin `/auth/*` and `/api/v1/*` with fixture channel/session/status JSON, signs in, then screenshots the live DOM. Re-run: `node .tmp/capture-web-ui/capture.mjs` (requires Playwright Chromium installed in that `.tmp` folder).

![Two-column Channel chat](assets/two-column-channel-chat.png)

![Thread temporary split with Close](assets/two-column-thread-split.png)

![Sessions list with status dots and context rings](assets/sessions-status-dots-context-rings.png)

![Agent member Sheet with context meter](assets/channel-agent-member-sheet.png)

### 2026-11-28 — ADR-0017 owner decisions

- Updated `docs/adr/0017-super-agent.md`: hosted-only paid Super Agent; one instance per Channel; no templates/catalog/versioning (duplicate to reuse); reputation v1 display-only (quality labels + 30-day completion rate for owner/admins). Open questions closed.

### 2026-11-28 — Phase 1: Server agent-status sync

- Protocol: `NodeStreamClientFrame::AgentStatus { pharosSessionId, state, observedAtMs }` (`pharos-protocol`).
- Server: `pharos-server-http/src/node_stream.rs` — WSS `/nodes/me/stream`, hub store, ~2 min expiry → `unknown`, `GET …/sessions/{sessionId}/status`, capabilities stub; mounted from `pharos-server-host`.
- Node: accepted status enqueued; `GET /api/v1/sessions/status/outbound`; `pharos node connect` drains and emits frames when Node is configured.
- Tests: protocol serde; hub unit (3); owner `agent_status_api` (5); CLI `node_connect` (2). ICU-linked host check OK.
- Open: full typed Dispatch broker still `incomplete` in OpenAPI; end-to-end live enrolled WSS+identity fixture not added (hub + Node queue covered).

### 2026-11-28 — Phase 2: Hook install examples

- Examples: `examples/hooks/claude-code.status.settings.json`, `examples/hooks/codex.status.hooks.json` (stdin auto-parse; no session id hardcoding).
- Doc: `docs/operations/agent-status-hooks.md`; verify: `Scripts/verify_agent_status_hooks.py` (ok).
- Did **not** enable project `.codex/hooks.json` / `.claude/settings.json`.

### 2026-11-28 — Phase 3: OpenAPI

- Node: `pharos-api` `agent_status_openapi` — `POST/GET /sessions/status`, `GET /sessions/status/outbound`.
- Server: `NodeStreamAgentStatusFrame`, `HostedAgentStatusResponse`, `getHostedAgentStatus`; stream description notes `agentStatus`.

### 2026-11-28 — Phase 4: Tests

- `verify_agent_status_hooks.py` ok; OpenAPI structural check 0 issues (node 151 ops, server 165 ops).
- Tests green: `pharos-protocol` 40; `pharos-api` 27 + smoke 1; `agent_status_api` 5; `hook_fail_open` 3; `session_commands` 7; `pharos-cli` bin 55; `pharos-server-http --features server-identity --lib` 22 (incl. node_stream 3).
- Web UI not touched. No push/PR. Project vendor hooks still not enabled.

### 2026-11-28 — Phase 5: Live vendor E2E (continued)

**Constraints honored:** did not stop production Node on `:18790`, did not touch tmux `aisdkagents` / dsh / `:8787` / `:18791`.

**Hosted fixture:** `pharos-server-host serve-local` + `apps/web/dist` at `http://127.0.0.1:52256` (root `.tmp/pharos-p5-hosted2`, `preprovisioned`). Node harness + `pharos node enroll` + background `node connect --owner-base` sync `agentStatus` to Server. Script: `Scripts/run_agent_status_e2e_hosted.sh`.

**Hook wrapper bug fixed:** E2E `pharos-status-hook.sh` must re-feed captured stdin into `pharos` (`<$raw`); earlier runs only logged stdin and left pharos with EOF (manual POSTs had masked this).

**Claude exit 1 (superseded 2026-11-28):** earlier E2E used an isolated HOME; macOS OAuth is Keychain-backed, so fake HOME cannot auth. Fix: real HOME + `--settings` / temp project only. Owner verified `claude -p` returns ok on this Pro.

**Cursor:** added `examples/hooks/cursor.status.hooks.json` + CLI camelCase / `conversation_id` mapping. Live `agent --print` did **not** load project `.cursor/hooks.json`; temp `~/.cursor/hooks.json` for one turn produced `sessionStart`/`sessionEnd`. Restored/absent afterward.

#### Per-vendor results (hosted Server + Node harness)

| Vendor | Hooks (real events) | Real states produced | Bind | Node final | Server mirror | Channel/Thread | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Claude Code | SessionStart, UserPromptSubmit, StopFailure, SessionEnd | idle, working, unknown, offline | ok | offline | offline | message posted; web `/` 200 | exit 1 oauth_expired; no waiting_human on short `-p` turn |
| Codex | SessionStart, UserPromptSubmit, PermissionRequest, Stop, SessionEnd | idle, working, waiting_human, offline (+ display unknown after expiry) | ok | idle → display unknown | waiting_human → idle → display unknown | same Channel; hosted status API label asserted | live TUI in tmux `p5-codex`; outside-workspace shell → PermissionRequest; answered → idle; stop hooks → Server `displayState=unknown` after ~130s |
| Cursor | sessionStart, sessionEnd (user hooks) | idle, offline | ok | offline | offline | same Channel | project hooks unverified for `agent --print`; no beforeSubmitPrompt/stop in this turn; no waiting_human sensor |
| agy | SessionStart, PreInvocation, PostInvocation, Stop (+ Pre/PostToolUse in template) | idle, working (+ idle on Stop) | ok (unbound) | not proven (needs bind+expiry) | waiting_human Unsupported by vendor | not run | live `agy -p` via `.agents/hooks.json`; Node maps idle/working; bind still required for `accepted:true` |

Raw JSON: `.tmp/pharos-p5-hosted-e2e/results/vendor-results.json`. Short vendor turns finish before live bind; script replays **captured** hook stdin after bind (not invented `--state` POSTs). Codex waiting_human / expiry / web API proofs: `.tmp/pharos-p5-waiting/results/`.

#### Remaining data-provider / ops issues

1. ~~Claude OAuth expired~~ — **fixed understanding:** Keychain login works with real HOME; do not isolate credentials.
2. **Codex** project/global hook trust still needs bypass for automation; live waiting_human needed interactive TUI (`-a on-request`, auto_review disabled for the turn).
3. **Cursor `agent --print` project hooks** unverified; user-hook path works. Dedicated Cursor waiting_human sensor still Unverified (ADR-0016).
4. **agy** waiting_human remains Unsupported (no vendor PermissionRequest); bound Magpie session still needed for `accepted:true` display (live proof used unbound conversationIds).

### 2026-11-28 — Phase 5 gaps: waiting_human + live expiry + web API label

Constraints: did not touch production Node `:18790`, tmux `aisdkagents`/`pharos`, or dirty approvals/chat WIP.

1. **Live waiting_human (Codex):** throwaway tmux `p5-codex`; real interactive Codex with temporary global hooks + `approvals_reviewer` disabled for the turn; outside-workspace `printf` → PermissionRequest UI; Node+Server `displayState=waiting_human`; after approve → `idle`. Config/hooks restored afterward.
2. **Live expiry:** stopped hook source; waited **130s**; Node+Server `displayState=unknown` (raw `state` still `working`).
3. **Web UI label:** same-origin hosted `getHostedAgentStatus` returned `displayState` (not just `/` 200). SPA hub label still missing (see remaining #6).

### 2026-11-28 — Phase 1: approvals/chat WIP green

Owner intent kept: native revision-bound HITL fence + hosted chat; forged `channel_memberships.kind` is not human-chain authority.

Fixes:
- `chat_store`: human origin only from verified `member_id == human` (not mutable profile kind).
- `resolve_approval_core`: dual path — full fence tuple → native begin/finish; no fence fields → legacy `resolve_with` + `resolve_approval_with_native`; partial tuple rejected.
- Restored durable `resolve_*_with_native` on RealSessionService (pending-map loss retry).
- Tests aligned to fence semantics (fresh operationId after stale burn; web persistence uses revision/fingerprint/operationId).

Verified green: `pharos-chat --test chat_authorization` (3); `pharos-http --test approvals_api` (9); `pharos-http --lib` (227); `pharos-web --test approvals_persistence` (2).

### 2026-11-28 — Phase 2: production Node :18790 upgrade

- Backed up binary/plist/token/manifest to `internal/run/pharos-daemon/backup-20261128-122138/`.
- Installed current `cargo build -p pharos-cli --release` binary; `launchctl bootout` + `bootstrap` of `me.pai.pharos.daemon`.
- Verified: `/health` 200; `POST /api/v1/sessions/status` **200** (`accepted:false, reason:unbound` for unbound probe — no longer 405).
- Left untouched: tmux `aisdkagents`/`pharos`, ports 8787/18791.

### 2026-11-28 — Phase 3: SPA agent status labels

SPA renders ADR-0016 display states (`idle` / `working` / `waiting_human` / `offline` / `unknown`):

- `apps/web/src/data/agent-status.ts` — Node `GET /sessions/status` + hosted hub `GET …/nodes/{n}/sessions/{s}/status`; Magpie `needs_human`→`waiting_human`, `stopped`→`offline`.
- `AgentStatusLabel` on Node `SessionWorkspace`, hosted directory session selection, workspace `SessionDetail`; machine-details Status column uses mapped labels.
- Tests: `agent-status.test.ts`, `agent-status-label.test.tsx`; full `apps/web` suite **385/385**.

### 2026-11-28 — Terminology: Owner → Node

Unified product language: the local loopback daemon is **Node** (formerly Owner). Glossary note added. Web UI / CLI help / ADR-0016 / cli-daemon / handoff wording updated. Wire keys and flags (`--owner-token-file`, `ownerBase`, `source: node-owner`, `peer:OWNER:SESSION`) kept; `--node-token-file` / `--node-base` are aliases.

### 2026-11-28 — Clean-HEAD verify after 59f8e519 (supervisor)

`59f8e519` unintentionally also added previously untracked WIP: `rust/crates/pharos-cli/src/node_connect.rs` (~2k lines, **not** `mod`’d in committed `main.rs` → dead at HEAD), plus `docs/architecture/runtime-layout.md` and `docs/adr/0016-agent-status-via-hooks.md`. No history rewrite.

Isolated check: `git worktree` at `59f8e519` + separate `CARGO_TARGET_DIR`.

| Check | Result |
| --- | --- |
| `cargo check -p pharos-cli` | **FAIL** — workspace `Cargo.toml` lists `pharos-server` / `pharos-server-http` / `pharos-server-host`, but those crates’ manifests are still untracked dirty WIP (only `pharos-server-http/src/node_stream.rs` is on HEAD) |
| `cargo test -p pharos-http --test approvals_api` | **FAIL** — same workspace load error |
| `cargo test -p pharos-chat --test chat_authorization` | **FAIL** — same workspace load error |
| `apps/web` `vitest run` | **PASS** 385/385 |

Dirty working tree (with untracked server crates present) still runs those Rust suites; clean tracked tree alone cannot load the workspace today.

### 2026-11-28 — HITL: reject legacy resolve on revision-fenced approvals

Supervisor follow-up on `b23c60f2`: `resolve_approval_core` legacy `(false,false,false)` branch no longer resolves when `approval.revision.is_some()`. Returns Conflict `"revision fence required"`. Legacy path remains only for revision-less durable cards.

Verified: `pharos-http --test approvals_api` (10, incl. `fenced_approval_cannot_resolve_without_revision_tuple`); `pharos-http --lib` (227); `pharos-chat --test chat_authorization` (3).

### 2026-11-28 — Phase 4: agy (Antigravity) status hooks

- Template: `examples/hooks/agy.status.hooks.json` (named group `pharos-agent-status`); `Scripts/verify_agent_status_hooks.py` covers agy (**4/4 vendors ok**).
- CLI: accept `conversationId` + `hookEventName` (camelCase); infer event from agy payload shape when event name missing; `ask_question` → `waiting_human`; `PreInvocation`/`PostInvocation` already → `working`.
- Live via project `.agents/hooks.json` + `agy -p`: SessionStart→idle, PreInvocation→working, PostInvocation→working, Stop→idle. Node returned `accepted:false, reason:unbound` (expected without Magpie bind). Raw: `.tmp/agy-hook-test/results/`.
- Refreshed `~/.local/bin/pharos` to current release (daemon binary on :18790 left running). Claude OAuth skipped.

### 2026-11-28 — Phase 5 follow-up: tests + Cursor template

- Cursor template: `examples/hooks/cursor.status.hooks.json`; CLI maps camelCase + `conversation_id`; verify script covers Cursor.
- `.tmp/` in `.gitignore`.
- WebCanvas: restored NO_VALUE for unknown unary; fixed `projectionsFor` to stamp `outlineSeq` via `followSnapshot` **before** building values (was mutating turns after first outline → spurious `turnOutline` deltas). Exact `['plan']` assertion kept. **219/219 pass**.
- Regenerated `contracts/openapi/{current,protected,server}.json`; dirty-tree OpenAPI tests green after wiring.

### 2026-11-28 — Baseline proof (a0bebd5 vs clean df453b5 vs dirty worktree)

Worktrees: `.tmp/baseline` @ `a0bebd5`, `.tmp/df453b5` @ `df453b5`, separate `CARGO_TARGET_DIR`s. Logs under `.tmp/baseline-logs/`, `.tmp/df453b5-logs/`, `.tmp/now-logs/`.

| Target | Exists @ a0bebd5? | a0bebd5 | clean df453b5 (tonight commit only) | dirty worktree (now) | Verdict |
| --- | --- | --- | --- | --- | --- |
| `pharos-api --test openapi_contract` | no | n/a | no test target (wiring not in commit) | **PASS** (with dirty `openapi.rs`/`lib.rs`/tests) | Complete OpenAPI wiring in follow-up commit |
| `pharos-api --test server_identity_openapi` | no | n/a | no test target | **PASS** | same |
| `pharos-chat --test chat_authorization` | yes | **PASS** | **PASS** | FAIL (`member_profile…` deliveries) | **Not tonight** — dirty chat WIP |
| `pharos-http --test approvals_api` | yes | **PASS** | **PASS** | FAIL (revision required) | **Not tonight** — dirty approvals WIP |
| `pharos-http --lib` (incl. stale-card) | yes | **PASS** | **PASS** | FAIL (stale-card 409≠200) | **Not tonight** — dirty router/approvals WIP |
| `pharos-http --test real_state_http` | yes | **PASS** | **PASS** | FAIL | dirty WIP |
| `pharos-http --test threads_core_api` | yes | **PASS** | **PASS** | FAIL | dirty WIP |
| `pharos-http --test web_endpoints` | yes | **PASS** | **PASS** | FAIL | dirty WIP |
| `pharos-web --lib` | yes | **PASS** | **PASS** | FAIL | dirty WIP |
| `pharos-web --test approvals_persistence` | yes | **PASS** | **PASS** | FAIL | dirty WIP |
| `pharos-web --test asset_sync` | yes | **PASS** | **PASS** | FAIL | dirty WIP (webui≠WebCanvas) |
| `pharos-cli --test pairing_live` | yes | FAIL | (not re-run; same flake) | FAIL | **pre-existing @ baseline** |
| `pharos-http --test paired_session_startup` | yes | FAIL | (not re-run) | FAIL | **pre-existing @ baseline** |
| server-* / node_store_migration / … | no | n/a | n/a | FAIL in earlier workspace run | new since a0bebd5; not in tonight commit |

**Conclusion:** Tonight’s clean commit `df453b5` does **not** regress the security/approval suites vs `a0bebd5`. Failures seen on the dirty worktree are from **uncommitted** branch WIP (approval revision fence, chat guest paths, web asset drift), not from ADR-0016 agent-status.

**Agent status ↛ auth/approvals:** `pharos-http` approvals/HITL paths have no reads of `AgentStatusGate` / `agent_status` / display overlays. Status posts only resolve bound sessions for display + outbound WSS mirror; `record_provider_hook` note stays empty. `pharos-chat` has no agent-status imports.

### Open questions / remaining dirty-WIP (not agent-status)

- Dirty approvals require `revision` but several tests omit it → update callers or soften fence in a dedicated approvals commit.
- Dirty chat `send_with_member_capability` still schedules deliveries when membership kind is forged — security test red until that WIP is fixed.
- Swift WebCanvas mirror removed with `Sources/`; do not reintroduce a sync gate.
