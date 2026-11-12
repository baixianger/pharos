# Round-4 implementation notes — Pharos web dsh-style HITL

> Path note: the brief asked for this file at
> `/workspace/pharos/2026-11-12_dsh-real/IMPLEMENTATION_NOTES.md`, but the
> session sandbox (workspace-write, approvals disabled) denies writes outside
> `/workspace/pharos/2026-11-12_r4`. It therefore lives at the repo root and a
> copy was placed at `/tmp/IMPLEMENTATION_NOTES.md` for the supervisor.

Branch: `rust/web-session-dshstyle` (no push, no history rewrite).
Checkout: `/workspace/pharos/2026-11-12_r4`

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
- `webui/` and `Sources/Pharos/Resources/WebCanvas/` are byte-identical for all
  touched files (verified with `cmp`).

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
