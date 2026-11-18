---
summary: All 56 Session endpoint method/path pairs were exercised; contract tests pass, while fresh Claude completion is blocked by expired OAuth and unsupported operations remain explicit.
---

# Session API audit — 2026-11-17

Scope follows the user’s final instruction: iterate the Session APIs used by web and Swift; UI is a separate task and this pass stops here. The inventory includes the full session route family, related creation/discovery and shared interactions, plus surface streams. Threads, Machines-only usage/inventory, human avatars and visual acceptance are outside this pass. Health and OpenAPI were checked as supporting endpoints, outside the 56 count.

## Result

- All **56 method/path pairs** have a recorded HTTP response or WebSocket upgrade/frame. This means exercised routes, **not** 56 supported operations or 56 successful happy paths. Inspect [the coverage manifest](../internal/evidence/2026-11-17_session-api-coverage.json) and [raw final requests](../internal/evidence/2026-11-17_session-api-5a84c733/result.json).
- Existing HTTP suite: **204 pass** (152 library + 52 integration). Swift ClientKit: **64 executed, two existing skips, no failures**. WebCanvas contracts: **181 pass**. These use explicit fakes/seeded surfaces where the test requires them; they are not all real-provider evidence. Logs: `internal/evidence/2026-11-17_session-api-{http,swift-client,web-contracts}.log`.
- Real backend semantic checks passed for exact directory queries including spaces and `&`, mkdir effect, worktree discovery, session identity/listing, provider hooks and live event receipt, attachment metadata/listing and exact bytes, actual local Git commit SHA plus clean state, queue edit/reorder/removal, revive and delete-confirmation guard. Local probe Git commits affect only its retained test repository.
- Fresh provider completion **did not pass**: the first real AskUserQuestion turn returned HTTP 200 with canonical `status=failed`, text `Failed to authenticate: OAuth session expired and could not be refreshed`. HTTP 200 alone is not completion. The earlier real Claude question/approval/queue/recovery evidence remains dated evidence; it does not erase this new authentication failure.

## Limits and observed behavior

Claude config is read-only and does not advertise Stop, archive/restore/delete lifecycle, or attachment delivery. PATCH config, Stop, archive/restore and Steer return explicit errors. Revive succeeds. Attachment storage and download work independently of provider consumption. A thin Claude surface provides a baseline stream, while unsupported sections/content/terminal/preview return typed absence errors; seeded integration tests verify rich surface bytes, ETags, paging, replay and streaming.

Git Push, PR and worktree/session deletion were exercised through invalid-input, missing-session, primary-checkout or confirmation guards only. No external push/PR or successful deletion occurred. Pending queue reconciliation returns 409; the successful unknown-state transition is covered by existing lifecycle-store tests, not this live probe. None of these guards is claimed as successful publishing/deletion/reconciliation.

The first audit had two measurement mistakes: a short commit SHA was compared with a full SHA, and a no-body DELETE incorrectly sent Content-Type JSON. Both were corrected in the probe and the first evidence was retained. Its archive assertion also wrongly expected an unsupported capability to succeed. The second audit’s supposed empty-prompt validation request actually reached Claude and failed authentication too; the backend accepts empty text. That failed turn emitted an event and began draining the remaining test queue item, whose later cancellation correctly returned 409 in_flight. Its outcome is unconfirmed after private-server shutdown and was not replayed. The 21 local checks therefore do not imply a successful no-provider run.

Both owned backend handles are terminal and each `result.json` records `owned_pharos_exited=true`. Evidence and test files remain in the project. No product implementation was changed during this audit, and no repo commit/push was made. The API audit is closed with the limitations above; refreshing Claude authentication and any additional provider happy paths are separate unfinished acceptance work, not an automatic restart.

## Endpoint inventory

Sources: `HttpPharosClientService.swift`, `webui/transport.js`, `webui-build/src/pharos-host/pharos-api.js`, and router registrations. Method/path matching was checked against the actual final request log. Each non-2xx below retains its exact error body in the raw artifact.

