---
summary: Backend-only Tasks1–5,8–11 complete locally; real Cursor context/CLI reply/same-native restart proof and867 Rust tests pass on76b7161; Web/Swift/client WIP preserved.
---

# Channel + Thread Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking. User-selected execution is a serial agent loop, not parallel writers.

**Goal:** Migrate the existing group-chat Thread to Channel and add real child Threads with distinct streams and explicit Agent routing across the backend and all first-party consumers.

**Architecture:** One `pharos-chat` store and delivery engine handles typed Channel/Thread destinations. Parent membership bounds child access; conversation-scoped bindings reuse the existing Sessions transport, wake and hook mechanisms. The migration preserves historical identities and uncertainty rather than translating old groups into artificial child Threads.

**Tech Stack:** Rust/Axum/rusqlite, existing Pharos CLI, `apps/web` (+ legacy `webui/` for dsh-session fixtures). Native SwiftPM / WebCanvas mac shell removed — iOS work is `apps/ios` only.

**Spec:** [Channel + Thread design](../../2026-11-17_channel-thread-design.md). Read it and [GLOSSARY](../../../GLOSSARY.md) before implementation.

## Earlier backend-only Goal — completed 2026-11-18

The user cleared the old Goal and activated “do the api and backend part but the web and swift part.” Consistent with the prior explicit scope, this means complete backend/API/CLI/shared core and defer Web/Swift/ClientKit. This replaces the old Goal's execution wording, not the retained UI work or external acceptance boundaries. Local feature commits are `bb656c0`, `8bdf999`, `f3ada85` and `3a65193`; Task10 contracts are documented in `5dc6ed2`.

Completion audit `internal/evidence/2026-11-17_channel-thread-implementation/backend-goal-completion-audit.json` maps all40backend checklist items in Tasks1–5,8–10 to exact passing test names and inspected artifacts. The863-case/78-harness run still matches254source/config hashes. A fresh explicit server/CLI/example build and three new owned acceptance sets establish current257source/binary hashes: main/two-child restart, read/revoke across three backend generations, and225-message full reads plus226-message/90-call mock-model summary. Independent inspectors check SQLite, events, private-file modes, scope, revocation and all six parent-observed backend exits. Current backend OpenAPI contains all59canonical mappings for34legacy operations, plus context/read-grant contracts;1241deferred UI/client hashes are unchanged.

At that checkpoint no remaining approved backend implementation was identified. Task11below subsequently adds real local Cursor/native-ID recovery acceptance. These earlier local criteria did not claim a real AI-model completion (observed OpenCode402), real Agent/native-ID recovery, cross-host credential transport,15environment-filtered tests, UI rendering or live deployment. Those remain separately recorded acceptance limits as already specified by Tasks8–10. CLI-help details and existing diagnostic/SQL polish remain deferred minors.

## Latest scope — overnight, 2026-11-17

The user's latest instruction is authoritative: **tonight work only on backend, CLI and other shared core implementations. Defer Web and Swift UI work.** Preserve all existing UI/client source and evidence; do not roll it back, continue UI changes, run UI acceptance, or treat its outstanding checks as tonight's completion gates. Tasks 6–7 below retain historical implementation/evidence and remaining checks for a later UI pass. Swift ClientKit changes/checks are also parked tonight; Rust API/protocol contracts remain in scope.

Tonight's ordered queue:

1. Finish Task 8 backend adapter cleanup, including the supplied-store constructor regression; run targeted tests after each coherent step.
2. Complete canonical core/protocol/runtime/CLI naming and authority audit without changing Web or Swift consumers. Record any resulting consumer follow-up for the deferred UI pass.
3. Run Rust formatting, strict Clippy, appropriate workspace tests and server/CLI builds; retain explicit evidence for environment failures.
4. Refresh owned authenticated HTTP + actual CLI/backend-restart acceptance and independently inspect stored scopes, identities, receipts, cursors and events.
5. Complete one fresh-context read-only review of the backend/CLI/core change; fix material findings with regressions, then update backend contracts and cutover notes.
6. Commit verified, attributable work on a local branch. Preserve unrelated inherited WIP and keep incomplete work on the branch with a note; never stage the whole dirty tree indiscriminately. No push is authorized.

Questions requiring user input, irreversible actions or proposed plan changes go **at the top of the handoff notes**; continue independent items. Decide routine implementation details and record why in the ledger. The morning handoff lists finished work, failures and the smallest useful starting point. The original Goal's UI/no-commit wording was superseded and that Goal was cleared; use the renewed backend-only Goal above. Do not create another controller.

## Global Constraints

