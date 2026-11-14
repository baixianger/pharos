---
summary: Batch G6 DONE on main (parent commit d7662a8, never pushed). Absorbed T3 Code backend findings (Claude --permission-mode bypassPermissions / /clear session_id drift / --resume, OpenCodeCliAdapter, Gemini & OpenCode probing/discovery, Codex thread/resume, SQLite session_metadata + cold-wake revive_existing_session / auto-wake on send_message), host-backed session_queue with moveUp/moveDown reorder, and Worktree Git/PR/Cleanup loop across Rust, WebUI/WebCanvas, and Swift PharosClientKit. Ready for G7 (Built-in Threads SuperAgent + Human Kanban Board).
---

# Pharos Session Handoff

- **Status**: `STATUS: G6-DONE-READY-FOR-G7`
- **Branch**: `main` (parent commit `d7662a8` for G5; G6 committed locally, never pushed)
- **Plan Reference**: [Pure Agent Workbench Goal (G1–G7)](./2026-11-14_pure-agent-workbench-goal.md)

## What Moved Forward in Batch G6

### 1. Backend Protocol, Discovery, Adapter Parity & Cold-Wake (Absorbing T3 Code)
- **Protocol & Capabilities (`rust/crates/pharos-protocol`)**: Added `AdapterKind::OpenCode` and `AdapterKind::Gemini`, `lifecycle_capabilities_for`, and `surface_adapter` mapping (`opencode`, `gemini`, plus existing `codex`, `claude`, `dsh`, `agy`, `cursor`).
- **Discovery & Probing (`rust/crates/pharos-http/src/{hosts.rs, machine_discovery.rs}`)**:
  - `probe_local_agents` now probes `opencode` and `gemini` alongside existing agents.
  - `machine_discovery` covers Gemini session stores (`.gemini/sessions`, `.gemini/tmp/**/chats/session-*.json`, `gemini --resume`) and `agy --conversation`.
- **Adapters (`rust/crates/adapter-codex`, `rust/crates/pharos-adapter-dsh`, `rust/crates/pharos-http/src/services/{claude_adapter, opencode_adapter, adapter_shims}.rs`)**:
  - **Codex (`adapter-codex/src/{codex, session}.rs`)**: Implemented `resume_session` using `thread/resume` and native session id tracking.
  - **Claude (`claude_adapter.rs`)**: Autonomous mode maps to `--permission-mode bypassPermissions`, listens for dynamic `session_id` / `conversation_reset` (`new_session_id`) across `/clear`, and resumes via `--resume <id>`.
  - **OpenCode (`opencode_adapter.rs`)**: New `OpenCodeCliAdapter` parsing streaming JSON turns, tracking `session_id` across follow-ups, and resuming persisted sessions.
- **Persistence & Cold-Wake (`rust/crates/pharos-store-schema`, `rust/crates/pharos-session/src/{lifecycle_store, service}.rs`)**:
  - Added `session_metadata` and `session_queue` SQLite tables.
  - Added `SessionAdapter::{supports_resume, resume_session, native_session_id}` and `AdapterSessionService::revive_existing_session` plus auto-wake on `send_message` when a previously stopped/restarted session has persisted metadata.

### 2. Host-Backed Follow-up Prompt Queue
- **Backend (`pharos-session` + `pharos-http/src/{router, services/session, services/real_session, services/remote_session, services/fake}.rs`)**:
  - Server-persisted FIFO queue per session with enqueue, edit, delete, reorder (`moveUp` / `moveDown`), and promote-to-steer.
  - HTTP routes: `GET/POST /api/v1/sessions/{id}/queue` and `PATCH/DELETE /api/v1/sessions/{id}/queue/{itemId}` (plus OpenAPI spec updates).
- **WebUI (`webui/{dsh-stream.js, transport.js, workspace.js}` + `Sources/Pharos/Resources/WebCanvas/`)**:
  - `dsh-stream.js` renders `moveUp` / `moveDown` reorder buttons with first/last disabled boundaries.
  - `transport.js` hydrates `sessionQueue` and wires enqueue/edit/reorder/delete/steer actions to HTTP routes, keeping optimistic local fallback when offline/mocked.
- **Swift Client (`Sources/PharosClientKit/`)**:
  - Added `ClientSessionQueueItem`, `ClientSessionQueueReorderAction`, wire DTOs, `PharosClientService` methods, and `HttpPharosClientService` implementations.

