STATUS: WS-DONE

> 2026-11-29: Legacy Swift macOS app (`Sources/`), SwiftPM packaging, and old
> mesh iOS (`ios/`) removed from the tree. See
> `docs/cleanup/legacy-removal-2026-11-29.md`. This file remains historical
> notes for web HITL / capabilities work.

> t255u generated CAPABILITIES.md + t256u golden fixtures / opt-in live
> regression are implemented; live cells stay `no` until the supervisor E2E on
> the Mac mini.

# Round-4 implementation notes — Pharos web dsh-style HITL

> Path note: the brief asked for this file at
> `/workspace/pharos/2026-11-12_dsh-real/IMPLEMENTATION_NOTES.md`, but the
> session sandbox (workspace-write, approvals disabled) denies writes outside
> `/workspace/pharos/2026-11-12_r4`. It therefore lives at the repo root and a
> copy was placed at `/tmp/IMPLEMENTATION_NOTES.md` for the supervisor.

Branch: `rust/web-session-dshstyle` (no push, no history rewrite).
Checkout: `/workspace/pharos/2026-11-12_r4`

## Round-7 addendum — generated capabilities, golden fixtures, live regression (WS-DONE)

- `docs/providers/CAPABILITIES.md` is **generated** from
  `pharos_api::hitl_capabilities_for` / `ProviderHitlCapabilities` (the UI's own
  flags), the golden-fixture manifests and `docs/providers/live-evidence.json`.
  `rust/crates/pharos-hitl/tests/capabilities_doc.rs` runs in the normal
  `cargo test --workspace` gates and fails on drift; bless intentional changes
  with `PHAROS_BLESS_CAPABILITIES=1 cargo test -p pharos-hitl --test capabilities_doc`.
  The doc carries the union flag tables, a per-provider
  `unit`/`golden`/`live` verification matrix, the live-evidence columns
  (date Europe/Copenhagen, CLI version, evidence path), the golden fixture
  location, the live-suite instructions and the version-bump policy.
  `PROVIDER_SUPPORT.md` now points at it instead of keeping a second
  hand-maintained matrix.
- Real captured native frames live under
  `rust/crates/pharos-hitl/tests/fixtures/providers/<provider>/<cli-version>/`
  with `manifest.json` + `SOURCE.md` provenance. Seeded from the **real dsh
  0.2.2-rc.1 captures** only: the authentic 3-question batch frame (`api_key`
  free text — explicitly NOT relabelled secret — `config_format` single choice,
  `features` multi-select), `approval/request` + `approval/asked` +
  `approval/decided`, `todo/write`, `goal/change` and `goal/activation-changed`.
  Codex / Cursor ACP / Claude / Agy / MCP / Cursor argv have no real captured
  frame in this workspace, so they carry `PENDING.md` only: the replay test skips
  them and never promotes a hand-written schema example to a golden.
- `rust/crates/pharos-hitl/tests/provider_fixtures.rs` (normal gates) replays each golden through
  `map_question_inbound`/`map_approval_inbound` and
  `map_outbound`/`map_approval_outbound`, asserting the normalized contract and
  the exact native envelopes: dsh `{answers:[{id,selected,custom?}]}` /
  `{cancelled:true}` wrapped as `$events/result`
  `{clientId,eventId,outcome}` (via the real adapter helper), approval
  `allowed-once|rejected|cancelled` (no allow-always), no invented `decision` /
  `multiSelect` fields. Todo/goal frames are parse-locked until a mapper exists.
- Fixed while replaying the real frames: `map_approval_inbound` now normalizes
  the same forwarded dsh envelopes as questions, so a real waterfall
  `approval/request` keeps `toolName`/`reason`/`callId` instead of falling back
  to the method name; Claude `control_request` is deliberately left to the
  question path.
- Opt-in live regression: `scripts/provider-live-regression.sh`
  (`PHAROS_LIVE_REGRESSION=1`) starts `pharos serve` per installed provider,
  induces each supported dialog through the real API, answers it, verifies the
  `PHAROS_LIVE_OK` round-trip, records CLI version/date/evidence under
  `~/personal/pharos-msg-test/provider-live-regression/<date>/<provider>/`,
  updates the sidecar through the bless path and fails on a CLI version change
  (unless `PHAROS_LIVE_ALLOW_VERSION_BUMP=1`). Codex reuses the existing
  `codex_hitl_live` gate (`PHAROS_RUST_SESSION_HITL_LIVE=1`) rather than forking
  a conflicting one. **Not run in this turn** — supervisor runs E2E on the Mac
  mini; live cells remain honestly `no`.