- Preserve baseline `dad3d4afb6f9df0212f506ea457cc459379bbafc` **and all inherited uncommitted WIP**. The working tree, not HEAD, is the input. Baseline paths/hashes are recorded before the loop starts.
- Work in `/Users/baixianger/personal/pharos`; no reset, cleanup, new worktree that omits WIP, push, external message, live data migration or restart of the user's app. Local branch creation and commits of verified attributable work are now authorized; preserve inherited WIP.
- Channel has a main stream; Thread belongs to exactly one Channel and has its own stream. No Group/Topic entity, private Threads or many-parent child.
- `@` chooses recipients independently from destination. Channel no-target human message is transcript-only; Thread no-target human message routes only to its explicitly bound default assignee.
- One shared Sessions runtime; exact binding epoch and owner/native identity remain authoritative. Uncertain work never replays automatically. Hook sequence is per actual Session across conversations.
- Existing room UUIDs become Channel IDs; all old messages remain main-stream messages. Schema version 3, first-party contracts version 0.2.0. Root `/api/v1/threads` returns 410.
- Vendor/native `thread/*`, Rust runtime threads, HITL channels, Gossip topics and third-party DSH code retain their actual names.
- Execute test cycles for changed behavior; inspect stored rows/events/artifacts. Local simulated tests cannot close real-provider/cross-machine acceptance.
- A denied or unsupported external probe is recorded and skipped while independent work remains. Do not repeat the prior `ps`/Terminal-denied probe or weaken process identity checks.
- Skill defaults for worktrees, intermediate approvals and workspace deletion are overridden by these user-selected constraints and the user's explicit instruction to configure a loop after planning. Keep evidence; no separate plan-approval round is required.

## Review Focus

1. **Deferred tonight with Tasks 6–7:** a delayed UI send/reply after switching views must retain its captured destination; retain earlier evidence and pending UI checks.
2. Parent removal or rebind during an awaited wake must invalidate child authority without replaying uncertain work (Task 3 tests).
3. Two store entry points opening an old DB in either order, including interrupted migration, must produce the same identities and states (Task 1/2 tests).
4. An encoded ID, cross-parent Thread, foreign root/reply or equal idempotency key in different scopes must never cross a conversation boundary (Task 4 tests).
5. A shared Session must retain FIFO and one hook sequence while inactive recovery remains the same native identity (Task 3/8 tests).

## File and interface map

| Responsibility | Files |
| --- | --- |
| Canonical entities/wire contract | `rust/crates/pharos-api/src/lib.rs`, `rust/crates/pharos-protocol/src/`, new `rust/crates/pharos-chat/src/model.rs` |
| Shared schema/migration | `rust/crates/pharos-store-schema/src/lib.rs`, new `src/chat_migration.rs`, `rust/crates/pharos-replica/src/store.rs` |
| Durable collaboration core | Rename `rust/crates/pharos-thread` to `rust/crates/pharos-chat`; split existing `store.rs` only at schema/entity/routing seams needed for this change |
| HTTP/delivery | Shared `services/chat.rs`, `real_chat.rs` and `thread_delivery.rs`; `channel_routes.rs` handles exact Channel and child paths, `chat_operations.rs` shares operational suffixes; `state.rs`, `router.rs`, `web_routes.rs` |
| Authentication | `rust/crates/pharos-web/src/auth.rs`, member-token store; preserve decoded exact-identity checks |
| CLI/runtime/replica | `pharos-cli/src/main.rs`, `agent-runtime/src/chat_reply.rs`, `chat_service.rs`, `replica_bridge.rs`, `grokbot_bridge.rs`, `pharos-grokbot/src/`, replica row/protocol mappings |
| Web | `webui/transport.js`, `workspace.js`, `workspace.html`, related tests; Pharos-owned `webui-build/src/pharos-host` only where it consumes collaboration DTOs |
| Native client | `Sources/PharosClientKit/{Models,Services,Events}`, `Sources/Pharos/UI/{Canvas,Navigation,Shell}`, affected app/ClientKit tests |
| Bundled assets | `Sources/Pharos/Resources/WebCanvas`, synchronized from matching `webui` sources; retain Session WIP |

**Canonical interfaces to introduce:** `ConversationRef` as defined in the spec; `ChannelSummary`, true `ThreadSummary`, `ChatMessage`, `SendChatMessageRequest`, `ReplyChatMessageRequest`, `ChatReceiptState`. `SqliteChatStore` exposes `create_channel`, `get_channel`, `create_thread`, `get_thread`, `list_messages`, `send_message`, `reply_once` with typed conversation arguments. Keep existing operational algorithms behind scope-aware methods; never infer kind from a string ID. Rust fields use snake_case and JSON uses camelCase.

## Task 1: Versioned migration with semantic preservation

**Files:** Modify `rust/crates/pharos-store-schema/{Cargo.toml,src/lib.rs}`; create `src/chat_migration.rs` and `tests/chat_migration.rs`; inspect existing store supplemental DDL before mapping it.

