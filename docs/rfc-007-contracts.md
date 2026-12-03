---
summary: Contract0.6.0 exposes unmeasured model usage as null and denies legacy Chat replica sync in the product daemon; scoped Chat and durable Session receipts retain their formats.
---

# RFC-007 Contracts

## Current contract — 0.6.0

The shared `CONTRACTS_VERSION` and exported `info.version` are `0.6.0`. Server monthly model usage returns `null` for unmeasured runs and token totals instead of fabricating zero; consumers must allow nullable counters. Quota `turns` remain numeric reservations for metered calls.

The combined product daemon uses a scoped ReplicaHandle: legacy replica pull/push is refused even for paired peers. Pairing alone grants no Chat data access. Existing owner-qualified, capability-scoped Chat operations and Session receipt formats are unchanged. The standalone legacy replica library remains available to explicit legacy tools and tests; it is not the product Chat transport.

Session relay `notDispatched` and private SuperAgent `notAccepted` failures explicitly prove pre-submission refusal. Clients preserve drafts and allow a new attempt; missing receipts after timeouts remain uncertain.

## Historical patch — 0.2.4

RPC/API crate versions and `CONTRACTS_VERSION` are `0.2.4`. `host.chat.member.v1` adds `PrepareWake`, gated by the additional `host-chat-wake-stage-v1` capability. The receiver maps the authenticated transport endpoint to exactly one registered source device; caller-provided source IDs cannot override that map. Ambiguous paired device/endpoint aliases fail ordinary startup before listening.

Staging writes a private per-attempt member capability file on the local Session owner and returns local callback paths. It does not execute a provider, create a Chat replica, grant new source permissions or accept a caller-chosen filesystem path. The source then sends only the triggering message and scoped CLI callback instructions through the existing owner-qualified Session action v2, using its durable action ledger and stable attempt key. Session result v1 and receipt schema1 are unchanged. Missing staging support fails before provider execution; uncertain sends are retained without automatic replay. Context remains on-demand through the existing scoped relay, with no automatic history injection.

Both backends must support the new capability for remote Chat wakes. Existing scoped read/reply operations keep their contracts. Native TCP/Iroh fixture acceptance uses two endpoints on one Mac and a fake provider; physical real-provider Chat callbacks remain a separate gate.

## Previous patch — 0.2.3

RPC/API crate versions and `CONTRACTS_VERSION` are `0.2.3`. The existing paired transport adds the closed `host.chat.member.v1` operation and negotiated `host-chat-member-v1` capability. Requests carry an exact owner, Channel/Thread destination and scoped member capability. Supported operations are describe, messages, Thread context and member reply. Pairing never grants Chat rights; a read grant cannot write, bind or wake. Parent/sibling/revoked capabilities are checked against the owning Chat store, and replies use its existing transactional authorization and idempotency rules. Neither histories nor provider credentials are automatically transferred.

The HTTP relay is `/api/v1/peer-chat/{ownerId}/channels/{channelId}` with optional `/threads/{threadId}`, GET describe/messages/context and POST reply. Context is child-only. Every relay request requires `X-Pharos-Member-Token`; a local owner credential is insufficient. The relay accepts only a registered paired owner, negotiates the capability before submission, validates the returned owner/scope, and never retries or falls back locally. Errors after submission may have an unknown outcome; use the same logical reply key for reconciliation. The origin executes the same Chat domain methods as its local API. There is no general HTTP proxy or retired Runtime collaboration envelope.

`ReplyChatMessageRequest` and `ThreadContextQuery` now live in `pharos-protocol::chat`; `pharos-api::chat` re-exports them with unchanged JSON fields. Receipt schema/result v1, Session mutation request v2 and existing Chat formats remain unchanged. Remote wake delivery is still a separate incomplete requirement.

## Previous patch — 0.2.2

RPC/API crate versions and `CONTRACTS_VERSION` are0.2.2. The API still re-exports protocol's version. Session mutation callers require an authenticated hello identifying the requested owner/service/protocol plus both `host-session-action-v2` and `host-session-durable-actions-v1`. The owning `ReplicaHandle` advertises these only when a Session handler and its durable receipt ledger are composed. This promise covers Host Session actions, not native Runtime delivery or Channel/Thread authorization.

`HostSessionActionRequest.payloadVersion` is now2; a v1-only Rust owner rejects it before dispatch, including a downgrade between hello and mutation. New receivers also reject legacy action requests. There is no silent downgrade or resend as v1. Results remain `ACTION_RESPONSE_VERSION=1`, so completed schema1 receipts stay readable; the frozen receipt test reads the old stored result using a current v2 request. Query payloads stayv1, the outer `host.session.action.v1` RPC identifier stays the same, and chat schema3/receipt schema1/Session surfacev1 are unchanged. This deliberately separates wire admission from persisted result format.

| Combination | Behavior |
|---|---|
| New caller / new owner | Negotiated durable v2 actions; original effect replayed by stable key. |
| New caller / v1-only owner | No mutation after an unsupported hello; no automatic fallback to v1. |
| Owner downgrades after hello | The v2 request is rejected by the v1 validator before mutation. |
| Old caller / new owner | Legacy action body is rejected; upgrade the calling backend. |
| Existing v1 receipt result / new caller | Result remains readable and retains original Turn/Session identity. |
| Older typed config / new reader | Read-only configuration remains readable; unusable stop/revive/lifecycle flags are cleared. |