- Verification on this box: `cargo fmt --all`, `cargo test -p pharos-hitl`
  (47 lib + 4 capabilities + 7 replay + 3 live-suite skip tests green),
  `cargo test -p pharos-http` (green), `cargo clippy -p pharos-hitl
  -p pharos-adapter-dsh --all-targets -- -D warnings` (clean). No heavy
  workspace build; full gates on the Mac mini.

## Round-6 addendum — real dsh `$events` mux (WS-DONE)

- `pharos-adapter-dsh/src/mux.rs` — real blocking WebSocket client for the dsh
  Gateway mux (`ws://127.0.0.1:{port}/api/remote.mux`), opened with the **same**
  `/connect` cookie → same Peer generation as the HTTP transport. Sends the
  captured open frame `{type:"open",streamId:<uuid>,endpoint:"$events",
  payload:{args:{}}}`, binds the first `$events` item
  `{type:"ready",clientId,host}` (never invented), keeps the socket for the
  Host lifetime (Ping→Pong via tungstenite), and runs in a background thread so
  the blocking HTTP transport stays unchanged.
- `DshSessionAdapter` now prefers live `waterfall` frames
  (`user-questions/request`, `approval/request`): the frame keeps the Host's
  `eventId`/`agentId`/`request` and is augmented with the bound generation
  `clientId` before it reaches the existing HITL mapper. The journal
  `session/page` poll stays as a cold path with `seen_native` dedupe.
- Mux `error`/`end`/socket-drop clears `event_client_id`, records
  `event_mux_error()`, and keeps cards retryable with an explicit reply error.
  A mux `cancel` (with `eventId`) withdraws the interaction: the not-yet-shown
  frame is dropped, `take_withdrawn_native()` reports the id so the web layer
  hides the card (`ApprovalWithdrawn` / `question.expired`), and any late
  answer is refused explicitly — no decision is invented.
- Answers still go over the already-correct HTTP
  `POST /api/$events/result` body `{clientId,eventId,outcome}` on the same
  Peer/cookie.
- Tests: `mux.rs` classifies the captured frames (open/ready/waterfall/cancel/
  error/end); `adapter.rs` runs a loopback mock Gateway (tungstenite) + mock
  Host HTTP that require the `/connect` cookie, assert the ready `clientId` is
  bound, and assert the captured `$events/result` args carry that `clientId` +
  the waterfall `eventId`; the no-ready case fails explicitly and posts nothing.
- Honest remaining limit: no automatic mux **reconnect** — a generation
  error/end requires a fresh Host/`/connect` generation (binding is cleared).
- Not run here: live E2E (supervisor runs it on the Mac mini); no heavy
  `cargo test`/crates.io on this offline box (gates run on the mini).

## What changed

### 1. Inline HITL UI (headline product requirement)
- **Approval takeover is gone.** `#dsh-approval-takeover` is removed from HTML,
  JS (`setTakeover`, `is-hidden-by-takeover`) and CSS; the standalone WebCanvas
  shell (`index.html`) and `workspace.html` both host only
  `#live-approval-slot.dsh-inline-hitl` inside the message stream. The composer
  seat is untouched and always visible/usable.
- **Question card** renders inline in the stream: single choice, multi-select
  checkboxes, free text, masked secret input (`type=password`, one-shot, never
  re-rendered/echoed), and simple multi-question forms with `n / m` pager,
  Back/Skip/Next/Submit. Answered state renders as a read-only card in the
  stream showing chosen labels (secret → `•••• provided` only), sourced from a
  redacted server snapshot.
- **Styling to measured dsh 0.2.2-rc.1 values** (`/workspace/pharos/2026-11-12_dsh-real/NOTES.md`):
  question card width 742, radius 20, `corner-shape: superellipse(1.5)` with
  `@supports` fallback, hairline+elevation shadow, header `20px 16px 0 24px`,
  free-text block 694×64 radius 16 fill `rgb(245,246,247)` focus
  `1px solid #4176e6`, option rows 718×42 radius 12 with measured selected
  border/fill, footer 36px with pager. Approval card radius 20,
  `1px solid #f7ad31`, `#fef5e7` strip + warm dark token equivalent,
  superellipse support, composer untouched.
- Light + dark from real `prefers-color-scheme` (existing `theme-light`/
  `is-dark` classes), not a dead `data-theme` attribute.
- Touched files under `webui/` (historical Session/dsh host UI; not `apps/web`).
  The Swift WebCanvas mirror under `Sources/` was removed 2026-11-29.