**Interfaces:** Produce `pub fn migrate_chat_v3(conn: &mut rusqlite::Connection) -> rusqlite::Result<()>`, atomic/idempotent and usable from both stores. Declare canonical v3 DDL, schema metadata and newer-version refusal. Do not activate this on live/default store opens until Task 2 migrates consumers.

- [x] Add `legacy_room_becomes_channel_without_child`: seed v1/v2 plus supplemental bindings, token, hook, chain, idempotency, GitHub and Kanban rows; assert original room UUID/title becomes Channel, all original message IDs remain main-stream, no child exists.
- [x] Add `migration_preserves_uncertainty_and_revokes_legacy_caps`: retain exact Session/host/provider/epoch, ordering, uncertain/in-flight and stop reasons; old token must reject with recorded migration revocation, without turning an uncertain row pending. Retained response JSON has the correct Channel interpretation.
- [x] Add `migration_is_atomic_and_idempotent`: an induced failure leaves old schema/data and version untouched; retry then second open makes no changes. Include v1, v2 and already-v3 fixtures, plus a future-version refusal. Watch these tests fail before implementation.
- [x] Implement the migration using one transaction and explicit old-to-new maps; preserve immutable IDs and tombstones. Handle optional supplemental tables so replica-only databases migrate too. Never modify historical migration SQL as a substitute for a new version.
- [x] Run `cargo test --manifest-path rust/Cargo.toml -p pharos-store-schema`; inspect fixture row assertions and transaction rollback, not only exit status. Record evidence and complete Task 1 in the handoff.

## Task 2: Shared chat core, real Channel/Thread entities and store cutover

**Files:** Rename `rust/crates/pharos-thread` → `rust/crates/pharos-chat`; modify workspace/dependent Cargo manifests and lockfile; `pharos-store-schema/src/lib.rs`, `pharos-replica/src/store.rs`; add `pharos-chat/src/model.rs` and `tests/conversation_scopes.rs`.

**Interfaces:** Consume Task 1 migration. Produce typed `ConversationRef`, `SqliteChatStore`, `ChatError`, core Channel/Thread CRUD and scoped message/idempotency/receipt APIs. `create_thread(channel_id, title, root_message_id, project_ids, idempotency_key)` validates parent/root; assignment is a later update after binding. `list_messages(&ConversationRef, ...)` never combines streams.

- [x] Add `channel_and_child_have_disjoint_streams`, `root_message_stays_in_main_stream`, `same_key_in_different_conversations_is_independent`, `same_key_different_payload_conflicts`, `title_change_keeps_id`, `archived_thread_requires_reopen`, `project_links_do_not_grant_execution`. Assert stored scope and receipt rows.
- [x] Add `store_open_order_is_equivalent`: chat→replica and replica→chat on equivalent copied legacy DBs preserve semantic snapshots. Add reopen tests ensuring legacy supplemental initialization cannot recreate the old schema after v3.
- [x] Implement the model/schema/store rename and true child lifecycle. Activate the migration on both store opens via the shared entry point. Update first-party crate imports; temporary compilation adapters must be clearly marked and removed by Task 8.
- [x] Move old group-level Kanban/repository ownership to Channel; preserve old operational data. Rename replica/RPC message mappings and keep version-gated legacy decoding only where necessary for retained historical records.
- [x] Run `cargo test --manifest-path rust/Cargo.toml -p pharos-store-schema -p pharos-chat -p pharos-replica`. Retain the existing subprocess persistence and capability tests under the renamed crate; fix regressions before proceeding.

## Task 3: Explicit recipients, binding scope, wake and hook recovery

**Files:** `pharos-chat/src/{store,delivery,hooks}.rs`, `pharos-http/src/services/{bindings,chat_delivery}.rs`, `state.rs`; update existing `tests/wake_capability_guard.rs` and new `tests/chat_routing.rs`.

**Interfaces:** Consume `ConversationRef`. Shared `resolve_recipients(conversation, verified_author, explicit_targets)` yields exact member IDs; the store applies default assignment only for human child messages. Delivery/capability identities include conversation kind/ID plus existing immutable attempt identity. No new provider runtime.

- [x] Add routing table tests matching every row in the spec. Assert Channel no-target has zero delivery rows, child default produces one, explicit targets replace default, Agent no-target produces zero, and invalid targets do not partially create a misleading message.
- [x] Add `parent_leave_revokes_child_waiter`, `child_rebind_during_revive_cannot_mint_token`, `no_implicit_parent_session_fallback`, `assignment_loss_does_not_choose_replacement`, `archive_blocks_unsent_but_preserves_uncertain`.
- [x] Extend FIFO/restart tests to Channel + two children sharing one Session, with another Session blocked by uncertainty. Extend hook tests for per-Session sequence across scopes, stale callbacks and revoked member reports. Use explicitly simulated Session seams for these deterministic races.
- [x] Implement scoped membership/participation, admission, credentials, assignment, archive and hook transitions by adapting the existing state machines and lock ordering. Preserve same native-ID recovery and human approval pauses.
- [x] Run `cargo test --manifest-path rust/Cargo.toml -p pharos-chat -p pharos-http --test chat_routing --test wake_capability_guard` plus existing store tests. Save exact commands and race outcomes; simulation does not close the real recovery gate.

