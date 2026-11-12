# Provider support — agent-initiated questions & permission approvals

Round 4 (`rust/web-session-dshstyle`). Pharos's contract is the **union** of
provider capabilities: every provider maps to/from its own native format for
what it actually has, capability flags tell the UI what to show, and nothing
unsupported is faked on the wire.

Status legend: **yes** (implemented + unit-tested) · **unverified** (mapper
exists, no captured live frame — not shipped as a live path) · **no** (documented
unsupported with file-level evidence). "live-verified" is marked separately;
full live gates for Codex/dsh/Antigravity/Claude run on the Mac mini.

## Normalized contract (`pharos-api`)

- **Questions** (separate from approvals): `ApprovalKind::StructuredQuestionnaire`
  is the current transport shape; `QuestionOption` carries `options` (labels),
  `option_details` (provider option **ids** + descriptions, e.g. Cursor ACP
  `selectedOptionIds`), `is_multi_select`, `allows_free_text`, `is_secret`.
  `QuestionInputKind` = `SingleChoice` / `MultiSelect` / `FreeText` / `Secret`;
  `questions.len() > 1` is a simple form (pager 1/n).
- **Answer outcomes**: `QuestionAnswerDisposition` = `Answered` / `Skipped` /
  `Cancelled` / `TimedOut`. Skip/cancel/timed-out are representable and never
  mapped onto "denied permission".
- **Approval decisions** (superset): `allowedOnce`, `allowedSession`,
  `allowedAlways`, `rejected` (deny), `cancelled`; the UI shows a button only
  when the request's `availableChoices` / provider capability flags include it.
  Provider amendments are carried on the request (`params`) and never dropped;
  amendment mapping into decisions is a remaining gap (see below).
- **Capabilities**: `ProviderHitlCapabilities` → `ApprovalCapabilities` +
  `QuestionCapabilities` (`hitl_capabilities_for(provider)`), returned by
  `GET /api/v1/approvals` in the additive `capabilities` field.
- **Secrets**: a secret answer is forwarded **only** to the provider's live
  reply; persistence, web snapshots, idempotent replay, UI answered-state and
  logs only ever see `SECRET_ANSWER_PLACEHOLDER` (`redact_questionnaire_answers`).

Answer path (no faked delivery):

```
POST /api/v1/sessions/{id}/approval
  -> ApprovalService::resolve_with (validate, persist redacted)
  -> SessionService::resolve_approval_decision
  -> RealSessionService: deferred NativeQuestionRequest + QuestionProvider
  -> map_outbound / map_approval_outbound
  -> SessionAdapter::respond_native_question -> REAL vendor channel
  (dispatch failure reverts the durable decision; the card stays retryable)
```

Pending questions reach the UI as `GET /api/v1/approvals?state=pending` plus WS
`ClientEvent::ApprovalRequired`; a per-adapter poller drains native frames.
Answered state: `GET /api/v1/approvals?state=resolved` (secrets omitted).

## Capability matrix (flags)

Union flags from `ProviderHitlCapabilities`; `—` = not a question provider.