### 2. Contract (`pharos-api`)
- `QuestionOption`: `option_details` (provider option ids + descriptions, e.g.
  Cursor ACP `selectedOptionIds`), `allows_free_text`, `is_secret`,
  `input_kind()` (`SingleChoice`/`MultiSelect`/`FreeText`/`Secret`),
  `is_simple_form()` (n questions).
- `QuestionnaireAnswer` moved into the contract crate;
  `redact_questionnaire_answers` + `SECRET_ANSWER_PLACEHOLDER`.
- `QuestionAnswerDisposition` = Answered / Skipped / Cancelled / TimedOut.
- `ProviderHitlCapabilities` (`ApprovalCapabilities` + `QuestionCapabilities`)
  and `hitl_capabilities_for(provider)`, exposed in the additive `capabilities`
  field of `GET /api/v1/approvals`.
- `NativeQuestionRequest` (native id + method + payload + session) so adapters
  stay thin and need no HITL-store dependency.

### 3. Secret policy
- Secret answers are forwarded **only** on the provider's live reply.
- The durable store redacts after validation (`resolve_with`), so disk,
  idempotent replay, `state=resolved` snapshots, UI answered state and every
  read surface see `SECRET_ANSWER_PLACEHOLDER`, never plaintext. Tests assert
  the on-disk JSON and HTTP snapshot do not contain the dummy secret. UI card
  code has no console logging and clears secret drafts before dispatch.

### 4. Superset approval decisions
- `StoredDecision`: `allowedOnce`, `allowedSession`, `allowedAlways`,
  `rejected`, `cancelled`, `skipped`, offered-gated against
  `availableChoices`. UI buttons are strictly gated, so dsh hides allow-always
  (protocol only expresses allowed-once) and Codex keeps accept/decline.
- `map_approval_outbound(accepted, cancelled)` lets dsh/Cursor receive their
  distinct cancel vocabulary.

### 5. Provider mappers + adapter glue (real channels, no fakes)
- **Codex** (`adapter-codex`): stdio transport no longer auto-accepts
  `requestUserInput`/`requestApproval`; frames are deferred and the mapped reply
  is written as a JSON-RPC response on the real pipe. Question reply is
  `{answers:{"<id>":{"answers":[…]}}}` with **no** `decision`; Codex has no
  multi-select field and none is invented. `CodexHitlClient` reuses the mapper.
- **dsh** (`pharos-adapter-dsh`): extracts `user-questions/request` /
  `approval/request` frames from `session/page` journal records
  (`eventId`/`callId`/`clientId`); answers via the real
  `POST /api/$events/result` forwarded-event RPC. Missing correlation fails
  explicitly (card stays retryable) — never a fake success. List shape
  `{answers:[{id,selected,custom?}]}` / `{cancelled:true}`.
- **Cursor ACP**: `cursor/ask_question` (`allowMultiple`, replies by
  `selectedOptionIds` ids preserved via `option_details`,
  answered/skipped/cancelled), `cursor/create_plan`, and
  `session/request_permission`. The argv `agent --print` transport remains
  documented unsupported — a transport limitation, not provider-level.
- **Claude Code**: `AskUserQuestion` mapper; answers keyed by **question text**
  with comma-joined multi-select; MCP form-mode elicitation without secrets. No
  Claude crate exists, so no live delivery is claimed.
- **Antigravity (agy)**: ACP `session/request_permission` mapped and answered on
  the real stdio id; `session/elicitation` question path **gated off** (no
  captured live frame → no card, no outbound reply, capability false).
- **Cursor argv**: documented unsupported with file-level evidence (`cli.rs`),
  plus `cursor_argv_lacks_native_questions()`.
- Web answer path: `RealSessionService` drains native frames, normalizes them to
  `ApprovalRequired` events (persisted by the approval tap), keeps the
  `approval_id → (provider, NativeQuestionRequest, questions)` map, and on
  `POST /approval` maps the answer back and delivers through
  `SessionAdapter::respond_native_question`. Dispatch failure reverts the
  durable decision so the card is retryable.
- `AdapterSessionService::send_message` no longer holds the adapter lock for
  the whole turn: it waits in 250 ms slices so a question can be polled and
  answered mid-turn.
- `--session-adapter dsh` added to the web binary (isolated `dsh web` Host via
  `PHAROS_DSH_HOME` / `PHAROS_DSH_WORKSPACE`; vendor absence is a hard startup
  error).

