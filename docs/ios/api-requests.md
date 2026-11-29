# iOS API requests (for Server/Node OpenAPI owner)

Append-only. The iOS Cursor does **not** invent types for untyped ops; complete/auto-export OpenAPI instead.

Format per request: endpoint, why, expected request/response, priority.

---

## P0 — Node typed responses for v1 Sessions / Approvals

**Status (2026-11-29):** Fulfilled in contracts (typed through `5e599d64` lineage / exporter work). iOS maps via `NodeTypedMapping` + regenerated clients. Live Node still optional — UI may use DemoData until a host is declared.

### 1. `GET /api/v1/sessions` — `listSessions` — **done** (`SessionSummary[]`)
### 2. `GET /api/v1/sessions/{sessionId}` — `getSession` — **done** (`SessionSummary`)
### 3. `GET /api/v1/approvals` — `listPendingApprovals` — **done** (`PendingApprovalListResponse`)
### 4. `POST /api/v1/sessions/{sessionId}/approval` — `resolveApproval` — **done** (typed)
### 5b. `GET /api/v1/hosts` — `listHosts` / `getHost` — **done** (`HostListResponse` / `HostDescriptor`)

### 5. Channel/thread message list+send on Node (if iOS ever talks to Node collaboration surface)

Ops such as `getApiV1Channels`, `getApiV1ChannelsByChannelIdMessages`, thread message routes — currently untyped.  
v1 prefers **Server** (`listHostedChannels`, `listServerChannelMainMessages`, …) which are typed. Still request Node parity for offline/local-only demos.

- **Priority:** P1 (not blocking if Server path is the mobile authority)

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

### 7b. Session history / turn receipt — streaming deltas + new dsh event kinds (2026-11-29)

- **Why:** iOS session transcript now renders `NodeReceiptTurnPart` (`userText`/`text`/`reasoning`/`toolCall`/`usage`). Live stream still needs OpenAPI components for:
  - `assistant/chunk` (and any reasoning-delta equivalent) as ephemeral stream frames
  - Optional projection events iOS may surface later: `tool/code-dispatch*`, `tool-workflow/*`, `compaction/*`
- **Expected:** document stream frame union + confirm `listSessionTurns` / receipt already expose full `NodeReceiptTurnPart` (including `toolCall.status` and `reasoning.summary`).
- **Priority:** P1 (UI demo uses DemoData; see `docs/ios/session-stream-protocol.md`)
- **Related:** Channel reactions / reply-count on Server message list — not in OpenAPI; demo-only until typed.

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

### 10. Avoid `not` alongside `type` on path/header params — **cleared in contracts (0 `not` nodes)**

- Keep exporter free of JSON Schema `not` (swift-openapi-generator drops params then breaks Client). iOS sync script now **fails** if `not` reappears; strip workaround removed.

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
