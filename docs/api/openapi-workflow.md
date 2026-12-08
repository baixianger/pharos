---
summary: Rust exporters own the OpenAPI snapshots; validate drift and breaking changes against the exact event baseline before release.
---

# OpenAPI workflow

Rust exporters in `rust/crates/pharos-api` are the source of truth. Committed snapshots live in `contracts/openapi/`. Generated clients (Swift / TypeScript) must consume those snapshots — do not hand-write wire DTOs.

## Commands

| Command | Purpose |
| --- | --- |
| `Scripts/export_openapi.sh` | Regenerate `contracts/openapi/{current,protected,server,node,node-protected}.json` (sorted keys). |
| `Scripts/export_openapi.sh --check` | Exit non-zero if committed files differ. Message: run export and commit. |
| `Scripts/ci_openapi_gate.sh` | Drift check + incomplete ratchet + `Tests.Contracts.test_openapi`. |
| `Scripts/lint_openapi.sh` | Spectral lint (`contracts/openapi/.spectral.yaml`). Errors fail; warnings OK until coverage=complete. |
| `Scripts/check_openapi_breaking.sh` | `oasdiff breaking` vs `OPENAPI_BASE_REF`; CI uses the PR base SHA or the push event's previous SHA. A baseline equal to HEAD is rejected. |
| `Scripts/install_openapi_git_hooks.sh` | Opt-in pre-commit (and `--with-pre-push`) hook. |

## Add or change an endpoint

1. Implement the axum handler (Node: `pharos-http`; Server: `pharos-server-http`).
2. Document it in the hand-built OpenAPI installer for that surface (`rust/crates/pharos-api/src/openapi*.rs` or `src/openapi/*.rs`). Prefer `$ref` component schemas; set `x-pharos-schema-status: complete` when request + all success responses have typed `content` schemas.
3. Keep `operationId` stable (verbNoun camelCase, unique) — Swift generator turns these into method names.
4. Do **not** put JSON Schema `not` on parameters (swift-openapi-generator 1.14 drops them). Prefer `pattern` / length. Finalize strips residual `not`.
5. Run `Scripts/export_openapi.sh` and commit the changed `contracts/openapi/*.json`.
6. If incomplete count drops, lower `contracts/openapi/incomplete-baseline.json` ceilings in the same commit.
7. Breaking wire changes need PR label `openapi-breaking-ok` or commit trailer `OpenAPI-Breaking: ok`, and bump `CONTRACTS_VERSION` / `info.version`.

## Input capability migration (0.9.0)

Contract 0.9.0 records three deliberate response expansions: Session input fields may report `scope: "session"`; Server errors may report `unsupportedOperation`; and a Super Agent input configuration may include up to 33 advertised model choices instead of an always-empty list. The existing runtime changes require this contract bump even though request routes and required request fields remain unchanged.

Regenerate clients from these snapshots before enabling the new controls. Clients must treat unsupported or unknown scope/error values conservatively and consume the returned model list instead of assuming it is empty. `session` describes the owning provider's configuration scope; it does not grant write capability. `unsupportedOperation` is a failed/unsupported operation, never permission to replay a request through another route. A nonempty model catalog is not proof that PostgreSQL model selection or reasoning-effort controls are supported. These limits continue to follow the actual Server/Node capabilities.

The protocol's separately versioned transport envelopes and agent-runtime integer version are unchanged. This API contract version does not publish an application release or deploy a service.

## Session capability migration (0.8.0)

This revision intentionally expands the delivery-options response enum with `dormant` and marks the Session config PATCH JSON body as required. The latter documents the existing handler requirement; callers must send an object rather than an empty body. Regenerate clients from the committed snapshots and handle unknown response modes conservatively.

`dormant` is an available explicit recovery choice, not proof of ownership and not an instruction to send. Ask for the documented on-request/read-only policy consent, then use `messages/live` with `resumeSourceBound: true` and a request ID. The default live route never revives a Session. Source-bound identities and saved aliases cannot use generic recovery to bypass verification. A `not_dispatched` receipt proves this request was not sent; preserve its draft. Other nonterminal/unknown receipts do not permit retry or a switch to queue.

Optional `inputConfig` distinguishes effective/pending choices and writable fields; `nativeCommands` is a current per-session advertisement (missing means unknown, empty means none). Commands use `commands/native`, never an ordinary prompt fallback. Older remote peers that lack the typed action remain unsupported. Upgrade the owning Node before exposing these controls; a new snapshot does not establish deployed support.

The private Super Agent run `stream` endpoint sends `partial` snapshots, `reset` and `terminal`. Reconnect only reads the same authenticated run; final authoritative messages come from the normal message/run routes. Older Servers may lack streaming, in which case retain read-only polling. The SQLite Super Agent implementation can select an advertised allowed model for the next run; PostgreSQL selection and reasoning effort remain unsupported unless the Server explicitly reports support. These changes do not require a change to the Session creation request introduced in0.7.0.

## Optional presentation and input fields

`displayName` and message `author` are optional presentation data where their schema permits them. Preserve the stable principal, membership and provider identities for authorization and routing; a display name is not an identity. Handle absent fields and older peers without inventing names.

`modelSelection` on a Super Agent message selects an allowed model for that run where supported. The Server validates the model against its actual allowed set; an OpenAPI field alone does not establish a deployed backend capability. SQLite currently supports next-run selection; PostgreSQL and effort controls remain separate, unsupported paths until implemented and verified.

Session `inputConfig.supportsCombinedModelAndEffort` defaults to false. Only send a combined update if it is explicitly true and both specific fields are writable and accept the requested choices. Missing capability means unsupported or unknown, not permission to guess; effective and pending values may differ. Display provider-specific controls only from the owning Node's actual advertisement.

`NodeReceiptTurnPart.toolCall.subagent` is optional observed collaboration metadata: optional `parentNativeSessionId`, and `children` containing actual `nativeSessionId` plus optional provider-reported `status`/`message`. Absence remains valid for older persisted turns and peers. It does not add a new part tag or authorize actions on a child. Parent tool-call completion must not be interpreted as child completion. See [Session execution events](../providers/session-event-model.md#reported-subagents).

## Session creation contract

Contract version 0.7.0 shares one request shape across Node and Server-routed creation. Canonical fields are `workspacePath` and `provider`; `projectPath` and `agentType` remain accepted aliases. Duplicate aliases and unknown fields are rejected. A worktree target requires `repo` and an explicit destination `path`; the Node creates the Git worktree. If both `workspacePath` and a target path are supplied, they must agree.

The owner Node supplies `GET /api/v1/hosts/{hostId}/agents`, `/fs` and `/worktrees` for its local host. The Server dispatches remote creation to the selected Node, where final filesystem and policy checks run. Upgrade Nodes before the Server: Node 2.0.2 does not support this contract. Request schema completion does not make an incompletely documented response complete.

## iOS coordination

Read `docs/ios/api-requests.md` before each OpenAPI pass; treat entries as the backlog. Mark ops complete in the Rust builders; do not invent client-side wire types for incomplete ops.

## Runtime docs

- Node already serves `/openapi.json` (bare or protected profile).
- Server: mount `pharos_server_http::openapi_docs::openapi_docs_router()` for `/openapi.json` and `/docs` (Scalar).

## Utoipa migration (later)

Preferred end state: `utoipa` 5 + `utoipa-axum` so handlers and the spec cannot diverge. Migrate tag by tag while keeping hand-built installers for unmigrated ops. Until then, hand-fill typed schemas for client-needed ops first.