### 6. Tests added/extended
- `provider_questions.rs`: 13 mapper tests (all kinds; Codex no-decision/no-multi;
  dsh form + skip/cancel; Cursor ACP ids/skip/cancel/permission/create_plan;
  Cursor argv unsupported; Claude question-text keys/comma-join; Agy gating;
  secret redaction; capability flags; auto-detect cross-claim).
- `approval_store.rs`: secret redacted before persistence (memory + disk);
  resolved listing.
- `decision.rs`: superset decision serialization + offered gating.
- `router.rs` / `approvals_api.rs`: `state=resolved` answered snapshot exposes
  answers but never a secret; unsupported states still 400.
- `real_session.rs`: new end-to-end unit test — adapter surfaces a Codex
  question → `ApprovalRequired` reaches the WS bus → answer mapped and the real
  native reply recorded (`answers.env.answers[0] == "prod"`), no duplicate reply
  on replay.
- `pharos-adapter-dsh/history.rs`: journal → question/approval frames.
- `pharos-adapter-agy`: permission surfaced; elicitation gated.
- `pharos-adapter-cursor`: argv transport has no channel.

## Support table (unit-tested vs live-verified)

Full matrix + evidence in `PROVIDER_SUPPORT.md` (repo root).

| Provider | Questions | Approvals | Unit-tested | Live-verified |
|---|---|---|---|---|
| Codex (app-server) | yes (single/free/secret/batch) | yes (accept/decline) | yes | no (mini) |
| dsh (web Host) | yes (single/multi/free/form) | yes (allowed-once/reject/cancel) | yes | no (mini; needs clientId correlation) |
| Cursor ACP | yes (single/multi, ids) | yes (permission/plan) | yes (mapper) | no (no ACP adapter wired) |
| Cursor argv | no | no | yes (evidence) | n/a |
| Claude Code | mapper (single/multi/free) | mapper (allow/deny) | yes | no (no crate) |
| Antigravity ACP | gated off (unverified) | yes (permission) | yes | no (no web shim) |
| MCP | contract/flags only | n/a | partial | n/a |

## Remaining gaps (honest)

1. **Separate question domain type/events/endpoint** (REPORT §4.1): questions
   still ride the shared pending-interaction store and `ApprovalRequired` /
   `/approval` endpoint. Dispositions and capability flags are carried, but the
   physical `Question*` type + `question.requested/resolved` events + own
   provider timeout are the next contract step.
2. **Durable NativeRef**: correlation is in-process on the adapter and does not
   survive a server restart.
3. **Typed amendments**: provider amendments stay in request `params`; no typed
   decision field yet.
4. **Live gates** (Mac mini): dsh needs `clientId` in a captured frame; Codex
   web approvals need `approvalPolicy = on-request`; Cursor ACP/Claude need
   adapter crates wired into the web binary.
5. **MCP form widgets** (bool/number/enum/array) are schema-mapped but not
   dedicated UI controls yet.
6. Full workspace compile / pixel-diff gates were not run on this box (no
   vendored crates offline; heavy builds prohibited). `cargo fmt --check` passes
   on every touched crate; JS is `node --check` clean; webui/WebCanvas copies
   are byte-identical.

## Round-5 handoff (STEER 5 — E2E-blocking HITL gaps)

Branch `rust/web-session-dshstyle`, base `c6f7fa8`. No history rewrite, no merge,
no push. Commits (one per step):

| Step | Commit | Subject |
|---|---|---|
| A1 | `c753899` | split questions into their own contract, store, events, endpoints |
| A2 | `6584942` | Codex live sessions request approvals unless mode is yolo |
| A3 | `45c86cc` | wire cursor-acp, claude, agy into the web session adapter roster |
| A4 | `a8ceab5` | dsh eventId/clientId correlation + real `$events/result` body |
| A5 | `cdb3e77` + `72e5521` | persist NativeRef on durable records + restart retry |
| docs/fixes | `7f12b89` + final follow-up | handoff/status docs, question exports, migration ordering |

A5 spans two commits: `cdb3e77` is the required persistence and `72e5521` is the
retry path that consumes the persisted correlation (same step, no history
rewrite). `7f12b89` is the docs/export commit and the final follow-up commit
fixes v1-migration ordering so it runs before the approval store is opened.

### Files touched (what to review on the mini)

- `pharos-api/src/lib.rs` — `NativeRef`/`Provider`/`Transport`, `QuestionRequest`
  /`Question`/`QuestionResponse`, `QuestionIntent`, `question.*` +
  `approval.expired` events, question routes, `native` on `ApprovalRequest`; the
  `accepted` outcome alias. `ApprovalKind::StructuredQuestionnaire` is retained
  for v1 deserialization only.
