---
summary: Shared RPC/API contract0.2.1 adds negotiated typed Session controls; persistence/chat remains0.2.0/schema3 and Session surface remainsv1.
---

# RFC-007 Contracts

## Current patch —0.2.1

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
