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

- **Questions are a separate domain from approvals** (REPORT §4.1): dedicated
  `QuestionRequest` / `Question` / `QuestionResponse` types in `pharos-api`,
  their own durable store (`pending-questions.json`), events
  (`question.requested` / `question.resolved` / `question.pending` /
  `question.expired`) and resolve endpoint. `ApprovalKind::StructuredQuestionnaire`
  is kept only to deserialize pre-split v1 records and is migrated on load into
  the question store (migrated records have no native frame and are
  `answerable: false`).
- Each request carries a `NativeRef` with the exact provider correlation:
  JSON-RPC `nativeId`/method/thread/turn/item (Codex), ACP `optionId` (Cursor
  agy), dsh `eventId` + `clientId` + `callId`, SDK/Session ids. Nothing is
  invented; a migrated record is `Provider::Legacy`.
- `QuestionOption` remains the legacy/option metadata container: `options`
  (labels), `option_details` (provider option **ids** + descriptions, e.g.
  Cursor ACP `selectedOptionIds`), `is_multi_select`, `allows_free_text`,
  `is_secret`; new `Question` carries `prompt`, `header`, `detail`, `options`,
  `multi_select`, `allow_free_text`, `secret`, `required`.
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

Two independent answer paths (no faked delivery):

```
POST /api/v1/sessions/{id}/approval
  -> ApprovalService::resolve_with (validate, persist redacted)
  -> SessionService::resolve_approval_decision
  -> map_approval_outbound
  -> SessionAdapter::respond_native_question -> REAL vendor channel

POST /api/v1/sessions/{id}/questions/{requestId}/resolve
  -> QuestionService::resolve (validate, persist redacted, first-wins, 409/410)
  -> SessionService::resolve_question_answer
  -> map_outbound (QuestionRequest.native)
  -> SessionAdapter::respond_native_question -> REAL vendor channel
  (dispatch failure reverts the durable answer; the card stays retryable)
```

Pending interactions reach the UI via `GET /api/v1/sessions/{id}/interactions`
(`{approvals, questions}`), the additive `GET /api/v1/questions?state=pending`,
and WS `ClientEvent::ApprovalRequired` / `question.requested`. Both queues can
be pending at once (separate store namespaces); each card is anchored
independently. Answered state: `?state=resolved` on each family (secrets
omitted). Question expiry uses the provider's `timeout_ms` when present; the
45 minute HITL window is only a backstop.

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

### Round-5 implementation status

The web binary roster is `--session-adapter none|codex|dsh|cursor-acp|cursor|
claude|agy`. A missing vendor binary is always a hard startup error (never a
fake session). "live-verified" stays **no (mini)** for every provider until the
supervisor runs E2E on the Mac mini.

| Provider / transport | Questions | Approvals | Unit-tested | Live-verified |
|---|---|---|---|---|
| Codex app-server (JSON-RPC stdio) | yes: single/free/secret/batch | yes: accept/decline (`on-request` default) | yes | no (mini) |
| dsh web Host (`$events/result` + real `$events` mux) | yes: single/multi/free/form | yes: allowed-once/reject/cancel | yes | no (mini; the mux now binds the ready-frame `clientId`) |
| Cursor ACP (`agent acp`) | yes: single/multi, option ids, skip/cancel | yes: permission option ids + create_plan | yes (mapper + transport seam) | no (mini) |
| Cursor argv (`agent --print`) | no (transport has no channel) | no | yes (evidence) | n/a |
| Claude Code (CLI control protocol) | yes: single/multi/free, comma-joined | yes: allow/deny `PermissionResult` | yes (wire shape + adapter seam) | no (mini; no `claude` CLI installed) |
| Antigravity (agy ACP) | gated off (no captured question frame) | yes: `session/request_permission` | yes | no (mini) |
| MCP elicitation | form/url mapped, no secrets | — | mapper only | no |
| OpenCode | not wired (no adapter crate) | not wired | no | no |

Question answers never go through `ApprovalDecision`; approvals and questions
have separate stores, endpoints and event families and may be pending at once.

## Per-provider implementation

### Codex — `adapter-codex` (app-server JSON-RPC stdio) — **yes, unit-tested**
- Inbound: `item/tool/requestUserInput` (also accepted: `item/requestUserInput`).
- Reply: JSON-RPC response `{id, result:{answers:{"<question-id>":{"answers":["…"]}}}}`
  — **no `decision` field**; Codex has no multi-select field (never invented).
- Permission: `item/*/requestApproval` → `{decision:"accept"|"decline"}`.
- `StdioAppServer::answer_server_request` no longer auto-accepts: question and
  approval frames are deferred (`take_native_question_frames`) and written back
  (`write_native_reply`) on the real pipe. `CodexHitlClient` reuses the same
  mapper. `start_session` now sends `approvalPolicy = "on-request"` for every
  mode except the explicit `yolo` opt-out (previously hardcoded `never`, which
  suppressed permission frames). The user's global `~/.codex/config.toml` is
  never modified; HITL isolation uses CODEX_HOME / `-c` overrides.