Upgrade both owning and calling Rust backends before expecting remote mutations. Historical discovery/Session reads do not acquire mutation authority. The hello is a capability observation, not authorization or a substitute for the version check on the actual write. The caller charges negotiation against its action deadline. This follows the explicit compatibility/failure approach discussed in [RFC6709](https://www.rfc-editor.org/rfc/rfc6709.html#section-4.1); the actual safety claim is bounded by Pharos's tested v1/v2 validators, not arbitrary legacy peers. Native mixed-version and restart artifacts are recorded in [the execution plan](2026-11-19_cross-device-core-plan.md).

## Previous patch —0.2.1

RPC/API crate versions and `CONTRACTS_VERSION` are0.2.1. The API re-exports the protocol version rather than duplicating its literal. Session configuration, capability flags, mode options and stop/revive response DTOs now live in `pharos_protocol::session_config`; the existing HTTP service paths remain re-exports and their JSON field names are unchanged. API users can use the shared DTOs directly.

`host-session-control-v1` is an explicit hello capability. Only handlers implementing the typed extension advertise it; remote callers check it before `sessionConfig` or stop/revive. The configuration response carries the owning Session ID and current Provider capability flags. Reading config does not enable unimplemented remote configuration writes, attachments or commands. Older peers and unsupported Providers return explicit unsupported errors. Forced stop remains unsupported; a normal stop/revive delegates to the owning local service and validates the returned Session identity. No automatic action replay or replacement Session is introduced.

This patch adds no tables, persistent credential transfer or data migration. The persistence and Channel/Thread schema contract stays0.2.0/schema3, and the independent Session surface contract staysv1. A successful typed transport test does not establish real Provider recovery, native identity continuity or UI acceptance; those remain separate gates. Current cross-device acceptance and transport scope are in [the execution plan](2026-11-19_cross-device-core-plan.md).

## Historical Phase0 freeze

**CONTRACTS_VERSION = `0.1.0`**  
**Local git tag = `rust-contracts-0.1.0`**  
**STATUS gate = `RUST-P0-DONE`**

These crates are the only shared surface parallel streams may depend on for
cross-stream types. Streams must not edit each other’s exclusive directories; if
a type is missing, bump contracts via Phase 0.x (merge captain) instead of
forking shapes.

## Crates

| Crate | Path | Role |
|---|---|---|
| `pharos-protocol` | `rust/crates/pharos-protocol` | Delivery/session enums, replica RPC op IDs, Runtime method names, grokbot/webhook ID-only wake, adapter kinds, wire event IDs |
| `pharos-store-schema` | `rust/crates/pharos-store-schema` | `SCHEMA_VERSION=1`, path conventions, table names, Phase 0 SQL DDL (`PHASE0_DDL`) |
| `pharos-api` | `rust/crates/pharos-api` | `/api/v1` routes, `PharosApiError`, Session/Thread/Project/HITL/Goal DTOs, `ClientEvent`, OpenAPI stub |

**Allowed dependency graph**

```text
pharos-api ──► pharos-protocol
pharos-store-schema  (standalone)
pharos-protocol      (standalone)
```

None of these crates may depend on `adapter-*`, CLI, HTTP server, mesh/iroh
implementations, or Swift.

Workspace members are listed in `rust/Cargo.toml` (merge captain). Existing
`agent-core` / `adapter-codex` / `agent-runtime` are unchanged in behavior for
Phase 0.

## Coverage by stream

| Stream | Consumes from contracts |
|---|---|
| **S1** CLI/Thread/grokbot | `pharos-api` thread DTOs + reply request; `pharos-protocol` `DeliveryState`, `grokbot::*`, `ThreadMentionWake`; store tables `rooms`/`memberships`/`messages`/`deliveries` |
| **S2** Session/HITL/Goal | session/approval/progress DTOs + `ClientEvent` approval/goal variants; tables `session_*` / `approvals` |
| **S3** mesh/iroh | `ReplicaRpcOperation`, wire events; tables `trust_groups` / `device_identity` / replica message tables; path `mesh/replica.sqlite3` |
| **S4** web/API/UI | `routes::*`, `openapi_stub_json()`, `HealthResponse`, WS `ClientEvent`; serves `paths::WEBUI_DIR` |
| **S5a–d** adapters | `AdapterKind`, `AdapterManifest`, Runtime method names, `DeliveryState` |
| **S6** Swift client | JSON shapes in `pharos-api` (mirror in ClientKit); errors; events WS |

## Acceptance (Phase 0)

```sh
source "$HOME/.cargo/env"
cd rust
cargo check -p pharos-api -p pharos-protocol -p pharos-store-schema
cargo test  -p pharos-api -p pharos-protocol -p pharos-store-schema
```

- Three crates compile with no adapter/CLI/web deps.
- `CONTRACTS_VERSION` constants equal `0.1.0` in all three libs.
- Local tag `rust-contracts-0.1.0` points at the Phase 0 commit.

## Change control

1. Propose DTO/SQL changes in a contracts-only PR/branch.
2. Bump `CONTRACTS_VERSION` (and crate `version`) + `SCHEMA_VERSION` when DDL breaks.
3. Retag `rust-contracts-0.x.y` after merge captain lands.
4. All open stream worktrees rebase onto the new tag before continuing.

## Non-goals (Phase 0)

No CLI binary, no HTTP server, no iroh/mesh implementation, no vendor adapters,
no Swift ClientKit rewrite, no deletion of Swift backend modules.