| Group | Method | Path | Observed | Boundary |
| --- | --- | --- | --- | --- |
| Discovery | GET | `/api/v1/hosts` | 200 | Response observed; see raw artifact and contract tests. |
| Discovery | GET | `/api/v1/hosts/{hostId}/agents` | 200 | Response observed; see raw artifact and contract tests. |
| Discovery | GET | `/api/v1/agent-instances` | 200 | Response observed; see raw artifact and contract tests. |
| Discovery | GET | `/api/v1/hosts/{hostId}/fs` | 200 | Response observed; see raw artifact and contract tests. |
| Discovery | POST | `/api/v1/hosts/{hostId}/fs/mkdir` | 200 | Response observed; see raw artifact and contract tests. |
| Discovery | GET | `/api/v1/hosts/{hostId}/worktrees` | 200 | Response observed; see raw artifact and contract tests. |
| Session | GET | `/api/v1/sessions` | 200 | Response observed; see raw artifact and contract tests. |
| Session | POST | `/api/v1/sessions` | 200 | Response observed; see raw artifact and contract tests. |
| Session | GET | `/api/v1/sessions/{sessionId}` | 200 | Response observed; see raw artifact and contract tests. |
| Session | DELETE | `/api/v1/sessions/{sessionId}` | 400 invalidRequest | Guard/error path only; no publishing or successful deletion tested. |
| Session | GET | `/api/v1/sessions/{sessionId}/history` | 200 | Response observed; see raw artifact and contract tests. |
| Session | POST | `/api/v1/sessions/{sessionId}/messages` | 200 | Fresh first probe returned a failed turn: Claude OAuth expired. Later empty prompt was also dispatched; not a validation pass. |
| Session | POST | `/api/v1/sessions/{sessionId}/steer` | 502 operationFailed | Claude explicitly unsupported; not a successful feature operation. |
| Session | POST | `/api/v1/sessions/{sessionId}/approval` | 404 approvalNotFound | Missing/stale interaction guard; positive seeded contracts in HTTP suite, earlier real-provider evidence separate. |
| Session | GET | `/api/v1/sessions/{sessionId}/progress` | 200 | Response observed; see raw artifact and contract tests. |
| Session | POST | `/api/v1/sessions/{sessionId}/hooks` | 200 | Response observed; see raw artifact and contract tests. |
| Session | GET | `/api/v1/sessions/{sessionId}/config` | 200 | Response observed; see raw artifact and contract tests. |
| Session | PATCH | `/api/v1/sessions/{sessionId}/config` | 502 unsupportedField | Claude explicitly unsupported; not a successful feature operation. |
| Session | POST | `/api/v1/sessions/{sessionId}/stop` | 502 unsupportedOperation | Claude explicitly unsupported; not a successful feature operation. |
| Session | POST | `/api/v1/sessions/{sessionId}/revive` | 200 | Response observed; see raw artifact and contract tests. |
| Session | POST | `/api/v1/sessions/{sessionId}/archive` | 502 unsupportedOperation | Claude explicitly unsupported; not a successful feature operation. |
| Session | POST | `/api/v1/sessions/{sessionId}/restore` | 502 unsupportedOperation | Claude explicitly unsupported; not a successful feature operation. |
| Queue | GET | `/api/v1/sessions/{sessionId}/queue` | 200 | Response observed; see raw artifact and contract tests. |
| Queue | POST | `/api/v1/sessions/{sessionId}/queue` | 200 | Response observed; see raw artifact and contract tests. |
| Queue | PATCH | `/api/v1/sessions/{sessionId}/queue/{itemId}` | 200 | Response observed; see raw artifact and contract tests. |
| Queue | DELETE | `/api/v1/sessions/{sessionId}/queue/{itemId}` | 200, 409 sessionActive | Response observed; see raw artifact and contract tests. |
| Queue | POST | `/api/v1/sessions/{sessionId}/queue/drain` | 200 | Response observed; see raw artifact and contract tests. |
| Queue | POST | `/api/v1/sessions/{sessionId}/queue/{itemId}/reconcile` | 409 conflict | 409 for pending item; not proof of successful unknown-item reconciliation. |
| Git | GET | `/api/v1/sessions/{sessionId}/git` | 200 | Response observed; see raw artifact and contract tests. |
| Git | POST | `/api/v1/sessions/{sessionId}/git/commit` | 200 | Response observed; see raw artifact and contract tests. |
| Git | POST | `/api/v1/sessions/{sessionId}/git/push` | 400 invalidRequest | Guard/error path only; no publishing or successful deletion tested. |
| Git | POST | `/api/v1/sessions/{sessionId}/git/pr` | 404 sessionNotFound | Guard/error path only; no publishing or successful deletion tested. |
| Git | DELETE | `/api/v1/sessions/{sessionId}/worktree` | 400 primaryWorktree | Guard/error path only; no publishing or successful deletion tested. |
| Attachments | GET | `/api/v1/sessions/{sessionId}/attachments` | 200 | Storage route works; Claude config does not advertise attachment delivery. |
| Attachments | POST | `/api/v1/sessions/{sessionId}/attachments` | 200 | Storage route works; Claude config does not advertise attachment delivery. |
| Attachments | GET | `/api/v1/attachments/{attachmentId}` | 200 | Response observed; see raw artifact and contract tests. |
| Attachments | GET | `/api/v1/attachments/{attachmentId}/content` | 200 | Response observed; see raw artifact and contract tests. |
| Interactions | GET | `/api/v1/approvals` | 200 | Response observed; see raw artifact and contract tests. |
| Interactions | GET | `/api/v1/questions` | 200 | Response observed; see raw artifact and contract tests. |
| Interactions | GET | `/api/v1/sessions/{sessionId}/interactions` | 200 | Response observed; see raw artifact and contract tests. |
| Interactions | POST | `/api/v1/sessions/{sessionId}/questions/{requestId}/resolve` | 400 invalidRequest | Missing/stale interaction guard; positive seeded contracts in HTTP suite, earlier real-provider evidence separate. |
| Interactions | POST | `/api/v1/sessions/{sessionId}/questions/{requestId}/dismiss` | 400 invalidRequest | Missing/stale interaction guard; positive seeded contracts in HTTP suite, earlier real-provider evidence separate. |
| Interactions | GET | `/api/v1/sessions/{sessionId}/questions/{requestId}/external/{fieldId}` | 409 conflict | Missing/stale interaction guard; positive seeded contracts in HTTP suite, earlier real-provider evidence separate. |
| Interactions | POST | `/api/v1/server-questions/{requestId}/resolve` | 400 invalidRequest | Missing/stale interaction guard; positive seeded contracts in HTTP suite, earlier real-provider evidence separate. |
| Interactions | POST | `/api/v1/server-questions/{requestId}/dismiss` | 400 invalidRequest | Missing/stale interaction guard; positive seeded contracts in HTTP suite, earlier real-provider evidence separate. |
| Interactions | GET | `/api/v1/server-questions/{requestId}/external/{fieldId}` | 400 invalidRequest | Missing/stale interaction guard; positive seeded contracts in HTTP suite, earlier real-provider evidence separate. |
| Surface | GET | `/api/v1/sessions/{sessionId}/surface` | 200 | Response observed; see raw artifact and contract tests. |
| Surface | GET | `/api/v1/sessions/{sessionId}/surface/{section}` | 404 surfaceNotFound | Live thin-provider absence/error/stream observed; positive payload/stream contracts use seeded HTTP tests. |
| Surface | GET | `/api/v1/sessions/{sessionId}/surface/tree` | 404 surfaceNotFound | Live thin-provider absence/error/stream observed; positive payload/stream contracts use seeded HTTP tests. |
| Surface | GET | `/api/v1/sessions/{sessionId}/surface/content/{artifactId}` | 404 surfaceNotFound | Live thin-provider absence/error/stream observed; positive payload/stream contracts use seeded HTTP tests. |
| Surface | GET | `/api/v1/sessions/{sessionId}/surface/images/{imageId}` | 404 surfaceNotFound | Live thin-provider absence/error/stream observed; positive payload/stream contracts use seeded HTTP tests. |
| Surface | GET | `/api/v1/sessions/{sessionId}/surface/commands/{commandId}/output` | 404 surfaceNotFound | Live thin-provider absence/error/stream observed; positive payload/stream contracts use seeded HTTP tests. |
| Surface | POST | `/api/v1/sessions/{sessionId}/surface/preview/open` | 404 previewUnsupported | Live thin-provider absence/error/stream observed; positive payload/stream contracts use seeded HTTP tests. |
| Surface | WS | `/api/v1/sessions/{sessionId}/surface/stream` | upgraded | Live thin-provider absence/error/stream observed; positive payload/stream contracts use seeded HTTP tests. |
| Surface | WS | `/api/v1/sessions/{sessionId}/terminal/{streamId}` | upgraded | Live thin-provider absence/error/stream observed; positive payload/stream contracts use seeded HTTP tests. |
| Events | WS | `/api/v1/events` | upgraded | Response observed; see raw artifact and contract tests. |
