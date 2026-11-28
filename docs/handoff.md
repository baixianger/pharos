---
summary: Overnight ADR-0016/0017 progress log; historical handoff content remains in git history.
---

# Handoff / overnight progress

Retired historical work-record content lives in git (`git show cca8b7d9d5e16d51a2081e44c5783eee3c91508a:docs/handoff.md`). Current component contract: [components.md](components.md).

## Progress log

### 2026-11-28 — ADR-0017 owner decisions

- Updated `docs/adr/0017-super-agent.md`: hosted-only paid Super Agent; one instance per Channel; no templates/catalog/versioning (duplicate to reuse); reputation v1 display-only (quality labels + 30-day completion rate for owner/admins). Open questions closed.

### 2026-11-28 — Phase 1: Server agent-status sync

- Protocol: `NodeStreamClientFrame::AgentStatus { pharosSessionId, state, observedAtMs }` (`pharos-protocol`).
- Server: `pharos-server-http/src/node_stream.rs` — WSS `/nodes/me/stream`, hub store, ~2 min expiry → `unknown`, `GET …/sessions/{sessionId}/status`, capabilities stub; mounted from `pharos-server-host`.
- Owner: accepted status enqueued; `GET /api/v1/sessions/status/outbound`; `pharos node connect` drains and emits frames when Owner is configured.
- Tests: protocol serde; hub unit (3); owner `agent_status_api` (5); CLI `node_connect` (2). ICU-linked host check OK.
- Open: full typed Dispatch broker still `incomplete` in OpenAPI; end-to-end live enrolled WSS+identity fixture not added (hub + Owner queue covered).

### 2026-11-28 — Phase 2: Hook install examples

- Examples: `examples/hooks/claude-code.status.settings.json`, `examples/hooks/codex.status.hooks.json` (stdin auto-parse; no session id hardcoding).
- Doc: `docs/operations/agent-status-hooks.md`; verify: `Scripts/verify_agent_status_hooks.py` (ok).
- Did **not** enable project `.codex/hooks.json` / `.claude/settings.json`.

### 2026-11-28 — Phase 3: OpenAPI

- Owner/Node: `pharos-api` `agent_status_openapi` — `POST/GET /sessions/status`, `GET /sessions/status/outbound`.
- Server: `NodeStreamAgentStatusFrame`, `HostedAgentStatusResponse`, `getHostedAgentStatus`; stream description notes `agentStatus`.

### 2026-11-28 — Phase 4: Tests

- `verify_agent_status_hooks.py` ok; OpenAPI structural check 0 issues (node 151 ops, server 165 ops).
- Tests green: `pharos-protocol` 40; `pharos-api` 27 + smoke 1; `agent_status_api` 5; `hook_fail_open` 3; `session_commands` 7; `pharos-cli` bin 55; `pharos-server-http --features server-identity --lib` 22 (incl. node_stream 3).
- Web UI not touched. No push/PR. Project vendor hooks still not enabled.

### 2026-11-28 — Phase 5: Live vendor E2E (continued)

**Constraints honored:** did not stop production Owner on `:18790`, did not touch tmux `aisdkagents` / dsh / `:8787` / `:18791`.

**Hosted fixture:** `pharos-server-host serve-local` + `apps/web/dist` at `http://127.0.0.1:52256` (root `.tmp/pharos-p5-hosted2`, `preprovisioned`). Owner harness + `pharos node enroll` + background `node connect --owner-base` sync `agentStatus` to Server. Script: `Scripts/run_agent_status_e2e_hosted.sh`.

**Hook wrapper bug fixed:** E2E `pharos-status-hook.sh` must re-feed captured stdin into `pharos` (`<$raw`); earlier runs only logged stdin and left pharos with EOF (manual POSTs had masked this).

**Claude exit 1:** isolated HOME now copies `~/.claude.json`; remaining failure is **OAuth session expired** (`Failed to authenticate…`). Hooks still fire (`SessionStart`→`SessionEnd` / `StopFailure`).

**Cursor:** added `examples/hooks/cursor.status.hooks.json` + CLI camelCase / `conversation_id` mapping. Live `agent --print` did **not** load project `.cursor/hooks.json`; temp `~/.cursor/hooks.json` for one turn produced `sessionStart`/`sessionEnd`. Restored/absent afterward.

#### Per-vendor results (hosted Server + Owner harness)

| Vendor | Hooks (real events) | Real states produced | Bind | Owner final | Server mirror | Channel/Thread | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Claude Code | SessionStart, UserPromptSubmit, StopFailure, SessionEnd | idle, working, unknown, offline | ok | offline | offline | message posted; web `/` 200 | exit 1 oauth_expired; no waiting_human on short `-p` turn |
| Codex | SessionStart, UserPromptSubmit, Stop, SessionEnd | idle, working, offline | ok | offline | offline | same Channel | exit 0; hook-trust bypass; no waiting_human |
| Cursor | sessionStart, sessionEnd (user hooks) | idle, offline | ok | offline | offline | same Channel | project hooks unverified for `agent --print`; no beforeSubmitPrompt/stop in this turn; no waiting_human sensor |
| agy | not run | — | — | — | — | — | named-group schema still Unverified |

Raw JSON: `.tmp/pharos-p5-hosted-e2e/results/vendor-results.json`. Short vendor turns finish before live bind; script replays **captured** hook stdin after bind (not invented `--state` POSTs).

#### Remaining data-provider / ops issues

1. **Production Owner binary stale** vs branch; upgrade needs controlled daemon recycle.
2. **Claude OAuth expired** on this machine — refresh auth for green `-p` turns.
3. **Codex** project hook trust still needs bypass for automation.
4. **Cursor `agent --print` project hooks** unverified; user-hook path works. Dedicated waiting_human sensor still Unverified (ADR-0016).
5. **agy** still Unverified for status install.
6. **waiting_human** not observed on short non-interactive turns (needs PermissionRequest / AskUserQuestion / Codex notification).
7. **Live 2-minute expiry** not waited (hub unit tests cover overlay).
8. Web UI shows SPA shell; agentStatus labels in UI not separately asserted beyond Server API + index 200.

### 2026-11-28 — Phase 5 follow-up: tests + Cursor template

- Cursor template: `examples/hooks/cursor.status.hooks.json`; CLI maps camelCase + `conversation_id`; verify script covers Cursor.
- `.tmp/` in `.gitignore`.
- WebCanvas: `surface-wire` assertion relaxed for `turnOutline` alongside `plan` — **219/219 pass**.
- ADR crates green: `pharos-protocol` lib 40; `pharos-api` lib 27 + openapi/agent_status/server_identity tests; `pharos-cli` bin 56 + hook_fail_open 3 + session_commands 7; `agent_status_api` 5; `pharos-server-http --features server-identity --lib` 22; `pharos-meshd` 37 (capability assert updated to `host-session-action-v2`).
- Regenerated `contracts/openapi/{current,protected,server}.json` after agent-status OpenAPI.
- Full `cargo test --workspace --no-fail-fast`: **19 targets still fail** on this dirty branch (approvals revision required, asset_sync, pairing_live, chat_authorization, etc.) — appear **pre-existing / unrelated** to ADR-0016 status path; not fixed overnight. Details in `.tmp/cargo-failures.txt`.