### 3. Worktree Post-Run Git / PR / Cleanup Loop
- **Backend (`rust/crates/pharos-http/src/git_ops.rs`, `router.rs`, `web_routes.rs`)**:
  - Added `/api/v1/sessions/{id}/git`, `/api/v1/sessions/{id}/git/commit`, `/api/v1/sessions/{id}/git/push`, `/api/v1/sessions/{id}/git/pr`, and `/api/v1/sessions/{id}/worktree`.
  - `create_session_pr` returns `method: "gh"` (`created: true`) when GitHub CLI succeeds, falls back to `method: "compareUrl"` (`created: false`) with `compareUrl` when `gh` is unavailable/unauthenticated, and returns explicit `400 noRemote` without remote.
  - `delete_session_worktree` rejects remote sessions (`502`), primary repository checkouts (`400 primaryWorktree`), and unforced dirty linked worktrees (`409 worktreeDirty`).
- **WebUI & Swift Client**:
  - Right detail panel renders compact `Git & Worktree` controls (`Branch`, `Changes`, `Commit` + message input, `Push`, `Create PR`, `Clean Worktree` for `isLinkedWorktree`, clickable result/PR URL).
  - Swift `PharosClientKit` exposes `ClientSessionGitStatus`, `ClientSessionGitCommitResult`, `ClientSessionGitPushResult`, `ClientSessionGitPrResult`, `ClientSessionWorktreeRemoveResult` and client methods.

## Comparison Notes: Pharos vs `pingdotgg/t3code`
- **Missed before G6 (now absorbed)**: Claude `--permission-mode bypassPermissions`, `/clear` `session_id` drift + `--resume`; Codex `thread/resume`; `opencode` / `gemini` local probing & session discovery + `OpenCodeCliAdapter`; SQLite `session_metadata` + cold-wake on `send_message`; server-backed follow-up queue with reorder; post-run Worktree Git/PR/cleanup loop.
- **Already ahead in Pharos**: Native DeepSeek Harness (`dsh`) adapter + SuperAgent HITL foundation (`pharos-adapter-dsh`); native Antigravity ACP (`pharos-adapter-agy`); honest contract-gated `SURFACE-CAPABILITIES.md` right-panel surfaces; split durable `approvals` + `questions` (`pharos-hitl`); read-only multi-platform `discovered_sessions` indexer; native macOS desktop + `PharosWidget.appex` host quota monitoring.
- **Honest verification & runtime boundaries**:
  - Local environment has `codex`, `agy`, and `dsh` binaries, but does **not** install `claude`, `opencode`, or `gemini` binaries; therefore `ClaudeCliAdapter` and `OpenCodeCliAdapter` were verified end-to-end against executable POSIX `/bin/sh` stream shims, while live turn execution for `gemini` CLI/ACP remains unverified here.

## Verification Snapshot (2026-11-15)
All 6 verification gates ran cleanly after final edits with build outputs later cleaned before closeout:
1. `./Scripts/sync-webcanvas.sh && diff -r webui Sources/Pharos/Resources/WebCanvas` → exit `0` (byte-identical).
2. `node --test Tests/WebCanvas/*.test.mjs` → `162` tests: `162` passed, `0` failed, `0` skipped.
3. `cargo fmt --check` (under `rust/`) → exit `0`.
4. `cargo clippy --workspace --all-targets -- -D warnings` (under `rust/`) → exit `0` (0 warnings).
5. `cargo test --workspace` (under `rust/`) → `685` passed, `0` failed, `0` ignored across all workspace crates (`pharos-http` lib `125` + integration `50`, `pharos-session` lib `51` + integration `24`, `pharos-codex-adapter` `62`, `pharos-adapter-dsh` `60`, `pharos-hitl` `62`, `pharos-protocol` `32`, `pharos-web` `46`, plus `agy`/`cursor`/`agent_core`/`api`/`goals`/`grokbot`/`iroh`/`mesh`/`replica`/`store_schema`/`surface_probe`/`thread`).
6. `swift build && swift test` → `PharosTests.xctest`: `57` executed, `0` failures; `PharosClientKitTests.xctest`: `60` executed, `2` skipped (`HttpPharosClientLiveSmokeTests` gated on `PHAROS_SMOKE_BASE_URL`), `0` failures.

## Next Open Batch
- **Batch G7**: Built-in `Threads` SuperAgent + Human Kanban Board (absorbing `dsh` SuperAgent delegation, structured plan/progress tracking, HITL approvals/clarifications across threads).