## Task 4: HTTP, authentication, events and OpenAPI

**Files:** `pharos-api/src/lib.rs`, `pharos-protocol/src/` version/event/error contracts; `pharos-http/src/{router,channel_routes,thread_routes,web_routes,state}.rs`, `services/{chat,real_chat}.rs`; `pharos-web/src/{auth,lib,main}.rs`; new `pharos-http/tests/channels_threads_api.rs`, update server E2E tests.

**Interfaces:** New DTOs and full route table from spec. Chat service accepts `ConversationRef`; Channel and child handlers construct it after parent validation. Token authentication matches decoded scope, member, binding epoch and attempt. Event `chatMessageReceived` carries the same captured conversation.

- [x] Inventory **all** old thread method/path pairs from current router/OpenAPI, map group-level operations to Channel and shared child operations to typed child prefixes. Account explicitly for bindings, join/read/ack/wake/leave/hooks, capabilities, admission/reconciliation, SuperAgent and Channel-only Kanban/GitHub.
- [x] Add authenticated tests for main and child read/send/reply/create/update/archive, default assignment, wrong parent, foreign reply/root, encoded IDs, scoped idempotency and revoked parent capabilities. Assert response JSON, emitted event scope and actual SQLite rows together.
- [x] Add `legacy_root_threads_is_410`, `member_token_cannot_administer_parent`, `child_token_cannot_write_main`, `parent_token_does_not_implicitly_authorize_child`. Old paths never become an authorization bypass.
- [x] Implement routes/auth/DTO/events together; bump first-party contracts to 0.2.0 consistently. New errors and OpenAPI examples must explain the destination/recipient distinction without exposing credentials.
- [x] Run `cargo test --manifest-path rust/Cargo.toml -p pharos-api -p pharos-protocol -p pharos-http -p pharos-web`; exercise an actual local authenticated server with provider adapter disabled, inspect persisted scope/event artifacts. Label the latter HTTP/store acceptance, not Agent execution.

## Task 5: CLI and first-party Agent reply producers

**Files:** `pharos-cli/src/main.rs`; rename product-group `agent-runtime/src/thread_{reply,service}.rs` as appropriate; `replica_bridge.rs`, `grokbot_bridge.rs`, `pharos-grokbot/src/`; wake instruction generation; new `pharos-cli/tests/chat_commands.rs`.

**Interfaces:** Commands specified in design: Channel operations take `--channel`; child Thread operations take both `--channel` and `--thread`. CLI JSON uses canonical conversation fields. Generated instructions and scoped credential files match the exact conversation captured at admission.

- [x] Add executable CLI tests that create/list/read/send/reply to a Channel and two children and inspect resulting stored message scopes. Assert an old `thread` call lacking parent fails with a migration hint and cannot publish anywhere.
- [x] Add a generated-command test that actually executes the emitted reply instruction against a local authenticated server, with a non-secret private token fixture; verify wrong parent and stale token rejection. Do not settle for string matching.
- [x] Migrate first-party reply resolution, Grokbot and replica consumers; preserve vendor/native thread protocol identifiers and existing reply-once identity.
- [x] User clarification: verified Session enrollment/binding automatically and additively links the owner-host workspace Project, reusing existing host/path mappings. Manual resources remain; missing/unbound cwd stays unknown; leave/rebind does not remove links. Reuse `projects`/`project_checkouts`, without a new project subsystem, clone or credential discovery. Add API/CLI regressions for local/remote host-qualified locations, known repo mappings, retry dedup and retained manual links; revisit the earlier enrollment seam atomically.
- [x] Run CLI/runtime/Grokbot tests and build `pharos`/`pharos-web`; retain generated-command and owned backend-process restart JSON/SQLite evidence. Current producer suite: 145 pass, one unchanged iroh netmon environment test explicitly filtered after its recorded full-run failure; not an unrestricted full-suite pass. `task5-cli-owned-restart/independent-inspection.json` proves streams 1/2/1, stable restart reply identity, read cursor and revoked capabilities. See handoff for commands and remaining external wake/provider gates.

## Task 6: Web Channel/Thread navigation and send capture — deferred tonight

**Files:** `webui/{transport.js,workspace.js,workspace.html}`, relevant CSS only if needed; new `Tests/WebCanvas/channel-thread.test.mjs`, update affected transport tests. Modify Pharos-owned host gateway only for collaboration contracts it actually consumes.