- Tests: `pharos-hitl::provider_questions::codex_*`, `..._secret_*`,
  `codex_hitl` glue.

### DeepSeek Harness (dsh) — `pharos-adapter-dsh` (HTTP RPC + real `$events` mux WebSocket) — **yes, unit-tested**
- Inbound shapes understood (real captures, 2026-11-12): raw forwarded
  `$events` item (`{type:"item",value:{type:"waterfall",event,eventId,agentId,
  request}}`), journal record (`{type:"event",event:{...}}`), bare waterfall
  value, plus SDK `user-question/ask`; `approval/request` as permissions.
  Frames keep `eventId`/`callId`/`clientId` from every path the Host actually
  uses (top-level event, payload, `context`, forwarded envelope, `request`,
  `$events` ready frame).
- Reply is the **real gateway body** (`REMOTE_EVENT_RESULT_ENDPOINT`):
  `{clientId,eventId,outcome:{kind:"result",value:{answers:[{id,selected,
  custom?}]}}}`; a dismissed question is
  `{kind:"rejected",error:{name:"UserQuestionError",code:"ASK_CANCELLED"}}`.
  Approvals reply on the same channel with
  `{kind:"result",value:{outcome:"allowed-once"|"rejected"|"cancelled"}}`.
- dsh cannot express allow-always over the protocol: capability flag is `false`,
  so the card hides that button and `allowedAlways` is never sent.
- Correlation sources: the authoritative `clientId` is the `$events` stream
  opening `ready` frame (`{type:"ready",clientId,host}`). The adapter opens
  `ws://127.0.0.1:{port}/api/remote.mux` with the **same** `/connect` cookie
  (same Peer generation), sends the captured open frame
  (`{type:"open",streamId:<uuid>,endpoint:"$events",payload:{args:{}}}`, one
  socket for the Host lifetime, Ping→Pong handled by tungstenite), binds the
  ready-frame id, and prefers live (blocking, background-thread) `waterfall`
  frames (`user-questions/request`, `approval/request`) which it augments with
  that bound `clientId` + the real `eventId`/`agentId`. It never invents an id:
  if the mux/ready frame is unavailable the reply fails explicitly (card stays
  retryable); journal records carrying `clientId`/`context.clientId` remain the
  cold-path fallback.
- A mux `{type:"error"}` / `{type:"end"}` / socket drop clears the bound
  generation and surfaces the reason. A withdrawn interaction (mux `cancel`
  carrying `eventId`) removes the pending card (`ApprovalWithdrawn` /
  `question.expired`) and is never answered with an invented decision.

### Cursor — two transports, **not one provider-level "no"**
- **ACP** (`agent acp`, JSON-RPC stdio): `cursor/ask_question` (blocking,
  `allowMultiple`, answers `{outcome:{outcome:"answered",answers:[{questionId,
  selectedOptionIds:[id]}]}}`; `skipped`/`cancelled`), `cursor/create_plan`
  (plan approval) and `session/request_permission`
  (`{outcome:"selected",optionId}` / `{outcome:"cancelled"}`). Mapped + tested
  (`provider_questions::cursor_acp_*`). Option **ids** are preserved in
  `Question::options` / `option_details`; replies never send labels where ids
  are required. **Wired into the web binary** as `--session-adapter cursor-acp`
  (`pharos-adapter-cursor::CursorAcpSessionAdapter` spawns `agent acp`; the
  mapper/delivery uses the real JSON-RPC id). Envelope details beyond the
  documented payloads remain unverified (REPORT §5.1); a missing binary is a
  hard startup error.
- **argv** (`agent --print --mode ask`): no request/reply channel. Evidence:
  `pharos-adapter-cursor/src/cli.rs`; `cursor_argv_lacks_native_questions()`.
  Capability flags all `false`; documented as a transport limitation. Exposed as
  the separate `--session-adapter cursor` choice; it never advertises HITL.

### Claude Code — CLI control protocol — **yes, unit-tested; live CLI not installed**
- Real wire: `{type:"control_request", request_id, request:{subtype:
  "can_use_tool", tool_name:"AskUserQuestion", input:{questions}}}` and reply
  `control_response` with a genuine `PermissionResult`
  (`{behavior:"allow", updatedInput:{questions, answers:{<question text>: ...}}}`,
  multi-select comma-joined; `{behavior:"deny", message}` for dismiss).
- Thin `ClaudeCliAdapter` (in `pharos-http::services`) spawns the CLI in its
  documented headless streaming mode (`--print --verbose --input-format
  stream-json --output-format stream-json`), surfaces control requests, and
  writes real control responses. Wired as `--session-adapter claude`.
- The mini has **no `claude` binary installed**: `connect()` returns an explicit
  error (never a fake session); set `PHAROS_CLAUDE_BIN` when the CLI appears.
  Live delivery is therefore not verified yet.

### Antigravity (agy) — ACP permissions **yes**, questions **gated off**
- `session/request_permission` → permission card; reply written on the ACP stdio
  channel with the provider's original id (`AcpTransport::respond`).
