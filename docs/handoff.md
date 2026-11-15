---
summary: De-mocked Antigravity (agy) discovery, unified superseded Gemini CLI into agy, implemented real resume_session cold-wake across agy/dsh/cursor adapters, and verified G7 end-to-end against real SQLite services on main (local commit only, never pushed).
---

# Pharos Session Handoff

- **Status**: `STATUS: G1-G7-ALL-DONE`
- **Branch**: `main` (built atop `5545ca4`, committed locally, **never pushed**)
- **Plan Reference**: [Pure Agent Workbench Goal (G1–G7)](./2026-11-14_pure-agent-workbench-goal.md)

## What Moved Forward (Gemini CLI -> Antigravity Unification & De-Mocking)

1. **Unified Superseded Gemini CLI into Antigravity (`agy`)**:
   - Removed standalone `AdapterKind::Gemini` from [`rust/crates/pharos-protocol/src/lib.rs`](../rust/crates/pharos-protocol/src/lib.rs), `session_lifecycle.rs`, `session_surface.rs`, `pharos-http/src/hosts.rs`, `machine_discovery.rs`, and `services/real_session.rs`, keeping `#[serde(alias = "gemini", alias = "antigravity", alias = "gemini-cli")]` on `AdapterKind::Agy` and normalization aliases so legacy wire inputs map cleanly to `agy`.
   - Expanded `agy` local credential probing in `probe_local_agents_with` (`hosts.rs`) to check `.gemini/antigravity-cli/antigravity-oauth-token`, `.gemini/antigravity-cli/settings.json`, `.gemini/jetski-standalone-oauth-token`, `.gemini/antigravity`, `.config/antigravity`, and `GEMINI_API_KEY` / `GOOGLE_API_KEY`.
2. **Real `agy` SQLite Session Discovery**:
   - Added read-only SQLite reader `read_agy_conversation_summaries` in [`rust/crates/pharos-session/src/lifecycle_store.rs`](../rust/crates/pharos-session/src/lifecycle_store.rs) and wired `.gemini/antigravity-cli/conversation_summaries.db` and `.gemini/antigravity/conversation_summaries.db` scanning (with deduplication and tombstone filtering) into [`rust/crates/pharos-http/src/machine_discovery.rs`](../rust/crates/pharos-http/src/machine_discovery.rs).
3. **Real `resume_session` (Cold-Wake) Across Adapters**:
   - `pharos-adapter-agy` (`src/session.rs`, `src/agy.rs`) & `pharos-http/src/services/adapter_shims.rs`: implemented `supports_resume() -> true` and `resume_session` calling ACP `session/load` (with `session/resume` fallback) instead of creating blank sessions.
   - `pharos-adapter-dsh` (`src/adapter.rs`): implemented `resume_session` to unarchive (best-effort) and re-attach existing vendor sessions without creating new threads.
   - `pharos-adapter-cursor` (`src/cursor.rs` & `src/acp.rs`): implemented `supports_resume() -> true` and `resume_session` for both argv (`--resume <chat_id>`) and ACP (`session/load` with `session/resume` fallback).
4. **Real SQLite G7 Router Integration Test**:
   - Added `router::tests::real_services_provider_hooks_thread_cold_wake_kanban_and_superagent_roundtrip` in [`rust/crates/pharos-http/src/router.rs`](../rust/crates/pharos-http/src/router.rs) testing `RealThreadService` (`replica.sqlite3`), `RealSessionService::with_live_adapter` (`LifecycleStore` + `resume_session` across a simulated restart with empty in-memory live handles), and `FileThreadBindingService`.

## Honest Verification Boundaries
- `agy`, `cursor-acp`, and `dsh` `resume_session` unit tests run against loopback mock ACP executables / loopback mock `dsh` HTTP Gateway servers rather than calling external Gemini/Cursor cloud APIs.
- `HttpPharosClientLiveSmokeTests` (`2` tests) remain skipped because `PHAROS_SMOKE_BASE_URL` is unset.

## Verification Snapshot (2026-11-15)
All 6 verification gates passed after the final code edit:
1. `./Scripts/sync-webcanvas.sh && diff -r webui Sources/Pharos/Resources/WebCanvas` -> exit `0` (byte-identical).
2. `node --test Tests/WebCanvas/*.test.mjs` -> `165` passed, `0` failed, `0` skipped.
3. `cargo fmt --check` (under `rust/`) -> exit `0`.
4. `cargo clippy --workspace --all-targets -- -D warnings` (under `rust/`) -> exit `0`.
5. `cargo test --workspace` (under `rust/`) -> `702` passed across `75` test suites, `0` failed, `0` ignored.
6. `swift build && swift test` -> `PharosTests.xctest`: `57` executed, `0` failures; `PharosClientKitTests.xctest`: `61` executed, `2` skipped (`PHAROS_SMOKE_BASE_URL` unset), `0` failures.