| Provider | A: once | A: session | A: always | A: deny | A: cancel | A: amendments | Q: single | Q: multi | Q: free/other | Q: secret | Q: form | Q: batch | Q: plan-review | Q: timeout | Q: skip | option ids/preview/desc |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| **Codex** (`item/tool/requestUserInput`, app-server) | yes | no | no | yes | no | yes (execpolicy/network) | yes | **no** | yes (`isOther`) | **yes** (`isSecret`) | no | yes | no | yes (`isBlocking`) | yes | desc yes, preview no |
| **dsh** (waterfall `user-questions/request`, SDK `user-question/ask`) | yes | no | **no** (protocol only `allowed-once`) | yes | yes | no | yes | yes | yes (`custom`) | **no** | no | yes | yes (intent) | yes (`askTimed`) | yes | desc yes, preview no |
| **Cursor ACP** (`cursor/ask_question`, `cursor/create_plan`, `session/request_permission`) | yes | no | yes (agent-owned scope) | yes (`reject-once`) | yes | no | yes | yes (`allowMultiple`) | unverified (no documented ACP field) | **no** | no | yes | yes (`create_plan` approval) | no | yes (`skipped`) | **ids yes** (`selectedOptionIds`), desc no |
| **Cursor argv** (`agent --print`) | no | no | no | no | no | no | no | no | no | no | no | no | no | no | no | transport has no request/reply channel (`cli.rs` argv construction) |
| **Claude Code** (`AskUserQuestion` via `canUseTool`) | yes | yes (`PermissionUpdate` destination) | yes | yes | yes (`interrupt`) | yes (`updatedPermissions`) | yes | yes (comma-joined) | yes (Other) | **no** | no | yes (1–4) | no (`ExitPlanMode` is a separate tool) | yes (CLI `askUserQuestionTimeout`; SDK host unverified) | yes | desc yes, preview yes (opt-in) |
| **Antigravity (agy)** ACP | yes | no | unverified | yes | yes | no | **unverified** (gated off) | unverified | unverified | no | unverified | unverified | unverified | unverified | unverified | unverified |
| **MCP elicitation** | — | — | — | — | — | — | yes | yes | yes | **no** (URL mode only) | yes (bool/number/enum/array) | no | no | no | no | enum ids yes, desc yes |

A = approvals, Q = questions. "no" cells are enforced by the mapper (flags are
sanitized: e.g. Codex questions never gain `is_multi_select`, and only Codex
questions keep `is_secret`).

## Per-provider implementation

### Codex — `adapter-codex` (app-server JSON-RPC stdio) — **yes, unit-tested**
- Inbound: `item/tool/requestUserInput` (also accepted: `item/requestUserInput`).
- Reply: JSON-RPC response `{id, result:{answers:{"<question-id>":{"answers":["…"]}}}}`
  — **no `decision` field**; Codex has no multi-select field (never invented).
- Permission: `item/*/requestApproval` → `{decision:"accept"|"decline"}`.
- `StdioAppServer::answer_server_request` no longer auto-accepts: question and
  approval frames are deferred (`take_native_question_frames`) and written back
  (`write_native_reply`) on the real pipe. `CodexHitlClient` reuses the same
  mapper. Live web sessions still start with `approvalPolicy = "never"`
  (pre-existing); question frames are unaffected.
- Tests: `pharos-hitl::provider_questions::codex_*`, `..._secret_*`,
  `codex_hitl` glue.

### DeepSeek Harness (dsh) — `pharos-adapter-dsh` (HTTP RPC to `dsh web`) — **yes, unit-tested**
- Inbound: waterfall `user-questions/request` (SDK `user-question/ask` accepted);
  `approval/request` as permissions. Frames extracted from `session/page`
  journal records with `eventId`/`callId`/`clientId` when exposed.
- Reply: `{answers:[{id, selected:[label], custom?}]}` or `{cancelled:true}`;
  approvals `{outcome:"allowed-once"|"rejected"|"cancelled"}`. Sent on the real
  `POST /api/$events/result` forwarded-event RPC (matches
  `@deepseek-ai/dsh-api-gateway` `REMOTE_EVENT_RESULT_ENDPOINT`).
- dsh cannot express allow-always over the protocol: capability flag is `false`,
  so the card hides that button and `allowedAlways` is never sent.
- Gap: journal records do not always expose `clientId`; when the correlation is
  missing the adapter returns an explicit error (card stays retryable), never a
  fake success. Capturing one real frame with `clientId` is the next step.

### Cursor — two transports, **not one provider-level "no"**
- **ACP** (`agent acp`, JSON-RPC stdio): `cursor/ask_question` (blocking,
  `allowMultiple`, answers `{outcome:{outcome:"answered",answers:[{questionId,
  selectedOptionIds:[id]}]}}`; `skipped`/`cancelled`), `cursor/create_plan`
  (plan approval) and `session/request_permission`
  (`{outcome:"selected",optionId}` / `{outcome:"cancelled"}`). Mapped + tested
  (`provider_questions::cursor_acp_*`). Option **ids** are preserved in
  `QuestionOption::option_details`; replies never send labels where ids are
  required. No adapter crate in this workspace drives ACP yet (transport seam +
  mapper are ready; `pharos-adapter-cursor` is argv-only today).