**Interfaces:** State stores an explicit selected `ConversationRef`; message lists, event routing, unread state, request paths and pending sends key by it. Shared bubble/composer works for both destinations. Channel sidebar expands child Threads; child creation/assignment/archive is explicit.

- [x] Add behavior tests for separate main/child transcripts, correct paths/IDs, explicit mention recipients, no-assignee state, assignment override and child event attribution. Preserve existing Sessions composer/approval tests.
- [x] Add `delayed_send_keeps_original_conversation`: start a send in child A, switch to main/child B before response, then resolve; both request and displayed receipt belong to A. Cover draft isolation and delayed events after switching.
- [x] Implement the minimal navigation/composer changes with one primary destination label. Avoid permanent explanatory paragraphs or duplicate state badges.
- [x] Run `node --test Tests/WebCanvas/*.test.mjs`. Capture an actual rendered UI showing main and child with disjoint markers when browser access is available; if denied, record the visual gate and continue Swift work. Synchronize matching bundled resources before the final asset gate.

Checkpoint: 193 WebCanvas tests pass, including meaningful delayed send/error, per-scope drafts/recipients/read/event/receipt regressions. Actual current transport source ran against an owned real HTTP/SQLite backend; current source hashes, stored marker scope and process cleanup were independently inspected in `task6-web-owned-http-current/`. This is functional transport acceptance with VM document/WebSocket seams, not rendered-browser acceptance. Ego XPC startup failed, browser access host was unavailable, and automatic approval review rejected selecting existing Safari due to unrelated private UI exposure. Visual gate is retained in `task6-visual-gate.json`; no bypass/retry.

## Task 7: Swift ClientKit, native navigation and bundled assets — deferred tonight

**Files:** `Sources/PharosClientKit/{Models,Services,Events}` collaboration types and HTTP mappings; `Sources/Pharos/UI/Canvas` shared chat/view models; `UI/Navigation/NavigationRosterView.swift`, `UI/Shell/{WorkspaceStateMapping,PharosMainShellView,WorkspaceWebView}.swift`; affected tests including `Tests/PharosTests/ThreadChatAndReceiptTests.swift`; matching `Sources/Pharos/Resources/WebCanvas`.

**Interfaces:** `ClientConversationRef`, `ClientChannelSummary`, true `ClientThreadSummary`, `ClientChatMessage`; service operations and events accept typed destinations. Native bridge serializes the canonical DTO, without rewriting Session/provider identifiers.

- [x] Add ClientKit request/decoding tests for all new destination forms, title/ID separation, archived state and API errors. Test escaped paths with spaces/`&`/encoded separators against the existing HTTP seam. XCTest source added; execution remains gated. Current direct production SDK probe has 30 checks / 31 URLProtocol requests; owned real HTTP evidence and exact boundaries are in the handoff.
- [x] Add native view-model tests for switching conversations during an awaited send, separate drafts/unread/receipts and child assignment. Keep prior SessionCreation and approval WIP behavior. Current direct VM/controller/bridge probes pass; XCTest sources added but execution remains environment-gated.
- [x] Implement models/services/navigation/bridge as a coherent consumer migration, sharing rendering where appropriate. Sync WebCanvas mirrors from actual Web sources; do not regenerate or overwrite unrelated Session edits. Canonical Mock and affected tests migrated; retired Swift group APIs/DTOs/events/VM removed after preserving full source snapshots.
- [ ] Run `swift test --filter PharosClientKitTests`, relevant Pharos chat/view-model tests, `swift build`, and the full WebCanvas suite including asset equality. Inspect native rendering when available; record any denied/unsupported UI test separately. **Unverified environment gates remain:** ordinary SwiftPM manifest failed sandbox_apply EPERM; selected CLT has no XCTest and no SwiftUIMacros.StateMacro plugin for full Shell type-check. No unchanged retry/bypass. Current allowed evidence: 85 direct compiler/runtime checks, 32 actual SDK/native-controller owned HTTP checks and 197 Web tests; this does not turn SwiftPM/native rendering green. Task 7 source implementation is complete; independent Task 8 audit/review proceeds with these gates explicit.

## Task 8: Backend/CLI/core review, acceptance and operator handoff — locally complete

**Files:** Tests and implementation fixes found by review; `docs/{CLIENT-API,MESSAGE-MODEL,BACKEND-MATRIX}.md`, `GLOSSARY.md`, design/plan and `docs/handoff-channels-threads.md`; evidence under `internal/evidence/2026-11-17_channel-thread-implementation/`.

**Interfaces:** A fresh-context read-only reviewer receives the spec, latest backend/CLI/core scope, baseline dirty-file manifest, implementation diff and verification artifacts. Web and Swift implementation/acceptance are deferred; note cross-contract follow-up without making UI changes tonight. No new writer runs concurrently with the reviewer.