- `pharos-hitl/src/question_store.rs` (new) — durable question registry/store,
  provider-timeout expiry, secret redaction, v1 questionnaire migration.
- `pharos-hitl/src/provider_questions.rs` — mapper now emits `QuestionRequest`,
  builds `NativeRef` from real frame shapes (forwarded dsh item, journal record,
  Claude `control_request`), and maps replies back per provider.
- `pharos-hitl/src/codex_hitl.rs` — `PendingCodexRequest::{Approval,Question}`.
- `pharos-http/src/services/question.rs`, `questions.rs` (new) — question
  service + `POST .../questions/{requestId}/resolve`, `.../interactions`,
  `GET /api/v1/questions`; first-wins 409, expired 410, revert on dispatch.
- `pharos-http/src/services/real_session.rs` — two-family pending map, question
  events, real-channel question dispatch, NativeRef retry path.
- `pharos-http/src/services/adapter_shims.rs`, `claude_adapter.rs` (new),
  `real.rs` — `SessionAdapterChoice` roster and boxing.
- `pharos-adapter-cursor/src/acp.rs` (new) — bidirectional `agent acp` adapter.
- `pharos-adapter-dsh/src/{history,adapter}.rs` — correlation extraction and
  `$events/result` body.
- `adapter-codex/src/codex.rs` — `approvalPolicy` by mode.
- `pharos-protocol/src/lib.rs` — additive `AdapterKind::Claude`.
- `webui/` (historical Session/dsh host UI; Swift WebCanvas mirror removed) —
  `transport.js` question state/events/endpoint, `dsh-stream.js` question card
  for the new shape, `workspace.js` renders both families independently.

### Verification done on this box (no heavy builds by rule)

- `rustfmt --edition 2024` clean on every touched Rust file (syntax-parsed).
- `node --check` clean on all three touched JS files.
- Swift WebCanvas mirror gate retired with `Sources/` removal (2026-11-29).
- `cargo metadata --offline` validates the manifests; a type-check was attempted
  (`cargo check -p pharos-api --offline`) but the registry cache is incomplete
  (`itoa` missing), so compile/clippy/test gates must run on the Mac mini.
- Unit-shaped tests were added but not executed here: mapper (all providers +
  real dsh/Claude frame shapes), question store (reopen/NativeRef/first-wins/
  revert/timeout/secret/v1 migration), HTTP (both families pending, 409 replay,
  500→revert, native exposure), real_session (question dispatch + NativeRef
  retry), cursor ACP/Claude missing-binary and frame surfacing.

### Remaining gaps (honest)

1. **dsh `clientId`**: the authoritative source is the `$events` WebSocket
   `ready` frame; the current HTTP-only transport cannot open it. Journal
   record/context `clientId` is now extracted when present, and a transport can
   bind the ready frame via `observe_event_frame`/`bind_event_client_id`; absent
   that, the answer fails explicitly and the card stays retryable. This is the
   one dsh live-gate blocker.
2. **Live verification** of all providers is still pending on the mini; dsh
   also needs the `$events` stream, Claude needs the CLI installed, Cursor ACP
   envelopes beyond the documented payloads remain unverified (REPORT §5.1).
3. **Codex pending approvals after a process restart**: the NativeRef retry path
   rebuilds a request without the original tool input; Claude's `updatedInput`
   echo therefore falls back to the stored ref (fine for Codex/dsh/ACP ids,
   Claude question retry may need the full request payload persisted).
4. **MCP typed form widgets** remain schema-mapped only (unchanged from round 4).
5. No live E2E was started (supervisor task).

### E2E entry points for the supervisor

```
pharos-web --data-dir <dir> --session-adapter dsh       # dsh Host (needs $events clientId)
pharos serve --data-dir <dir> --session-adapter codex     # on-request approvals by default
pharos serve --data-dir <dir> --session-adapter cursor-acp
pharos serve --data-dir <dir> --session-adapter claude    # fails clearly while CLI is absent
pharos serve --data-dir <dir> --session-adapter agy
```

Hydration: `GET /api/v1/sessions/{id}/interactions` → `{approvals, questions}`.
Resolve: `POST .../approval` (approvals) vs
`POST .../questions/{requestId}/resolve` (questions, body
`{outcome:"accepted"|"skipped"|"cancelled"|"timedOut", answers, notes,
clientRequestId}`).
