# iOS API requests (for Server/Node OpenAPI owner)

Append-only. The iOS Cursor does **not** invent types for untyped ops; complete/auto-export OpenAPI instead.

Format per request: endpoint, why, expected request/response, priority.

---

## P0 — Node typed responses for v1 Sessions / Approvals

### 1. `GET /api/v1/sessions` — `listSessions`

- **Why:** Sessions list screen (status dot + context ring).
- **Expected response (sketch):** `{ "sessions": [ { "id", "title?", "agentId?", "status", "contextPercent?", "updatedAt?", … } ] }` with a named schema (e.g. `SessionSummary`).
- **Priority:** P0
- **Current:** operation exists in `contracts/openapi/current.json` but response schema is untyped / empty.

### 2. `GET /api/v1/sessions/{sessionId}` — `getSession`

- **Why:** Session / member detail sheet.
- **Expected:** typed `SessionDetail` (config, workspace path, model, status, context usage).
- **Priority:** P0

### 3. `GET /api/v1/approvals` — `listPendingApprovals`

- **Why:** Approvals inbox (approve/reject).
- **Expected:** `{ "approvals": [ { "approvalId", "sessionId", "kind", "summary?", "createdAt?" } ] }`
- **Priority:** P0

### 4. `POST /api/v1/sessions/{sessionId}/approval` — `resolveApproval`

- **Why:** Approve/reject actions from Approvals UI.
- **Expected request:** `{ "approvalId", "decision": "allow"|"deny"|… }`  
  **Expected response:** typed receipt / empty object with documented status codes.
- **Priority:** P0

### 5. Channel/thread message list+send on Node (if iOS ever talks to Node collaboration surface)

Ops such as `getApiV1Channels`, `getApiV1ChannelsByChannelIdMessages`, thread message routes — currently untyped.  
v1 prefers **Server** (`listHostedChannels`, `listServerChannelMainMessages`, …) which are typed. Still request Node parity for offline/local-only demos.

- **Priority:** P1 (not blocking if Server path is the mobile authority)

### 5b. `GET /api/v1/hosts` — `listHosts` (+ `getHost`, machine sessions/usage)

- **Why:** Owner navigation adds a **Machines** section in the left navigator (web parity).
- **Expected:** typed host/machine summaries (id, name, online, session counts, …).
- **Priority:** P0 for Machines UI; DemoData until typed.

---

## P1 — Streaming / events schemas

### 6. `GET /api/v1/events` — `eventsWebSocket`

- **Why:** Live session/channel updates; transport will be hand-rolled WS, but **event payload** schemas should be in OpenAPI components.
- **Expected:** document message types as components (e.g. `ClientEvent` union) even if path is `ws`.
- **Priority:** P1

### 7. `GET /api/v1/sessions/{sessionId}/surface/stream` — `sessionSurfaceStream`

- **Why:** Chat streaming in session detail.
- **Expected:** SSE or WS event schemas for text/tool deltas.
- **Priority:** P1

---

## P2 — Super Agent context + compaction (ADR-0021)

Not in committed specs yet (ADR proposed). When implementing Server:

### 8. `GET /api/v1/tenants/{tenantId}/channels/{channelId}/superagent/status`

- **Why:** Context ring on Super Agent chat (`contextPercent` / tokens / window).
- **Expected response:** `{ contextPercent, usedTokens, contextWindow, observedAt, compactionSupported? }`
- **Priority:** P2

### 9. `POST /api/v1/tenants/{tenantId}/channels/{channelId}/superagent/compact`

- **Why:** Compact button (currently UI stub).
- **Expected request:** `{ "confirm": true }`  
  **Expected response:** `{ before, after, summaryId, eventId }`
- **Priority:** P2

---

## P0 — Generator-breaking schema quirks (Server)

### 10. Avoid `not` alongside `type` on path/header params

- **Why:** apple/swift-openapi-generator 1.14.x treats schemas that include `not` as unsupported (`Schema "not ()" is not supported`) and **drops** the parameter, then still emits `Client.swift` references (e.g. `input.path.requestId`) → **compile failure**. Seen on `getServerChannelMainRequest` / `getServerSuperAgentRequest` path `requestId` and many `Idempotency-Key` headers using `not: { enum: [".",".."] }` plus `type: string`.
- **Expected:** express exclusions with `pattern` only (already present), or document constraints outside JSON Schema `not`, so generators keep the string parameter.
- **Priority:** P0 (blocks generated Server client without a client-side sanitize)
- **iOS workaround:** `apps/ios/Scripts/sync-openapi.sh` strips all `not` keys when copying specs into the package. Prefer fixing the exporter so the sanitize can be removed.

---

## Notes for exporter

- Server `server.json` is largely typed (~145+/165); Node `current.json` ~16/151 — auto-export from Rust handlers is the preferred fix.
- iOS consumes via apple/swift-openapi-generator 1.14.x (`namingStrategy: idiomatic`). Prefer `$ref` component schemas over inline anonymous objects.
- Do not put secrets in example values.

---

## Fulfilled (Server/Node OpenAPI owner, 2026-11-28)

Local commits on this branch (no push):

- P0 Node typed + `x-pharos-schema-status=complete`: `listSessions`, `getSession`, `listPendingApprovals`, `resolveApproval`, `listHosts`, `getHost` (wire: sessions list is bare `SessionSummary[]`; contextPercent via `getAgentStatus`).
- JSON Schema `not` stripped on export (swift-openapi-generator param drop fix).
- `Scripts/export_openapi.sh` (+ `--check`), CI OpenAPI workflow, incomplete ratchet, Spectral, oasdiff breaking gate.
- Workflow: `docs/api/openapi-workflow.md`.