Historical Task8 checkpoint (2026-11-18; superseded by current Task10/backend-only audit above): backend/CLI source committed locally as `bb656c0`. Legacy Rust group services, DTOs/events/CLI envelopes, title-routing adapters and duplicate reply algorithm are retired. One independent read-only review completed; its four important replica findings were reproduced and fixed with passing regressions. Current workspace/all-target run:848 passed,0failed,0ignored,15 exact environmental filters (7 observed,8 source-identified same-dependency tests). Strict Clippy, formatting, server/CLI build and DSH20 tests pass. Current actual owned CLI/two-backend restart proofVersion2 is independently inspected in `task8-cli-owned-reviewed/`, with source/binary manifest and parent-observed stops. Web/Swift are deferred, provider/cross-host acceptance remains separate, and the public nonparticipant read-only amendment was subsequently approved and completed under Task 9. Deferred acceptance remains explicit; the later approved context amendment is complete under Task10.

- [x] Audit backend/CLI/core first-party names contextually (Web/Swift deferred): old group `Thread*`/`threadId`/`rooms` references must be migrated or documented in an explicit historical/migration allowlist. Confirm true child Threads, native vendor threads and runtime threads remain correct. Remove temporary aliases from Task 2.
- [x] Run `cargo fmt --manifest-path rust/Cargo.toml --all --check`, `cargo clippy --manifest-path rust/Cargo.toml --workspace --all-targets -- -D warnings`, appropriate full workspace tests, server/CLI build. WebCanvas and Swift build/tests are deferred tonight. Attribute pre-existing/environment failures from actual evidence; do not silently waive new failures.
- [x] Execute local authenticated HTTP + actual CLI markers into main and two children, restart the owned test backend, and inspect retained rows, receipt/idempotency, read cursors, event attribution and scope-exact revoked credentials. Confirm no marker leaks between streams.
- [x] Review migration and removal/rebind/recovery races with backend Review Focus conditions 2–5; condition 1 remains in the deferred UI pass. Fix material findings and reproduce each with a meaningful regression. Record review evidence separately from implementer claims.
- [x] Preserve the old real-provider/cross-host gates. Only inspect a new independently provided result or use a genuinely authorized supported surface; do not retry denied routes. No fake Agent reply can close this gate.
- [x] Rewrite current docs/handoff with implemented vs pending behavior, exact files and latest artifacts, breaking deployment/migration steps, stop/resume loop instructions and remaining owners. Mark local implementation complete separately from externally blocked acceptance.

## Execution state and stop rules

The old2026-11-17 full-plan Goal was cleared by the user. The renewed2026-11-18 Goal is backend/API/CLI/core only, with Tasks6–7/UI/ClientKit deferred. All40in-scope checklist items have inspected local evidence in `backend-goal-completion-audit.json`; the current source is unchanged from its863-case run, and fresh current-binary owned proofs passed. Continue only remaining authorized backend work if the completion audit exposes a gap; otherwise close this scoped Goal without treating deferred/external gates as passes. Keep one writer, inherited WIP/evidence and the no-push/no-live-cutover/no-denied-retry constraints.

Partial work resumes the same task. A blocked task records the concrete restriction and next independent task; tasks depending on missing prerequisites stay queued. Honor the native Goal lifecycle and check the handoff's STOP marker between coherent chunks. Repeated no-progress continuations must be recorded honestly; do not treat an execution failure or exhausted budget as product completion. Explicit stop leaves WIP/evidence intact. No login service or reboot persistence is installed.

The historical controller at `internal/scripts/channel_thread_loop.py` remains environment-blocked and inactive. Its former 16-iteration/12-hour run bounds and 45-minute turn timeout are controller settings, not limits on the newly authorized native Goal. Do not retry its denied nested sandbox or run it alongside native execution. See the handoff and native Goal state for current status and evidence.

## Plan self-review

The full design maps to Tasks 1–8; tonight's completion boundary is the backend/CLI/core queue above. Deferred UI implementation/acceptance remains a later task, not a backend failure or a passing UI gate. All five Review Focus items have named behavior tests. Channel/Thread/conversation field names and the shared core are consistent across task interfaces. The baseline source audit is saved in `internal/reviews/2026-11-17_channel-thread-naming-audit.md`. The plan distinguishes local implementation, rendered UI checks and blocked real-provider acceptance; completing one does not complete the others.

## Task 9: Explicit child read capabilities — approved 2026-11-18

The user approved this amendment after the Task 8 checkpoint. An owner or an active Channel member may explicitly acquire a short-lived capability for one exact child; a member may acquire it only for itself. Parent credentials remain invalid on ordinary child routes. Reading never enrolls a participant, binds a Session, changes a cursor, sends a message or wakes an Agent.

