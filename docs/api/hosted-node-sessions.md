---
summary: Read small owner-scoped Session metadata pages from the Node mirror; source completeness and readable history remain separate capabilities.
---

# Hosted Node Sessions

These Server routes require the enrolling owner and its current tenant membership. They read the committed Node mirror without opening a provider Session. See the generated [Server contract](../../contracts/openapi/server.json).

`GET /api/v1/tenants/{tenant}/nodes/{nodeId}/inventory`

| Query | Meaning |
| --- | --- |
| `archived=hide\|include\|only` | Filter before selecting rows; default `include`. |
| `limit=1..200` | Maximum rows; default `100`. The serialized byte budget may produce a smaller page. |
| `workspacePath` | Literal metadata path, exact or descendant at `/` or `\` boundary. No filesystem normalization or case folding. |
| `cursor` | Continue the same snapshot with exactly the same query. |

Supplying any new filter or limit selects business pagination: `updatedAt` descending by RFC3339 instant, then `sessionId` ascending. Invalid timestamps sort last. Requests without these parameters retain legacy transport-page cursors. A query cursor detects accidental scope changes; it is not an authorization or integrity token. Every request checks ownership. Current and previous snapshots are retained; an expired snapshot or changed cursor scope returns `409 inventorySnapshotExpired`. Restart from the first page.

`GET /api/v1/tenants/{tenant}/nodes/{nodeId}/sessions/{sessionId}` returns the same envelope with exactly one metadata row, including archived rows, and `nextCursor: null`. A `404` means the authorized current mirror has no row; it does not prove that the native Session was deleted or does not exist. Clients must not reload every inventory page to select one known mirrored Session.

`sourceComplete`, `transportTruncated`, `inventoryStale`, `transportStale`, and source observation reasons remain independent. Exhausting `nextCursor` only exhausts the mirrored rows. It does not establish complete provider discovery. These metadata routes do not return history.

## History errors and mixed versions

The existing `/sessions/{sessionId}/history` relay reads Pharos-managed history. Discovering a native Session does not import its transcript or attach to its provider. When the owner explicitly reports unsupported history, an updated connector and Server return `501` with `error.code: historyUnsupported`. Clients should show history unavailable and avoid offering a ready chat surface.

This classification uses the existing stream receipt envelope and error enum. Older connectors or Servers retain generic `502 executionFailed`; clients must not infer the specific cause from that generic response. Original owner error text is never forwarded. No read automatically imports, resumes, or starts an Agent. History pagination requires a separate contract with client window and reconnect semantics.