- `session/elicitation` / `elicitation/create` question path is **not shipped**:
  no captured live frame, so `map_inbound` returns `None`, `map_outbound`
  returns an explicit error, and `native_frame_from_message` only surfaces
  `session/request_permission`. Capability `questions.* = false`.
- The agy crate has a mirrored `SessionAdapter` trait; the web binary boxes it
  through `pharos-http::services::AgyAdapterShim` (`--session-adapter agy`).
  Question elicitation stays gated off.

### Cursor argv / unsupported summary
- No questions, no approvals over argv. Asserted by `cursor::no_native_question_or_approval_channel`.

## Remaining gaps (honest, not shipped as if done)

1. ~~Separate question domain type/events/endpoints.~~ **Done (round 5).**
   Questions have their own `QuestionRequest`/`Question`/`QuestionResponse`
   types, `question.*` events, `POST .../questions/{requestId}/resolve` and
   `GET .../interactions`; `ApprovalKind::StructuredQuestionnaire` is v1-only and
   migrated on load into `pending-questions.json`. Approvals keep
   `approval.*` events and `POST .../approval` unchanged.
2. **NativeRef** is embedded on every `ApprovalRequest` and `QuestionRequest` and
   on both durable record families; an approval/question reply carries
   `nativeId`/method/thread/turn/item, ACP `optionId`, or dsh
   `eventId`/`clientId`/`callId`. A migrated v1 record is `Provider::Legacy`
   and `answerable: false` (never re-emitted). The dsh `$events` mux is now a
   real blocking WebSocket client (`pharos-adapter-dsh/src/mux.rs`), so the
   ready-frame `clientId` is bound live; when the generation is unavailable the
   adapter returns an explicit error and the card stays retryable (the exact
   captured frame shapes and the `$events/result` body are unit-tested against a
   loopback Gateway mock). Remaining honest limit: **reconnect** — an error/end
   clears the binding and the socket is not re-opened automatically.
3. **Amendments** are preserved in the request `params` and sent back unmodified
   for providers that accept the mapped accept/deny reply, but there is no typed
   `Amendment` in the decision yet.
4. **Live verification**: dsh answers now use the real `$events` mux binding
   (unit-tested against a loopback Gateway mock; live gate still on the mini);
   Codex web approval frames now default to `approvalPolicy = on-request`
   (unit-tested); Cursor ACP / Claude / agy adapters are wired into the web
   binary (unit-tested at the mapper/transport seam; live gate still on mini).
   The web binary roster is `none|codex|dsh|cursor-acp|cursor|claude|agy`; a
   missing vendor binary is always a hard startup error, never a fake session.
5. **Form field types** (MCP bool/number/enum/array) are represented via schema
   enums/arrays textually; no dedicated typed form widgets yet.

## Test map

- `pharos-hitl/src/provider_questions.rs` — mapper tests for the dedicated
  question family: Codex (no decision / no multi), dsh (form, skip/cancel, real
  forwarded `$events` envelope + ready-frame `clientId` correlation), Cursor ACP
  (option ids, skip/cancel, permission, create_plan), Cursor argv unsupported,
  Claude real `control_request` → `PermissionResult`, Agy gating, secret
  redaction, capability flags, auto-detect cross-claim.
- `pharos-hitl/src/question_store.rs` — reopen with `NativeRef`, first-wins,
  revert-on-dispatch-failure, provider `timeout_ms` expiry, 45m backstop,
  secret redaction on disk, v1 `StructuredQuestionnaire` migration.
- `pharos-http/src/router.rs` — both families pending at once, question resolve
  is not an approval decision, replay `409 alreadyResolved`, dispatch failure
  revert; `src/services/question.rs` — first-wins in-memory snapshot.
- `pharos-hitl/src/approval_store.rs` — secret answers redacted before
  persistence (memory + disk), resolved listing, `NativeRef` persisted on the
  durable record and surviving a restart-style reopen.
- `pharos-hitl/src/decision.rs` — superset decisions serialize + offered gating.
- `pharos-http/src/router.rs` — resolved snapshot exposes answers but never a
  secret; replay idempotence.
- `pharos-adapter-dsh/src/history.rs` — journal → question/approval frames.
- `pharos-adapter-dsh/src/mux.rs` — real Gateway mux client: captured open
  frame, ready/waterfall/cancel/error/end classification, foreign-stream/emit
  ignored.
- `pharos-adapter-dsh/src/adapter.rs` — loopback mock Host: the mux requires
  the same `/connect` cookie, the ready `clientId` is bound, the answer's HTTP
  `$events/result` args carry that id + the waterfall `eventId`, and a missing
  ready frame fails explicitly without inventing an id or posting.
- `pharos-http/src/services/real_session.rs` — withdrawn native ids hide the
  pending card without a synthesized decision.
- `pharos-adapter-agy/src/agy.rs` — permission frame surfaced; elicitation gated.
- `pharos-adapter-cursor/src/cursor.rs` — argv transport has no channel.
- `pharos-http/src/services/real_session.rs` — drain/normalize + real-channel
  answer routing (mapper + adapter tests; live gate on the mini).