- [x] Add durable read-only capability issuance and exact-scope authentication; retain write-token admission unchanged.
- [x] Add POST `/api/v1/channels/{channelId}/threads/{threadId}/read-capabilities` and CLI `thread read-capability --channel ID --thread ID --as MEMBER --token-out ABSOLUTE-PATH`; owner or the caller's parent member credential authenticates issuance.
- [x] Prove nonparticipant metadata/history reads, denial of writes/admin/hooks/acks, wrong-parent denial, expiry, parent leave/revoke and exact-child revoke, and durable revocation after reopen. Test both fresh and previous schema3 opens.
- [x] Run scoped tests after each step, strict Rust checks and owned CLI/HTTP evidence; inspect artifacts, commit attributable verified changes, update handoff.

Superseded proposal: automatic bounded context bootstrap/delta delivery was not approved. The user subsequently chose explicit CLI context retrieval and AI compression in Task 10; do not implement automatic history injection.

Task 9 verified artifacts (2026-11-18): `task9-workspace-inspection.json` reports854 Rust harness cases/0fail/0ignored/15 explicit environment filters across77 binaries; all six new plus eight previous named regressions independently located,250 source hashes matched. Strict all-target workspace Clippy, fmt and server/CLI/example build pass. `task9-child-read-owned/` contains actual CLI/three authenticated backend-process restart proof, independent SQLite inspection and parent-observed exits. Nonparticipant reads create no participation/binding/wake/cursor; revocation survives restart. The1241 deferred UI/client hashes remain unchanged. No provider/cross-host/native-rendering acceptance is claimed.

Task 9 completion-audit correction: OpenAPI advertised200 for the actual201 grant and left the response schema unreferenced. `child_read_capability_openapi_matches_the_created_grant_and_authority` observed RED, then passed with the corrected status/typed request+response contract. Current follow-up workspace855/0fail/0ignored/15 filters/77 harnesses and15 named regressions are inspected in `task9-openapi-workspace-inspection.json`;250 current source hashes match. Strict Clippy/fmt/build pass. Current `task9-child-read-openapi-owned/` serves OpenAPI matching an actual CLI-issued grant over three backend generations; `task9-current-chat-owned/` refreshes main/two-child real CLI/backend-restart evidence with matching253-file source/binary/inspector identity. Both independent SQLite/event/lifecycle inspections pass. The exact effective requirement audit is retained in `task9-effective-requirements-audit.json`; pending scope/environment changes are not treated as completed work.

## Task 10: Agent-controlled Thread context tools — approved 2026-11-18

User decision: never automatically push Thread history. Expose three CLI functions: AI overview, recent/ranged messages with offset/start, and full text. Whether an Agent should read everything belongs to its skill; do not implement a refusal, warning or policy gate in this feature. Existing @ routing and single-current-message delivery remain unchanged. Web/Swift stay deferred.

Interfaces and routine rulings:
- `pharos thread recent --channel C --thread T --limit N --offset N [--start MESSAGE_ID]` reads an exact child. Offset is zero-based; without start it skips backward from the latest message, returning the selected window chronologically. Start is an inclusive exact message-ID anchor, then offset moves forward chronologically.
- `pharos thread read-all --channel C --thread T` fetches all pages chronologically at one captured high-water mark; no silent200-message cutoff, no usage-policy gate. Existing `thread read` remains compatible.
- `pharos thread summary --channel C --thread T` compresses the same snapshot using a caller-configured OpenAI-compatible Chat Completions endpoint/model. Credentials come from registry-injected runtime variables, never arguments or logs. CLI model configuration is explicit; there is no arbitrary provider default or new Session created for summarization. Bounded rolling chunks let long input exceed a single model request without overflowing it; response includes exact source range/snapshot and model provenance. No summary replaces or mutates original history.
- Backend `GET /channels/{c}/threads/{t}/context` supports recent/oldest ordering, exact start, offset/limit and snapshot cursors. Reuse exact read authorization, including explicit read-only grants, and validate anchors against both parent and child. Snapshot pagination excludes later arrivals. Reads do not enroll/bind/ack/wake.

- [x] Core snapshot/range reader and tests: recent offsets, inclusive start, oldest pages, empty child, foreign/missing anchors, concurrent append and exact scope; verify no side effects.
- [x] Authenticated HTTP context route and OpenAPI request/response/query contracts; wrong parent/revoked/read-only authorization and stored-row checks.
- [x] Executable CLI recent/read-all tests over more than200 messages and snapshot consistency, preserving existing CLI routes.
- [x] CLI rolling AI summary with configured endpoint/model/key-env, long-message/chunk processing and exact provenance; actual owned mock HTTP model verifies real request sequence, bounds and failure semantics. Inspect primary provider docs before implementation. Real provider acceptance is separate if no supported configured model is available.
- [x] Tests after each step, strict checks/current binary build, owned CLI/context and summary artifacts, UI freeze audit, docs and local attributable commits. Feature commit `3a65193`; fresh read-only review found no Critical/Important issues. CLI help detail is a deferred minor; real configured model returned402, separately recorded as incomplete provider acceptance.

