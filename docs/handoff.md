---
summary: Batch G6.5 & G7 DONE on main (parent commit 0086df2, local commit only, never pushed). Delivered passive/manual-refresh CPU/GPU/Memory/Disk utilization on Machines, unified Provider Hooks (POST /api/v1/sessions/{id}/hooks), Threads -> Session auto-wake routing, bounded Built-in SuperAgent (maxRounds 1..=5), and durable SQLite Human Kanban Board across Rust, WebUI/WebCanvas, and Swift PharosClientKit.
---

# Pharos Session Handoff

- **Status**: `STATUS: G1-G7-ALL-DONE`
- **Branch**: `main` (built atop `0086df2`, committed locally, **never pushed**)
- **Plan Reference**: [Pure Agent Workbench Goal (G1–G7)](./2026-11-14_pure-agent-workbench-goal.md)

## What Moved Forward in Batches G6.5 & G7

### 1. G6.5 — Machines Hardware Utilization (Passive Refresh)
- **Protocol & Backend (`rust/crates/pharos-protocol/src/session_intent.rs`, `pharos-api/src/lib.rs`, `rust/crates/pharos-http/src/{machine_discovery, hosts}.rs`)**:
  - Added `MachineSystemMetrics` (`cpuPercent`, `gpuPercent`, `memoryUsedBytes`, `memoryTotalBytes`, `memoryPercent`, `diskUsedBytes`, `diskTotalBytes`, `diskPercent`, `sampledAt`) to `MachineUsageSnapshot`.
  - Implemented macOS hardware samplers/parsers (`top`, `vm_stat`/`sysctl`, `ioreg`, `df -k /`) returning `None` cleanly when unavailable (e.g. headless/GPU unavailable).
  - Passive `GET /api/v1/machines/{hostId}/usage` serves `system_metrics_cache` without background polling; explicit `GET /api/v1/machines/{hostId}/usage?refresh=1` resamples local metrics and refreshes the cache.
- **WebUI & Swift Client**:
  - `webui/{transport.js, workspace.js, workspace.css}` (synced to `Sources/Pharos/Resources/WebCanvas/`) adds the `Hardware` header + manual `Refresh` button (`refreshMachineUsage`) and 4 metric cards (`CPU`, `GPU`, `Memory`, `Disk`, showing `Unavailable` when `null`).
  - `Sources/PharosClientKit/` exposes `ClientMachineSystemMetrics`, `systemMetrics` on `ClientMachineUsageSnapshot`, and `fetchMachineUsage(machineId:refresh:)`.

### 2. G7 — Provider Hooks, Thread Auto-Wake, Built-in SuperAgent & Human Kanban Board
- **Provider Lifecycle Hooks (`POST /api/v1/sessions/{id}/hooks`)**:
  - Added `ProviderHookRequest` / `ProviderHookResponse` (`parse_provider_hook_event` mapping `working`/`needs_human`/`idle`/`stopped` variants) across `pharos-session`, `pharos-http/src/services/*`, and `router.rs`, emitting `ClientEvent::SessionUpdated`.
- **Threads -> Session Cold-Wake Routing (`router.rs`, `pharos-session/src/service.rs`)**:
  - `send_thread_message` dispatches targeted members (or single bound non-human agent in 1-on-1 rooms) through `SessionService::send_message`, automatically waking `Stopped` / unloaded sessions via `revive_existing_session` (`--resume` / `thread/resume`) and posting the assistant turn reply back into the Thread.
- **Human Kanban Board (`pharos-store-schema`, `pharos-session/src/lifecycle_store.rs`, `router.rs`)**:
  - Added SQLite table `thread_kanban_cards` (`backlog`, `in_progress`, `blocked`, `review`, `done`) with CRUD endpoints `GET/POST /api/v1/threads/{id}/kanban` and `PATCH/DELETE /api/v1/threads/{id}/kanban/{cardId}`.
- **Built-in Thread SuperAgent (`POST /api/v1/threads/{id}/superagent/dispatch`)**:
  - Splits objectives into Kanban cards, assigns bound agents round-robin, runs bounded `maxRounds` (`1..=5`), marks `needs_human` or failing sessions as `blocked` cards, posts agent replies and `"superagent"` summary back into the Thread (with `"superagent"` enabled in `pharos-thread` + `RealThreadService`).
- **WebUI & Swift Client**:
  - `Threads` stream renders `.gb-kanban-strip` with inline status `<select>` and delete controls; inspector renders `SuperAgent` (objective, rounds `1..5`, `Dispatch`), `Kanban` (`Add Card`), and `Copy Join Prompt` (`.gb-join-prompt` preview).
  - `Sources/PharosClientKit/` implements `ClientProviderHookResult`, `ClientThreadKanbanCard`, `ClientSuperAgentDispatchResult`, and HTTP client methods (`APIProviderHookResponse` converts snake_case `"needs_human"` via `SessionActivityStatus(apiValue:)`).

## Honest Verification Boundaries
- Hardware sampling parsers (`top`, `vm_stat`, `ioreg`, `df`) are unit-tested against captured fixtures and verified on local macOS host (`local`), returning `None` / `Unavailable` where GPU or remote metrics are absent.
- Provider hook auto-wake (`Stopped` -> `resume_session`), Thread message wake routing, Kanban CRUD, and SuperAgent dispatch are verified end-to-end with SQLite `LifecycleStore`, Axum `oneshot` router tests, and `ResumableLiveAdapter` / fake services (`FakeSessionService` / `FakeThreadService`); live remote multi-host provider runs with external credentials were not run.
- `HttpPharosClientLiveSmokeTests` (`2` tests) remain skipped because `PHAROS_SMOKE_BASE_URL` is unset.

## Verification Snapshot (2026-11-15)
All 6 verification gates ran cleanly after final code and test edits:
1. `./Scripts/sync-webcanvas.sh && diff -r webui Sources/Pharos/Resources/WebCanvas` -> exit `0` (byte-identical).
2. `node --test Tests/WebCanvas/*.test.mjs` -> `165` tests: `165` passed, `0` failed, `0` skipped.
3. `cargo fmt --check` (under `rust/`) -> exit `0`.
4. `cargo clippy --workspace --all-targets -- -D warnings` (under `rust/`) -> exit `0` (0 warnings).
5. `cargo test --workspace` (under `rust/`) -> `694` passed, `0` failed, `0` ignored across all workspace crates (`pharos-http` lib `133`, `pharos-session` lib `52`, plus integration suites & remaining crates).
6. `swift build && swift test` -> `PharosTests.xctest`: `57` executed, `0` failures; `PharosClientKitTests.xctest`: `61` executed, `2` skipped (`PHAROS_SMOKE_BASE_URL` unset), `0` failures.