- **argv** (`agent --print --mode ask`): no request/reply channel. Evidence:
  `pharos-adapter-cursor/src/cli.rs`; `cursor_argv_lacks_native_questions()`.
  Capability flags all `false`; documented as a transport limitation.

### Claude Code — mapper only — **yes, unit-tested (no crate)**
- `AskUserQuestion` tool input; answers are keyed by **question text** and
  multi-select is one **comma-joined string** (array accepted on input).
  No secret flag. MCP form-mode elicitation is mapped with the schema helper and
  never yields a secret field. No Claude adapter crate exists in this workspace,
  so nothing claims live delivery (a thin adapter can reuse the mapper).

### Antigravity (agy) — ACP permissions **yes**, questions **gated off**
- `session/request_permission` → permission card; reply written on the ACP stdio
  channel with the provider's original id (`AcpTransport::respond`).
- `session/elicitation` / `elicitation/create` question path is **not shipped**:
  no captured live frame, so `map_inbound` returns `None`, `map_outbound`
  returns an explicit error, and `native_frame_from_message` only surfaces
  `session/request_permission`. Capability `questions.* = false`.
- The agy crate has a mirrored `SessionAdapter` trait, so the web binary's
  shared adapter composition (`none|codex|dsh`) cannot box it without a shim;
  adapter-level seam + tests are in place.

### Cursor argv / unsupported summary
- No questions, no approvals over argv. Asserted by `cursor::no_native_question_or_approval_channel`.

## Remaining gaps (honest, not shipped as if done)

1. **Separate question domain type/events/endpoints.** Questions still ride the
   shared pending-interaction store and `ApprovalKind::StructuredQuestionnaire`
   transport shape (events: `ApprovalRequired`/`ApprovalResolved`, endpoint
   `/sessions/{id}/approval`). The report recommends a separate `Question*`
   type, `question.requested/resolved` events and resolve endpoint with
   provider-owned timeouts. The disposition vocabulary and skip/cancel semantics
   are already carried; the physical split is the next contract step.
2. **NativeRef** is not embedded on `ApprovalRequest`; correlation lives in the
   adapter's `NativeQuestionRequest` (`native_id`/method/session) in-process. It
   is not yet durable across a restart.
3. **Amendments** are preserved in the request `params` and sent back unmodified
   for providers that accept the mapped accept/deny reply, but there is no typed
   `Amendment` in the decision yet.
4. **Live verification**: dsh answers depend on the Host exposing `clientId`;
   Codex web approval frames need `approvalPolicy = on-request`; Cursor ACP /
   Claude need adapter crates wired into the web binary. All are unit-tested at
   the mapper/transport seam.
5. **Form field types** (MCP bool/number/enum/array) are represented via schema
   enums/arrays textually; no dedicated typed form widgets yet.

## Test map

- `pharos-hitl/src/provider_questions.rs` — 13 mapper tests across five kinds,
  Codex (no decision / no multi), dsh (form, skip/cancel), Cursor ACP (option
  ids, skip/cancel, permission, create_plan), Cursor argv unsupported, Claude
  (question-text keys, comma-joined multi), Agy gating, secret redaction,
  capability flags, auto-detect cross-claim.
- `pharos-hitl/src/approval_store.rs` — secret answers redacted before
  persistence (memory + disk), resolved listing.
- `pharos-hitl/src/decision.rs` — superset decisions serialize + offered gating.
- `pharos-http/src/router.rs` — resolved snapshot exposes answers but never a
  secret; replay idempotence.
- `pharos-adapter-dsh/src/history.rs` — journal → question/approval frames.
- `pharos-adapter-agy/src/agy.rs` — permission frame surfaced; elicitation gated.
- `pharos-adapter-cursor/src/cursor.rs` — argv transport has no channel.
- `pharos-http/src/services/real_session.rs` — drain/normalize + real-channel
  answer routing (mapper + adapter tests; live gate on the mini).