Research: ACP v1 content supports explicit context resources but does not require automatic history injection. Anthropic describes context compaction as a way to reduce long histories. OpenCode Zen publishes OpenAI-compatible Chat Completions endpoints for supported models; choose endpoint/model explicitly rather than infer them from a credential. Skill discovery via bsearch was EPERM-denied; do not retry through another execution surface. Existing executing-plans/TDD and credential-registry instructions remain in use.

Task10 local evidence: `task10-workspace-inspection.json` counts863pass/0fail/0ignored/15environment filters across78 binaries with254matching source hashes; strict Clippy/current server+CLI build pass. `task10-context-owned/` independently verifies actual CLI/HTTP/SQLite225-message full reads and226-message/90-call bounded model-mock summary. `task10-real-summary-owned/` records a real configured synthetic overview attempt returning HTTP402 with originals preserved, not provider completion. [CLI configuration](../../CLIENT-API.md#on-demand-thread-context-backendcli-2026-11-18). Feature commit `3a65193` matches all254tested source hashes; independent review found no Critical/Important issues. CLI help details are a deferred minor. Final records are in handoff.

## Task 11: Real local Agent context/reply/restart round trip — approved user Goal 2026-11-18

Scope: one real local provider through the production shared Sessions/backend service, real child Thread context retrieval, explicit CLI reply and restart/recovery to the same native Session. Web/Swift/ClientKit remain frozen. Earlier local/mock acceptance remains complete but does not satisfy this new live-provider Goal. No live user database/app, push, denied process-inspection retry, raw credentials or new persistent credential copies. Use existing authenticated Cursor ACP first; unlike the earlier unconfirmed argv create-chat and denied managed HTTP path, this is its documented bidirectional stdio transport.

- [x] Record current provider/auth/preflight and owned source/binary/UI baseline. Confirm supported session/new, session/load and permission flow from primary docs and adapter source; register all owned process handles before starting work.
- [x] Start an owned real backend/provider with persistent fixture data; create a real Session, Channel and child, bind one Agent, and store nondirected synthetic context. Deliver only the current directed task; obtain recent context through the actual Pharos CLI, then publish an Agent-authored CLI reply. Inspect provider tool activity, HTTP/SQLite identity and scoped events, not only a model's final claim.
- [x] Stop/restart only owned processes, keep the same fixture DB and native Session ID, and deliver a new message. Prove automatic revive/load and a second actual CLI context/reply sequence, preserved prior context, stable native identity, exact binding attribution and no duplicate first reply. Never replay an uncertain submission blindly.
- [x] Reproduce any product defect with a meaningful failing regression, fix it, run affected tests and necessary strict checks, rebuild and repeat acceptance on matching current binaries. No implementation fix means no gratuitous broad test rerun. A new substantive code delta gets one final read-only review per executing-plans.
- [x] Independently inspect source/binary manifests, provider/native IDs, actual CLI/tool evidence, SQLite/FKs/events/reply identities, private-file/credential boundaries, all owned exits and frozen UI hashes. Commit verified attributable source/docs locally and update handoff; mark the Goal complete only when the real-provider round trip itself is proven.

Evidence root: `internal/evidence/2026-11-18_real-agent-thread-roundtrip/`. Cursor current preflight:2026.11.13-eacade1, authenticated true. Official [Cursor ACP](https://cursor.com/docs/cli/acp) documents stdio JSON-RPC, existing login authentication, session/new/load, and per-tool permission requests; these are capability guidance, not proof this run succeeds. Preserve unsupported/denied gates without bypass; if Cursor ACP cannot complete, inspect the concrete outcome before choosing another genuinely supported provider.

Task11 result: source commit `76b7161`; final one-review/fix-pass artifacts under `internal/evidence/2026-11-18_real-agent-thread-roundtrip/`. Final workspace867pass/0fail/0ignored/15unchangedenvironmentfilters/78harnesses;254tested source/config hashes match committed blobs. Strict Clippy/fmt/current CLI+server build pass. `cursor-acp-live-3/roundtrip/independent-inspection.json` proves two real Cursor turns with four actual context/reply CLI calls, same native Session across whole owned backend/ACP restart, remembered first context without fetching it again, two exact replies/receipts/consumed wakes and both process groups gone. All258pre-run hashes match;1241deferred UI hashes unchanged. The observed durable approval collision and final review's Important same-service connection-replacement issue have genuine failing/passing regressions, including late-frame and failed-reply retirement races. Earlier failed/uncertain cases are retained without replay. Real summary402, other-provider/cross-host/environment/UI/live-data acceptance and arbitrary crash modes remain outside this completed local Goal.
